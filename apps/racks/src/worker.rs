// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The thread of one rack module: it receives the source flow (and the KEY flow), runs the module's DSP (Digital Signal Processing) and writes
//! the output flow.
//!
//! A module that splits its input into ways (the M418 Crossover, XTM.WBSps.ca#127: `Dsp::ways()` > 1) writes each
//! way as its own flow, `wbs-xov-<n>-<way>` (n: the module's copy, M418 → 1, M418.3 → 3), labelled
//! `<source>.Way<k>`, instead of the one output flow. Out (the rack's IN off): its ways are silent.
//!
//! Why a separate file: the audio thread is one job, apart from the API (Application Programming Interface) (lib.rs) and the settings (store.rs).
//! lib.rs (`post`) and store.rs (`start`) call `set_source`.

use crate::{model_of, out_flow_id, word, Shared};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::Duration;
use wbs_mxl::{engine, MxlFlow};
use wbs_rackio::pace::{loud, Pace, REST_WAKE};
use wbs_rackio::{lock, peaks_at_rate, IdleWait, Reader, MAX_BLOCK, MAX_CHANNELS, RING_S};

/// How often the watch looks for the missing sources: a module plays within this time after its source appears.
const LOOK_FOR_SOURCE: Duration = Duration::from_secs(1);

/// Points module `id` at the flow `source` (empty: no flow). The module's thread stops and, with a source, starts again.
///
/// Why: a new SOURCE or a new KEY needs a new thread, because the thread opens both flows when it starts.
/// With no source, the module's output flow goes away.
pub(crate) fn set_source(id: &str, module: &Shared, source: String) {
    let old = {
        let mut locked = lock(module);
        if locked.source == source && (source.is_empty() || locked.stop.is_some()) {
            return;
        }
        locked.source = source.clone();
        locked.error.clear();
        locked.stop.take()
    };
    if let Some(stop) = old {
        stop.store(true, Ordering::Release);
    }
    if source.is_empty() {
        close_output(module);
        wbs_log::info("racks", &format!("{id}: no source; its flow is gone"));
        return;
    }
    let stop = Arc::new(AtomicBool::new(false));
    lock(module).stop = Some(stop.clone());
    let entry = Waiting { id: id.to_string(), module: module.clone(), source, stop };
    wbs_log::info("racks", &format!("{}: receiving {}", entry.id, entry.source));
    if Reader::open(&entry.source).is_some() {
        start_worker(entry);
    } else {
        wait_for_source(entry);
    }
}

/// A module whose source is not there.
struct Waiting {
    id: String,
    module: Shared,
    source: String,
    /// Set when the module gets another source (or none): the entry then leaves the watch.
    stop: Arc<AtomicBool>,
}

/// The modules that wait for their sources. Why: one thread looks for all of them.
static WAITING: Mutex<Vec<Waiting>> = Mutex::new(Vec::new());

/// Starts the thread of a module whose source is there.
fn start_worker(entry: Waiting) {
    std::thread::Builder::new().name(format!("rack-{}", entry.id)).spawn(move || worker(entry)).ok();
}

/// Puts a module on the watch of the missing sources.
///
/// Why: a thread for each module that retried each second ran for flows that did not exist: 23 of 51 modules on a
/// running Tap (Ward-Beck-Audio-Tap#38).
fn wait_for_source(entry: Waiting) {
    lock(&entry.module).error = format!("{}: not found", entry.source);
    lock(&WAITING).push(entry);
    static WATCH: Once = Once::new();
    WATCH.call_once(|| {
        std::thread::Builder::new()
            .name("racks-watch".into())
            .spawn(|| loop {
                std::thread::sleep(LOOK_FOR_SOURCE);
                // The sources are opened with the list free: a look in shared memory can take a while.
                let waiting = std::mem::take(&mut *lock(&WAITING));
                let mut waiting = waiting;
                let found = take_found(&mut waiting, |source| Reader::open(source).is_some());
                lock(&WAITING).append(&mut waiting);
                found.into_iter().for_each(start_worker);
            })
            .ok();
    });
}

/// Takes the entries whose source `there` finds out of `waiting`, and drops the stopped ones.
fn take_found(waiting: &mut Vec<Waiting>, mut there: impl FnMut(&str) -> bool) -> Vec<Waiting> {
    let mut found = Vec::new();
    for entry in std::mem::take(waiting) {
        if entry.stop.load(Ordering::Acquire) {
            continue;
        }
        if there(&entry.source) {
            found.push(entry);
        } else {
            waiting.push(entry);
        }
    }
    found
}

/// Removes the module's output flow from the MXL (Media eXchange Layer) pool and clears its channels and peaks.
///
/// Why: a module with no source must not leave an old flow that the router or the meters can still patch.
fn close_output(module: &Shared) {
    let out = {
        let mut locked = lock(module);
        locked.channels = 0;
        locked.in_peak.clear();
        locked.out_peak.clear();
        locked.out.take()
    };
    if let Some(flow) = out {
        wbs_mxl::unregister_flow(&flow.flow_id);
        flow.close();
    }
}

/// Gives the flow id of way `k` (1-based) of split module `id`: wbs-xov-<n>-<k>. Why: the zones and the router find
/// a crossover's ways by these ids (issue #127: "2…6 output flows named wbs-xov-<n>-<way>").
pub fn way_flow_id(id: &str, way: usize) -> String {
    let copy_number = id.split_once('.').and_then(|(_, copy_text)| copy_text.parse::<usize>().ok()).unwrap_or(1);
    format!("wbs-xov-{copy_number}-{way}")
}

/// Fits the ways' flows of split module `id` to `n` ways of the reader's width and rate, labelled
/// `<source label>.Way<k>`. Why: the ways follow the source (any width, any rate) and the WAYS knob.
fn fit_ways(id: &str, flows: &mut Vec<Arc<MxlFlow>>, way_count: usize, reader: &Reader) {
    let (channel_count, rate) = (reader.channels(), reader.rate());
    let fits = |flow: &Arc<MxlFlow>, index: usize| flow.channel_count == channel_count && flow.sample_rate == rate && flow.flow_id == way_flow_id(id, index + 1);
    if flows.len() == way_count && flows.iter().enumerate().all(|(index, flow)| fits(flow, index)) {
        return;
    }
    close_ways(flows);
    let mxl_engine = engine();
    for way in 1..=way_count {
        let label = format!("{}.Way{way}", reader.label());
        let flow = Arc::new(MxlFlow::new(&mxl_engine.shm_base_dir(), &mxl_engine.domain_id(), &way_flow_id(id, way), &label, rate, channel_count, rate as usize * RING_S, 256, "rack"));
        wbs_mxl::register_flow(flow.clone());
        flows.push(flow);
    }
    wbs_log::info("racks", &format!("{id}: writing {way_count} ways ({channel_count} ch, {rate} Hz) as {}", way_flow_id(id, 1).trim_end_matches("-1")));
}

/// Removes the ways' flows from the MXL pool. Why: a stopped crossover leaves no flow to patch.
fn close_ways(flows: &mut Vec<Arc<MxlFlow>>) {
    for flow in flows.drain(..) {
        wbs_mxl::unregister_flow(&flow.flow_id);
        flow.close();
    }
}

/// Runs one module until `stop` is set: it reads the new audio of its source, runs the DSP on it and writes it out.
///
/// Why: each rack module is an MXL receiver, its DSP and an MXL transmitter. The thread opens the source again when
/// the writer goes away or when 2 s pass with no frame (the flow can be made again in a different place). A source
/// that is gone ends the thread: the module goes back on the watch (`wait_for_source`).
fn worker(entry: Waiting) {
    let (id, module, stop) = (entry.id.as_str(), &entry.module, entry.stop.as_ref());
    // Real-time first: a 1 millisecond loop must not wait behind the load (Ward-Beck-Audio-Tap#34).
    let _ = wbs_rackio::rt::promote(wbs_rackio::rt::PRIO);
    let (source, key_source) = { let locked = lock(module); (locked.source.clone(), locked.key.clone()) };
    let mut reader: Option<Reader> = None;
    // The KEY input. The thread reads it beside the source, as far as the KEY flow has data. Where the KEY flow
    // has no data, the module keys from itself.
    let mut key: Option<Reader> = None;
    let mut key_cursor = 0usize;
    let mut key_tried = std::time::Instant::now() - Duration::from_secs(10);
    let mut cursor = 0usize;
    // The last frame that came. Why: 2 s with no frame opens the source again.
    let mut last_frame = std::time::Instant::now();
    // The thread sleeps until the source writes again (Tap #30), not a 5 milliseconds poll.
    let mut idle = IdleWait::new(Duration::from_millis(5));
    // A split module's ways: their flows and their buffers (kept, so a block does not allocate them again).
    let mut way_flows: Vec<Arc<MxlFlow>> = Vec::new();
    let mut way_buffers: Vec<Vec<Vec<f32>>> = Vec::new();
    // The pace of the loop: 2 milliseconds while there is sound, one pass each 80 milliseconds at rest (Tap #31).
    let mut pace = Pace::new(std::time::Instant::now(), ACTIVE_WAKE, REST_WAKE);
    while !stop.load(Ordering::Acquire) {
        if reader.is_none() {
            reader = Reader::open(&source);
            match &reader {
                Some(opened) if (1..=MAX_CHANNELS).contains(&opened.channels()) => {
                    cursor = opened.head().unwrap_or(0);
                    idle.follow(opened);
                    last_frame = std::time::Instant::now();
                    open_output(id, module, opened);
                }
                Some(opened) => {
                    lock(module).error = format!("{} has {} channels (1 … {MAX_CHANNELS})", source, opened.channels());
                    reader = None;
                    std::thread::sleep(Duration::from_secs(2));
                    continue;
                }
                None => {
                    close_ways(&mut way_flows);
                    wait_for_source(entry);
                    return;
                }
            }
        }
        let reader_now = reader.as_ref().unwrap();
        // The commit count before the head, so that a commit after this look ends the wait at once.
        let seen = idle.seen();
        let Some(head) = reader_now.head() else {
            // The writer went away. Look for the flow again.
            reader = None;
            continue;
        };
        let length = reader_now.len().max(1);
        let mut available = (head + length - cursor) % length;
        if available > MAX_BLOCK {
            cursor = (head + length - MAX_BLOCK) % length;
            available = MAX_BLOCK;
        }
        if available == 0 {
            if last_frame.elapsed() > Duration::from_secs(2) {
                // 2 s with no frame. Another writer can have made the flow again: open it again.
                reader = None;
                idle.clear();
                last_frame = std::time::Instant::now();
                continue;
            }
            idle.wait(seen, reader_now);
            continue;
        }
        last_frame = std::time::Instant::now();
        let mut channels = reader_now.read(cursor, available);
        cursor = (cursor + available) % length;
        let rate = reader_now.rate();
        if !key_source.is_empty() && key.is_none() && key_tried.elapsed() >= Duration::from_secs(1) {
            key_tried = std::time::Instant::now();
            key = Reader::open(&key_source).filter(|candidate| (1..=MAX_CHANNELS).contains(&candidate.channels()));
            match &key {
                Some(opened) => { key_cursor = opened.head().unwrap_or(0); lock(module).key_label = opened.label(); }
                None => lock(module).error = format!("KEY {key_source}: not found (keying from itself)"),
            }
        }
        let keyed: Vec<Vec<f32>> = match &key {
            Some(key_reader) => match key_reader.head() {
                Some(key_head) => {
                    let key_length = key_reader.len().max(1);
                    let mut key_available = (key_head + key_length - key_cursor) % key_length;
                    if key_available > MAX_BLOCK { key_cursor = (key_head + key_length - MAX_BLOCK) % key_length; key_available = MAX_BLOCK; }
                    let key_available = key_available.min(available);
                    let block = key_reader.read(key_cursor, key_available);
                    key_cursor = (key_cursor + key_available) % key_length;
                    block
                }
                None => { key = None; Vec::new() }
            },
            None => Vec::new(),
        };
        let ways = lock(module).insert.dsp.ways();
        if ways > 1 {
            fit_ways(id, &mut way_flows, ways, reader_now);
            {
                let mut locked = lock(module);
                peaks_at_rate(&channels, &mut locked.in_peak, rate);
                if locked.insert.on {
                    let inputs: Vec<&[f32]> = channels.iter().map(|channel| channel.as_slice()).collect();
                    locked.insert.dsp.split(rate, &inputs, &mut way_buffers);
                } else {
                    way_buffers.resize_with(ways, Vec::new);
                    for way in way_buffers.iter_mut() {
                        way.resize_with(channels.len(), Vec::new);
                        way.iter_mut().zip(&channels).for_each(|(output, input)| { output.clear(); output.resize(input.len(), 0.0); });
                    }
                }
                locked.error.clear();
            }
            let heard = loud(&channels) || way_buffers.iter().any(|way| loud(way));
            for (flow, way) in way_flows.iter().zip(&way_buffers) {
                let planar: Vec<Vec<f64>> = way.iter().map(|channel| channel.iter().map(|sample| *sample as f64).collect()).collect();
                wbs_mxl::write_planar(flow, &planar);
            }
            std::thread::sleep(pace.after(heard, std::time::Instant::now()));
            continue;
        }
        close_ways(&mut way_flows);
        // `heard_in`: sound in or in the KEY this pass. Why: the module rests after TAIL with none (Pace).
        let (out, heard_in) = {
            let mut locked = lock(module);
            // The KEY level makes the key louder or softer. When the module keys from itself, the key is a copy of
            // the program.
            let mut keyed = keyed;
            if locked.key_decibels != 0.0 && locked.insert.dsp.keyed() {
                let gain = 10f32.powf(locked.key_decibels / 20.0);
                if keyed.is_empty() { keyed = channels.clone(); }
                keyed.iter_mut().for_each(|channel| channel.iter_mut().for_each(|sample| *sample *= gain));
            }
            if key.is_some() || key_source.is_empty() { locked.error.clear(); }
            peaks_at_rate(&channels, &mut locked.in_peak, rate);
            let heard_in = loud(&channels) || loud(&keyed);
            if !keyed.is_empty() { peaks_at_rate(&keyed, &mut locked.key_peak, rate); }
            if locked.insert.on {
                let mut slices: Vec<&mut [f32]> = channels.iter_mut().map(|channel| channel.as_mut_slice()).collect();
                let key_slices: Vec<&[f32]> = keyed.iter().map(|channel| channel.as_slice()).collect();
                locked.insert.dsp.process_keyed(rate, &mut slices, &key_slices);
            }
            peaks_at_rate(&channels, &mut locked.out_peak, rate);
            (locked.out.clone(), heard_in)
        };
        let heard = heard_in || loud(&channels);
        if let Some(flow) = out {
            let planar: Vec<Vec<f64>> = channels.iter().map(|channel| channel.iter().map(|sample| *sample as f64).collect()).collect();
            wbs_mxl::write_planar(&flow, &planar);
        }
        std::thread::sleep(pace.after(heard, std::time::Instant::now()));
    }
    close_ways(&mut way_flows);
}

/// The pass of a module while there is sound: 2 milliseconds, so that its output follows the source closely. At rest it
/// is `REST_WAKE`, one block each 80 milliseconds (wbs-rackio pace.rs, Ward-Beck-Audio-Tap#31).
const ACTIVE_WAKE: Duration = Duration::from_millis(2);

/// Opens the module's output flow: as many channels as its source, at the source's rate, with the label
/// "<source label>.<word>". It keeps the flow when nothing changed.
///
/// Why: the output follows the source, so that the module works for any width and any rate.
fn open_output(id: &str, module: &Shared, reader: &Reader) {
    let (channel_count, rate) = (reader.channels(), reader.rate());
    let label = format!("{}.{}", reader.label(), word(model_of(id)));
    {
        let mut locked = lock(module);
        locked.source_label = reader.label();
        if locked.out.as_ref().is_some_and(|flow| flow.channel_count == channel_count && flow.sample_rate == rate && flow.label == label) {
            return;
        }
    }
    close_output(module);
    let mxl_engine = engine();
    let flow = Arc::new(MxlFlow::new(&mxl_engine.shm_base_dir(), &mxl_engine.domain_id(), &out_flow_id(id), &label, rate, channel_count, rate as usize * RING_S, 256, "rack"));
    wbs_mxl::register_flow(flow.clone());
    wbs_log::info("racks", &format!("{id}: writing {} ({channel_count} ch, {rate} Hz) as '{label}'", flow.flow_id));
    let mut locked = lock(module);
    locked.channels = channel_count;
    locked.rate = rate;
    locked.out = Some(flow);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A module whose source is not there has no thread; it is received when the source appears, and a new source or
    /// none takes it off the watch. Why: Ward-Beck-Audio-Tap#38.
    #[test]
    fn a_missing_source_waits_with_no_thread() {
        let stop = Arc::new(AtomicBool::new(false));
        let gone = Arc::new(AtomicBool::new(true));
        let waiting = |id: &str, source: &str, stop: &Arc<AtomicBool>| Waiting { id: id.into(), module: Arc::new(Mutex::new(crate::Module::new("M466.2").unwrap())), source: source.into(), stop: stop.clone() };
        let mut list = vec![waiting("m1", "there", &stop), waiting("m2", "not-there", &stop), waiting("m3", "there", &gone)];
        let found = take_found(&mut list, |source| source == "there");
        assert_eq!(found.iter().map(|entry| entry.id.as_str()).collect::<Vec<_>>(), ["m1"], "the source that appeared");
        assert_eq!(list.iter().map(|entry| entry.id.as_str()).collect::<Vec<_>>(), ["m2"], "a stopped one leaves the watch");
    }
}
