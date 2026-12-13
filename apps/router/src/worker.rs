// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The worker of the router: the audio thread that sums the routed inputs into each destination flow.
//!
//! Why a separate file: the audio loop is one job, apart from the route table and its store. `start` in lib.rs
//! starts `worker` on its own thread.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::Arc;
use std::time::{Duration, Instant};
use wbs_mxl::{engine, MxlFlow};
use wbs_rackio::{lock, peaks, Reader, MAX_BLOCK, MAX_CHANNELS, RING_S};

use crate::{is_return, label_of, out_id, router, Out, DESTS, RATE, REV, TICK_MS};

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

/// The write state of one destination in the worker. Why: each destination writes from its own next sample index.
struct Flowing {
    flow: Option<Arc<MxlFlow>>,
    /// The next sample index to write (0: not started).
    next: u64,
    /// The held peak of each channel. Why: the status gives the level in dBFS.
    held: Vec<f32>,
}

/// Gives the MXL flow of destination `n` with `ch` channels. It opens or opens again the flow when the width changes.
/// Why: an output is as wide as its widest input.
fn ensure_out(n: usize, ch: usize, label: &str, cur: &mut Option<Arc<MxlFlow>>) -> Arc<MxlFlow> {
    if let Some(f) = cur {
        if f.channel_count == ch {
            return f.clone();
        }
        wbs_mxl::unregister_flow(&f.flow_id);
        f.close();
    }
    let e = engine();
    let id = out_id(n);
    let f = Arc::new(MxlFlow::new(&e.shm_base_dir(), &e.domain_id(), &id, label, RATE, ch, RATE as usize * RING_S, 256, "router"));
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
    let mut rev = 0u64;
    let mut cfg: Vec<Out> = Vec::new();
    let mut readers: HashMap<String, Reader> = HashMap::new();
    let mut tried: HashMap<String, Instant> = HashMap::new();
    let mut flows: Vec<Flowing> = (0..DESTS).map(|_| Flowing { flow: None, next: 0, held: Vec::new() }).collect();
    loop {
        let now_rev = REV.load(Ordering::Acquire);
        if now_rev != rev {
            rev = now_rev;
            cfg = lock(router()).outs.clone();
            let want: Vec<&String> = cfg.iter().flat_map(|o| o.inputs.iter()).collect();
            readers.retain(|k, _| want.contains(&k));
        }
        // Open each routed flow that is not open yet (max. one try each second for each flow).
        let mut errs: Vec<Vec<String>> = vec![Vec::new(); DESTS];
        for (i, o) in cfg.iter().enumerate() {
            for f in &o.inputs {
                if readers.contains_key(f) {
                    continue;
                }
                if tried.get(f).is_some_and(|t| t.elapsed() < Duration::from_secs(1)) {
                    errs[i].push(format!("{f} not found"));
                    continue;
                }
                tried.insert(f.clone(), Instant::now());
                match Reader::open(f) {
                    Some(rd) if rd.rate() != RATE => errs[i].push(format!("{f}: {} Hz (the router runs at 48 kHz)", rd.rate())),
                    Some(rd) if !(1..=MAX_CHANNELS).contains(&rd.channels()) => errs[i].push(format!("{f}: {} channels", rd.channels())),
                    Some(rd) => {
                        readers.insert(f.clone(), rd);
                    }
                    None => errs[i].push(format!("{f} not found")),
                }
            }
        }
        let now_abs = ((wbs_common::current_tai_ns() as u128 * RATE as u128) / 1_000_000_000u128) as u64;
        let mut heads: HashMap<&str, u64> = HashMap::new();
        let mut gone: Vec<String> = Vec::new();
        for (k, rd) in &readers {
            match head_abs(now_abs, rd) {
                Some(h) => {
                    heads.insert(k.as_str(), h);
                }
                None => gone.push(k.clone()),
            }
        }
        for (i, o) in cfg.iter().enumerate() {
            let ins: Vec<&str> = o.inputs.iter().map(String::as_str).filter(|f| heads.contains_key(f)).collect();
            // The output goes as far as its slowest input has written. With no input, it writes silence on the clock.
            let end = ins.iter().map(|f| heads[f]).min().unwrap_or(now_abs);
            let width = ins.iter().map(|f| readers[*f].channels()).max().unwrap_or(1).clamp(1, MAX_CHANNELS);
            let fl = &mut flows[i];
            // An insert return with no open input has no flow, so the insert passes dry.
            if is_return(i + 1) && ins.is_empty() {
                if let Some(f) = fl.flow.take() {
                    wbs_mxl::unregister_flow(&f.flow_id);
                    f.close();
                    wbs_log::info("router", &format!("{} closed (nothing routed to it)", f.flow_id));
                }
                fl.next = 0;
                fl.held.clear();
                continue;
            }
            let out = ensure_out(i + 1, width, &label_of(i + 1, o), &mut fl.flow);
            if fl.next == 0 || fl.next > end || end - fl.next > MAX_BLOCK as u64 {
                fl.next = end; // A start or a stall: continue from the live edge.
                continue;
            }
            let n = (end - fl.next) as usize;
            if n == 0 {
                continue;
            }
            let mut buf = vec![vec![0.0f64; n]; width];
            for f in &ins {
                let rd = &readers[*f];
                let pos = (fl.next % rd.len().max(1) as u64) as usize;
                for (d, s) in buf.iter_mut().zip(rd.read(pos, n)) {
                    for (o, v) in d.iter_mut().zip(s) {
                        *o += v as f64;
                    }
                }
            }
            let pk: Vec<Vec<f32>> = buf.iter().map(|c| c.iter().map(|v| *v as f32).collect()).collect();
            peaks(&pk, &mut fl.held);
            wbs_mxl::write_planar_at(&out, fl.next, &buf);
            fl.next = end;
        }
        for k in gone {
            readers.remove(&k);
        }
        {
            let mut r = lock(router());
            for (i, o) in r.outs.iter_mut().enumerate() {
                o.channels = flows[i].flow.as_ref().map_or(0, |f| f.channel_count);
                o.dbfs = flows[i].held.iter().map(|p| if *p > 0.0 { (20.0 * (*p as f64).log10() * 10.0).round() / 10.0 } else { -120.0 }).collect();
                o.error = errs[i].join("; ");
            }
        }
        std::thread::sleep(Duration::from_millis(TICK_MS));
    }
}
