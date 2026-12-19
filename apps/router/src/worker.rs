// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The worker of the router: the audio thread that sums the routed inputs into each destination flow.
//!
//! Why a separate file: the audio loop is one job, apart from the route table and its store. `start` in lib.rs
//! starts `worker` on its own thread. The sum itself is `mix_block` (mix.rs).

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use wbs_mxl::{engine, MxlFlow};
use wbs_rackio::pace::{loud64, Pace, MIXER_REST};
use wbs_rackio::{lock, peaks_f64, Reader, MAX_BLOCK, MAX_CHANNELS, RING_S};

use crate::{is_return, label_of, mix_into, out_id, router, Out, DESTS, RATE, REV, TICK_MS};

/// Gives the absolute sample index (TAI, at 48 kHz) of the write head of a ring. The position in a ring is its time,
/// so the head is as far behind now as its position is behind the position of the clock.
///
/// Why: the worker writes each output at the sample index of its inputs (0 samples of latency).
fn head_abs(now_abs: u64, rd: &Reader) -> Option<u64> {
    let len = rd.len().max(1) as u64;
    let h = rd.head()? as u64;
    let behind = (now_abs % len + len - h) % len;
    // A head ahead of the clock (a writer that stamps the future) counts as now.
    Some(now_abs - if behind > len / 2 { 0 } else { behind })
}

/// The write state of one destination in the worker, with its buffers kept from pass to pass.
///
/// Why: each destination writes from its own next sample index. Its buffers are reused, so a pass does not allocate
/// (docs/ELASTIC-DSP.md R4, Tap #17).
struct Flowing {
    flow: Option<Arc<MxlFlow>>,
    /// The next sample index to write (0: not started).
    next: u64,
    /// The held peak of each channel. Why: the status gives the level in dBFS.
    held: Vec<f32>,
    /// One block of each input, read into these buffers.
    blocks: Vec<Vec<Vec<f32>>>,
    /// The sum, `width` channels.
    buf: Vec<Vec<f64>>,
    /// The error text of this pass, built here and copied to the state only when it changed.
    err: String,
}

/// One open input of the router: its reader and its head (absolute sample index) at this pass.
/// Why: the head is read once per pass for all the destinations that take the input.
struct Open {
    rd: Reader,
    head: Option<u64>,
}

/// Gives the MXL flow of destination `n` with `ch` channels. It opens or opens again the flow when the width changes.
/// The label is made only for a new flow. Why: an output is as wide as its widest input; a pass must not allocate.
fn ensure_out(n: usize, ch: usize, label: impl FnOnce() -> String, cur: &mut Option<Arc<MxlFlow>>) -> Arc<MxlFlow> {
    if let Some(f) = cur {
        if f.channel_count == ch {
            return f.clone();
        }
        wbs_mxl::unregister_flow(&f.flow_id);
        f.close();
    }
    let e = engine();
    let id = out_id(n);
    let f = Arc::new(MxlFlow::new(&e.shm_base_dir(), &e.domain_id(), &id, &label(), RATE, ch, RATE as usize * RING_S, 256, "router"));
    wbs_mxl::register_flow(f.clone());
    wbs_log::info("router", &format!("writing {id} ({ch} ch)"));
    *cur = Some(f.clone());
    f
}

/// Runs the router on its own thread: each 1 ms it opens the routed inputs, sums them into each destination and
/// writes the levels into the state. It does not return.
///
/// Why: the user, 2026-12-06: "it shall map as close to 0 latency ... the in to the out". The loop writes at the
/// sample index of the inputs, so a route change sounds from the next pass.
pub(crate) fn worker() {
    // Real-time first: a 1 ms loop must not wait behind the load (Ward-Beck-Audio-Tap#34).
    let _ = wbs_rackio::rt::promote(wbs_rackio::rt::PRIO);
    let mut rev = 0u64;
    let mut cfg: Vec<Out> = Vec::new();
    let mut readers: HashMap<String, Open> = HashMap::new();
    // The flows that could not be opened, with why, from the last try (max. one try each second for each flow).
    let mut missing: HashMap<String, (Instant, String)> = HashMap::new();
    let mut flows: Vec<Flowing> = (0..DESTS)
        .map(|_| Flowing { flow: None, next: 0, held: Vec::new(), blocks: Vec::new(), buf: Vec::new(), err: String::new() })
        .collect();
    let mut gone: Vec<String> = Vec::new();
    let dropouts = wbs_rackio::dropouts::counter("router");
    // The pace: each 1 ms while sound goes through, each 20 ms once every output was silent for 4 s (Tap #38). Why:
    // with nothing routed the router wrote silence 1,000 times a second. A route change wakes it at once.
    let mut pace = Pace::new(Instant::now(), Duration::from_millis(TICK_MS), MIXER_REST);
    let mut heard = false;
    loop {
        // A pass is due each TICK_MS; one 20 ms late has lost its margin (docs/ELASTIC-DSP.md step 1).
        dropouts.tick(Duration::from_millis(20));
        let now_rev = REV.load(Ordering::Acquire);
        if now_rev != rev {
            rev = now_rev;
            pace.wake(Instant::now());
            cfg = lock(router()).outs.clone();
            readers.retain(|k, _| cfg.iter().any(|o| o.inputs.contains(k)));
        }
        // Open each routed flow that is not open yet (max. one try each second for each flow).
        for o in &cfg {
            for f in &o.inputs {
                if readers.contains_key(f) || missing.get(f).is_some_and(|(t, _)| t.elapsed() < Duration::from_secs(1)) {
                    continue;
                }
                let why = match Reader::open(f) {
                    Some(rd) if rd.rate() != RATE => format!("{f}: {} Hz (the router runs at 48 kHz)", rd.rate()),
                    Some(rd) if !(1..=MAX_CHANNELS).contains(&rd.channels()) => format!("{f}: {} channels", rd.channels()),
                    Some(rd) => {
                        missing.remove(f);
                        readers.insert(f.clone(), Open { rd, head: None });
                        continue;
                    }
                    None => format!("{f} not found"),
                };
                missing.insert(f.clone(), (Instant::now(), why));
            }
        }
        let now_abs = ((wbs_common::current_tai_ns() as u128 * RATE as u128) / 1_000_000_000u128) as u64;
        for (k, o) in readers.iter_mut() {
            o.head = head_abs(now_abs, &o.rd);
            if o.head.is_none() {
                gone.push(k.clone());
            }
        }
        for (i, o) in cfg.iter().enumerate() {
            let fl = &mut flows[i];
            fl.err.clear();
            for f in &o.inputs {
                if let Some((_, why)) = missing.get(f).filter(|_| !readers.contains_key(f)) {
                    if !fl.err.is_empty() {
                        fl.err.push_str("; ");
                    }
                    fl.err.push_str(why);
                }
            }
            let live = || o.inputs.iter().filter_map(|f| readers.get(f).filter(|r| r.head.is_some()));
            // The output goes as far as its slowest input has written. With no input, it writes silence on the clock.
            let end = live().filter_map(|r| r.head).min().unwrap_or(now_abs);
            let width = live().map(|r| r.rd.channels()).max().unwrap_or(1).clamp(1, MAX_CHANNELS);
            // An insert return with no open input has no flow, so the insert passes dry.
            if is_return(i + 1) && live().next().is_none() {
                if let Some(f) = fl.flow.take() {
                    wbs_mxl::unregister_flow(&f.flow_id);
                    f.close();
                    wbs_log::info("router", &format!("{} closed (nothing routed to it)", f.flow_id));
                }
                fl.next = 0;
                fl.held.clear();
                continue;
            }
            let out = ensure_out(i + 1, width, || label_of(i + 1, o), &mut fl.flow);
            if fl.next == 0 || fl.next > end || end - fl.next > MAX_BLOCK as u64 {
                // A start or a stall: continue from the live edge. A stall is a dropout on this output.
                if fl.next != 0 && end - fl.next.min(end) > MAX_BLOCK as u64 {
                    dropouts.jump(Some(&out));
                }
                fl.next = end;
                continue;
            }
            let n = (end - fl.next) as usize;
            if n == 0 {
                continue;
            }
            let mut k = 0;
            for r in live() {
                if fl.blocks.len() <= k {
                    fl.blocks.push(Vec::new());
                }
                r.rd.read_into((fl.next % r.rd.len().max(1) as u64) as usize, n, &mut fl.blocks[k]);
                k += 1;
            }
            mix_into(&fl.blocks[..k], width, n, &mut fl.buf);
            heard |= loud64(&fl.buf);
            peaks_f64(&fl.buf, &mut fl.held);
            wbs_mxl::write_planar_at(&out, fl.next, &fl.buf);
            fl.next = end;
        }
        for k in gone.drain(..) {
            readers.remove(&k);
        }
        {
            let mut r = lock(router());
            for (i, o) in r.outs.iter_mut().enumerate() {
                let fl = &flows[i];
                o.channels = fl.flow.as_ref().map_or(0, |f| f.channel_count);
                o.dbfs.resize(fl.held.len(), 0.0);
                for (d, p) in o.dbfs.iter_mut().zip(&fl.held) {
                    *d = if *p > 0.0 { (20.0 * (*p as f64).log10() * 10.0).round() / 10.0 } else { -120.0 };
                }
                if o.error != fl.err {
                    o.error.clone_from(&fl.err);
                }
            }
        }
        let wait = pace.after(std::mem::take(&mut heard), Instant::now());
        if wait > Duration::from_millis(TICK_MS) {
            dropouts.rest(); // a rest pass is no late pass
        }
        std::thread::sleep(wait);
    }
}
