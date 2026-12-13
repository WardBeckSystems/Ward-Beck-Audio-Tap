// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The thread of one rack module: it receives the source flow (and the KEY flow), runs the module's DSP and writes
//! the output flow.
//!
//! Why a separate file: the audio thread is one job, apart from the API (lib.rs) and the settings (store.rs).
//! lib.rs (`post`) and store.rs (`start`) call `set_source`.

use crate::{model_of, out_flow_id, word, Shared};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;
use wbs_mxl::{engine, MxlFlow};
use wbs_rackio::{lock, peaks, IdleWait, Reader, MAX_BLOCK, MAX_CHANNELS, RING_S};

/// Points module `id` at the flow `src` (empty: no flow). The module's thread stops and, with a source, starts again.
///
/// Why: a new SOURCE or a new KEY needs a new thread, because the thread opens both flows when it starts.
/// With no source, the module's output flow goes away.
pub(crate) fn set_source(id: &str, m: &Shared, src: String) {
    let old = {
        let mut g = lock(m);
        if g.source == src && (src.is_empty() || g.stop.is_some()) {
            return;
        }
        g.source = src.clone();
        g.error.clear();
        g.stop.take()
    };
    if let Some(stop) = old {
        stop.store(true, Ordering::Release);
    }
    if src.is_empty() {
        close_out(m);
        wbs_log::info("racks", &format!("{id}: no source; its flow is gone"));
        return;
    }
    let stop = Arc::new(AtomicBool::new(false));
    lock(m).stop = Some(stop.clone());
    let (id, m) = (id.to_string(), m.clone());
    wbs_log::info("racks", &format!("{id}: receiving {src}"));
    std::thread::Builder::new().name(format!("rack-{id}")).spawn(move || worker(&id, &m, &stop)).ok();
}

/// Removes the module's output flow from the MXL pool and clears its channels and peaks.
///
/// Why: a module with no source must not leave an old flow that the router or the meters can still patch.
fn close_out(m: &Shared) {
    let out = {
        let mut g = lock(m);
        g.channels = 0;
        g.in_peak.clear();
        g.out_peak.clear();
        g.out.take()
    };
    if let Some(f) = out {
        wbs_mxl::unregister_flow(&f.flow_id);
        f.close();
    }
}

/// Runs one module until `stop` is set: it reads the new audio of its source, runs the DSP on it and writes it out.
///
/// Why: each rack module is an MXL receiver, its DSP and an MXL transmitter. The thread opens the source again when
/// the writer goes away or when 2 s pass with no frame (the flow can be made again in a different place).
fn worker(id: &str, m: &Shared, stop: &AtomicBool) {
    // Real-time first: a 1 ms loop must not wait behind the load (Ward-Beck-Audio-Tap#34).
    let _ = wbs_rackio::rt::promote(wbs_rackio::rt::PRIO);
    let (src, key_src) = { let g = lock(m); (g.source.clone(), g.key.clone()) };
    let mut reader: Option<Reader> = None;
    // The KEY input. The thread reads it beside the source, as far as the KEY flow has data. Where the KEY flow
    // has no data, the module keys from itself.
    let mut key: Option<Reader> = None;
    let mut key_cursor = 0usize;
    let mut key_tried = std::time::Instant::now() - Duration::from_secs(10);
    let mut cursor = 0usize;
    // The last frame that came. Why: 2 s with no frame opens the source again.
    let mut last_frame = std::time::Instant::now();
    // The thread sleeps until the source writes again (Tap #30), not a 5 ms poll.
    let mut idle = IdleWait::new(Duration::from_millis(5));
    while !stop.load(Ordering::Acquire) {
        if reader.is_none() {
            reader = Reader::open(&src);
            match &reader {
                Some(r) if (1..=MAX_CHANNELS).contains(&r.channels()) => {
                    cursor = r.head().unwrap_or(0);
                    idle.follow(r);
                    last_frame = std::time::Instant::now();
                    open_out(id, m, r);
                }
                Some(r) => {
                    lock(m).error = format!("{} has {} channels (1 … {MAX_CHANNELS})", src, r.channels());
                    reader = None;
                    std::thread::sleep(Duration::from_secs(2));
                    continue;
                }
                None => {
                    lock(m).error = format!("{src}: not found");
                    std::thread::sleep(Duration::from_secs(1));
                    continue;
                }
            }
        }
        let r = reader.as_ref().unwrap();
        // The commit count before the head, so that a commit after this look ends the wait at once.
        let seen = idle.seen();
        let Some(head) = r.head() else {
            // The writer went away. Look for the flow again.
            reader = None;
            continue;
        };
        let len = r.len().max(1);
        let mut avail = (head + len - cursor) % len;
        if avail > MAX_BLOCK {
            cursor = (head + len - MAX_BLOCK) % len;
            avail = MAX_BLOCK;
        }
        if avail == 0 {
            if last_frame.elapsed() > Duration::from_secs(2) {
                // 2 s with no frame. Another writer can have made the flow again: open it again.
                reader = None;
                idle.clear();
                last_frame = std::time::Instant::now();
                continue;
            }
            idle.wait(seen, r);
            continue;
        }
        last_frame = std::time::Instant::now();
        let mut chans = r.read(cursor, avail);
        cursor = (cursor + avail) % len;
        let rate = r.rate();
        if !key_src.is_empty() && key.is_none() && key_tried.elapsed() >= Duration::from_secs(1) {
            key_tried = std::time::Instant::now();
            key = Reader::open(&key_src).filter(|k| (1..=MAX_CHANNELS).contains(&k.channels()));
            match &key {
                Some(k) => { key_cursor = k.head().unwrap_or(0); lock(m).key_label = k.label(); }
                None => lock(m).error = format!("KEY {key_src}: not found (keying from itself)"),
            }
        }
        let keyed: Vec<Vec<f32>> = match &key {
            Some(k) => match k.head() {
                Some(h) => {
                    let kl = k.len().max(1);
                    let mut ka = (h + kl - key_cursor) % kl;
                    if ka > MAX_BLOCK { key_cursor = (h + kl - MAX_BLOCK) % kl; ka = MAX_BLOCK; }
                    let ka = ka.min(avail);
                    let b = k.read(key_cursor, ka);
                    key_cursor = (key_cursor + ka) % kl;
                    b
                }
                None => { key = None; Vec::new() }
            },
            None => Vec::new(),
        };
        let out = {
            let mut g = lock(m);
            // The KEY level makes the key louder or softer. When the module keys from itself, the key is a copy of
            // the program.
            let mut keyed = keyed;
            if g.key_db != 0.0 && g.insert.dsp.keyed() {
                let k = 10f32.powf(g.key_db / 20.0);
                if keyed.is_empty() { keyed = chans.clone(); }
                keyed.iter_mut().for_each(|c| c.iter_mut().for_each(|v| *v *= k));
            }
            if key.is_some() || key_src.is_empty() { g.error.clear(); }
            peaks(&chans, &mut g.in_peak);
            if !keyed.is_empty() { peaks(&keyed, &mut g.key_peak); }
            if g.insert.on {
                let mut sl: Vec<&mut [f32]> = chans.iter_mut().map(|c| c.as_mut_slice()).collect();
                let ks: Vec<&[f32]> = keyed.iter().map(|c| c.as_slice()).collect();
                g.insert.dsp.process_keyed(rate, &mut sl, &ks);
            }
            peaks(&chans, &mut g.out_peak);
            g.out.clone()
        };
        if let Some(f) = out {
            let planar: Vec<Vec<f64>> = chans.iter().map(|c| c.iter().map(|v| *v as f64).collect()).collect();
            wbs_mxl::write_planar(&f, &planar);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Opens the module's output flow: as many channels as its source, at the source's rate, with the label
/// "<source label>.<word>". It keeps the flow when nothing changed.
///
/// Why: the output follows the source, so that the module works for any width and any rate.
fn open_out(id: &str, m: &Shared, r: &Reader) {
    let (ch, rate) = (r.channels(), r.rate());
    let label = format!("{}.{}", r.label(), word(model_of(id)));
    {
        let mut g = lock(m);
        g.source_label = r.label();
        if g.out.as_ref().is_some_and(|f| f.channel_count == ch && f.sample_rate == rate && f.label == label) {
            return;
        }
    }
    close_out(m);
    let e = engine();
    let f = Arc::new(MxlFlow::new(&e.shm_base_dir(), &e.domain_id(), &out_flow_id(id), &label, rate, ch, rate as usize * RING_S, 256, "rack"));
    wbs_mxl::register_flow(f.clone());
    wbs_log::info("racks", &format!("{id}: writing {} ({ch} ch, {rate} Hz) as '{label}'", f.flow_id));
    let mut g = lock(m);
    g.channels = ch;
    g.rate = rate;
    g.out = Some(f);
}
