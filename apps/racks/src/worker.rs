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
use std::time::{Duration, Instant};
use wbs_mxl::{engine, MxlFlow};
use wbs_rackio::block_loop::{self, BlockWorker, Every};
use wbs_rackio::pace::{loud, Pace, REST_WAKE};
use wbs_rackio::{lock, peaks_at_rate, IdleWait, Reader, MAXIMUM_BLOCK, MAXIMUM_CHANNELS, RING_SECONDS};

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
        wbs_log::information("racks", &format!("{id}: no source; its flow is gone"));
        return;
    }
    let stop = Arc::new(AtomicBool::new(false));
    lock(module).stop = Some(stop.clone());
    let entry = Waiting { id: id.to_string(), module: module.clone(), source, stop };
    wbs_log::information("racks", &format!("{}: receiving {}", entry.id, entry.source));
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
    let (module, console) = id.split_once('@').unwrap_or((id, ""));
    let copy_number = module.split_once('.').and_then(|(_, copy_text)| copy_text.parse::<usize>().ok()).unwrap_or(1);
    let console = if console.is_empty() { String::new() } else { format!("-at-{}", console.to_ascii_lowercase()) };
    format!("wbs-xov-{copy_number}-{way}{console}")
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
        let flow = Arc::new(MxlFlow::new(&mxl_engine.shared_memory_base_folder(), &mxl_engine.domain_id(), &way_flow_id(id, way), &label, rate, channel_count, rate as usize * RING_SECONDS, 256, "rack"));
        wbs_mxl::register_flow(flow.clone());
        flows.push(flow);
    }
    wbs_log::information("racks", &format!("{id}: writing {way_count} ways ({channel_count} ch, {rate} Hz) as {}", way_flow_id(id, 1).trim_end_matches("-1")));
}

/// Removes the ways' flows from the MXL pool. Why: a stopped crossover leaves no flow to patch.
fn close_ways(flows: &mut Vec<Arc<MxlFlow>>) {
    for flow in flows.drain(..) {
        wbs_mxl::unregister_flow(&flow.flow_id);
        flow.close();
    }
}

/// Runs one module until its stop flag is set, or its source goes away, in the loop that the audio workers share
/// (wbs_rackio `block_loop`).
///
/// Why: each rack module is an MXL receiver, its DSP and an MXL transmitter. The thread opens the source again when
/// the writer goes away or when 2 s pass with no frame (the flow can be made again in a different place). A source
/// that is gone ends the thread: the module goes back on the watch (`wait_for_source`).
fn worker(entry: Waiting) {
    let done = AtomicBool::new(false);
    block_loop::run(|| Worker::new(entry, &done), Some(&done));
}

/// What the thread of one module keeps from one pass to the next.
///
/// Why: `pass` (wbs_rackio `BlockWorker`) does one block and comes back, so a test can drive the module one pass at a
/// time.
struct Worker<'done> {
    id: String,
    module: Shared,
    /// The entry of the watch: its stop flag, and what goes back on the watch when the source is gone.
    entry: Option<Waiting>,
    /// Set when the module's thread must end; the loop looks at it before each pass.
    done: &'done AtomicBool,
    source: String,
    key_source: String,
    reader: Option<Reader>,
    /// The KEY input. The thread reads it beside the source, as far as the KEY flow has data. Where the KEY flow
    /// has no data, the module keys from itself.
    key: Option<Reader>,
    key_cursor: usize,
    /// Opens the KEY flow that is missing, at most once a second.
    key_tries: Every,
    cursor: usize,
    /// The last frame that came. Why: 2 s with no frame opens the source again.
    last_frame: Instant,
    /// The thread sleeps until the source writes again (Tap #30), not a 5 milliseconds poll.
    idle: IdleWait,
    /// A split module's ways: their flows.
    way_flows: Vec<Arc<MxlFlow>>,
    /// The buffers of the ways (kept, so a block does not allocate them again).
    way_buffers: Vec<Vec<Vec<f32>>>,
    /// The pace of the loop: 2 milliseconds while there is sound, one pass each 80 milliseconds at rest (Tap #31).
    pace: Pace,
    /// Set by `rewire` when this pass has no block to work on: the wait of the pass.
    hold: Option<Duration>,
}

/// The new frames of one pass.
struct Frames {
    channels: Vec<Vec<f32>>,
    frame_count: usize,
    rate: u32,
}

impl<'done> Worker<'done> {
    /// Makes the worker of the module of `entry`, with no flow open yet.
    fn new(entry: Waiting, done: &'done AtomicBool) -> Worker<'done> {
        let (source, key_source) = { let locked = lock(&entry.module); (locked.source.clone(), locked.key.clone()) };
        Worker {
            id: entry.id.clone(),
            module: entry.module.clone(),
            entry: Some(entry),
            done,
            source,
            key_source,
            reader: None,
            key: None,
            key_cursor: 0,
            key_tries: Every::new(Duration::from_secs(1)),
            cursor: 0,
            last_frame: Instant::now(),
            idle: IdleWait::new(Duration::from_millis(5)),
            way_flows: Vec::new(),
            way_buffers: Vec::new(),
            pace: Pace::new(Instant::now(), ACTIVE_WAKE, REST_WAKE),
            hold: None,
        }
    }

    /// Ends the thread when the module's stop flag is set: the ways' flows go away. Gives true then.
    fn stopped(&mut self) -> bool {
        if !self.entry.as_ref().is_some_and(|entry| entry.stop.load(Ordering::Acquire)) {
            return false;
        }
        close_ways(&mut self.way_flows);
        self.done.store(true, Ordering::Release);
        true
    }

    /// Opens the source that is not open. Gives the wait of a pass that has no source to read.
    fn open_source(&mut self) -> Option<Duration> {
        if self.reader.is_some() {
            return None;
        }
        match Reader::open(&self.source) {
            Some(opened) if (1..=MAXIMUM_CHANNELS).contains(&opened.channels()) => {
                self.follow_source(opened);
                None
            }
            Some(opened) => {
                lock(&self.module).error = format!("{} has {} channels (1 … {MAXIMUM_CHANNELS})", self.source, opened.channels());
                Some(Duration::from_secs(2))
            }
            None => {
                self.give_back();
                Some(Duration::ZERO)
            }
        }
    }

    /// Takes the source that was just opened, from its head, and fits the output flow to it.
    fn follow_source(&mut self, opened: Reader) {
        self.cursor = opened.head().unwrap_or(0);
        self.idle.follow(&opened);
        self.last_frame = Instant::now();
        open_output(&self.id, &self.module, &opened);
        self.reader = Some(opened);
    }

    /// Puts the module back on the watch of the missing sources, and ends the thread.
    fn give_back(&mut self) {
        close_ways(&mut self.way_flows);
        if let Some(entry) = self.entry.take() {
            wait_for_source(entry);
        }
        self.done.store(true, Ordering::Release);
    }

    /// Reads the new frames of the source. With none, it waits for the writer (or opens the source again) and gives
    /// None.
    fn read_source(&mut self) -> Option<Frames> {
        let reader = self.reader.as_ref()?;
        // The commit count before the head, so that a commit after this look ends the wait at once.
        let seen = self.idle.seen();
        let Some(head) = reader.head() else {
            // The writer went away. Look for the flow again.
            self.reader = None;
            return None;
        };
        let length = reader.ring_length().max(1);
        let mut available = (head + length - self.cursor) % length;
        if available > MAXIMUM_BLOCK {
            self.cursor = (head + length - MAXIMUM_BLOCK) % length;
            available = MAXIMUM_BLOCK;
        }
        if available == 0 {
            self.wait_for_frames(seen);
            return None;
        }
        self.last_frame = Instant::now();
        let channels = reader.read(self.cursor, available);
        self.cursor = (self.cursor + available) % length;
        Some(Frames { channels, frame_count: available, rate: reader.rate() })
    }

    /// Waits for the writer's next commit. After 2 s with no frame it lets the source go: another writer can have made
    /// the flow again.
    fn wait_for_frames(&mut self, seen: u32) {
        if self.last_frame.elapsed() > Duration::from_secs(2) {
            self.reader = None;
            self.idle.clear();
            self.last_frame = Instant::now();
            return;
        }
        if let Some(reader) = &self.reader {
            self.idle.wait(seen, reader);
        }
    }

    /// Opens the KEY flow that is set and not open, at most once a second.
    fn open_key(&mut self) {
        if self.key_source.is_empty() || self.key.is_some() || !self.key_tries.due(Instant::now()) {
            return;
        }
        self.key = Reader::open(&self.key_source).filter(|candidate| (1..=MAXIMUM_CHANNELS).contains(&candidate.channels()));
        match &self.key {
            Some(opened) => {
                self.key_cursor = opened.head().unwrap_or(0);
                lock(&self.module).key_label = opened.label();
            }
            None => lock(&self.module).error = format!("KEY {}: not found (keying from itself)", self.key_source),
        }
    }

    /// Reads the KEY flow, at most as many frames as the source gave (empty: no KEY flow).
    fn read_key(&mut self, source_frames: usize) -> Vec<Vec<f32>> {
        let Some(key_reader) = &self.key else { return Vec::new() };
        let Some(key_head) = key_reader.head() else {
            self.key = None;
            return Vec::new();
        };
        let key_length = key_reader.ring_length().max(1);
        let mut key_available = (key_head + key_length - self.key_cursor) % key_length;
        if key_available > MAXIMUM_BLOCK {
            self.key_cursor = (key_head + key_length - MAXIMUM_BLOCK) % key_length;
            key_available = MAXIMUM_BLOCK;
        }
        let key_available = key_available.min(source_frames);
        let block = key_reader.read(self.key_cursor, key_available);
        self.key_cursor = (self.key_cursor + key_available) % key_length;
        block
    }

    /// Splits the block into the ways of a crossover and writes each way as its own flow. Gives the wait.
    fn split_into_ways(&mut self, frames: &Frames, ways: usize) -> Duration {
        if let Some(reader) = &self.reader {
            fit_ways(&self.id, &mut self.way_flows, ways, reader);
        }
        self.run_split(frames, ways);
        let heard = loud(&frames.channels) || self.way_buffers.iter().any(|way| loud(way));
        for (flow, way) in self.way_flows.iter().zip(&self.way_buffers) {
            wbs_mxl::write_planar(flow, &double_precision(way));
        }
        self.pace.after(heard, Instant::now())
    }

    /// Fills the buffers of the ways: the DSP's split, or silence while the module is out.
    fn run_split(&mut self, frames: &Frames, ways: usize) {
        let mut locked = lock(&self.module);
        peaks_at_rate(&frames.channels, &mut locked.in_peak, frames.rate);
        if locked.insert.on {
            let inputs: Vec<&[f32]> = frames.channels.iter().map(|channel| channel.as_slice()).collect();
            locked.insert.dsp.split(frames.rate, &inputs, &mut self.way_buffers);
        } else {
            silent_ways(&mut self.way_buffers, ways, &frames.channels);
        }
        locked.error.clear();
    }

    /// Runs the DSP on the block, with its KEY, and writes the module's one output flow. Gives the wait.
    fn process_and_write(&mut self, mut frames: Frames, keyed: Vec<Vec<f32>>) -> Duration {
        close_ways(&mut self.way_flows);
        // `heard_in`: sound in or in the KEY this pass. Why: the module rests after TAIL with none (Pace).
        let (out, heard_in) = self.run_insert(&mut frames, keyed);
        let heard = heard_in || loud(&frames.channels);
        if let Some(flow) = out {
            wbs_mxl::write_planar(&flow, &double_precision(&frames.channels));
        }
        self.pace.after(heard, Instant::now())
    }

    /// Runs the module's DSP on the block in place and holds its peaks. Gives the output flow and whether sound came in.
    fn run_insert(&self, frames: &mut Frames, keyed: Vec<Vec<f32>>) -> (Option<Arc<MxlFlow>>, bool) {
        let mut locked = lock(&self.module);
        let keyed = level_key(&locked, keyed, &frames.channels);
        if self.key.is_some() || self.key_source.is_empty() {
            locked.error.clear();
        }
        peaks_at_rate(&frames.channels, &mut locked.in_peak, frames.rate);
        let heard_in = loud(&frames.channels) || loud(&keyed);
        if !keyed.is_empty() {
            peaks_at_rate(&keyed, &mut locked.key_peak, frames.rate);
        }
        if locked.insert.on {
            let mut slices: Vec<&mut [f32]> = frames.channels.iter_mut().map(|channel| channel.as_mut_slice()).collect();
            let key_slices: Vec<&[f32]> = keyed.iter().map(|channel| channel.as_slice()).collect();
            locked.insert.dsp.process_keyed(frames.rate, &mut slices, &key_slices);
        }
        peaks_at_rate(&frames.channels, &mut locked.out_peak, frames.rate);
        (locked.out.clone(), heard_in)
    }
}

/// The KEY level makes the key louder or softer. When the module keys from itself, the key is a copy of the program.
fn level_key(module: &crate::Module, mut keyed: Vec<Vec<f32>>, program: &[Vec<f32>]) -> Vec<Vec<f32>> {
    if module.key_decibels == 0.0 || !module.insert.dsp.keyed() {
        return keyed;
    }
    let gain = 10f32.powf(module.key_decibels / 20.0);
    if keyed.is_empty() {
        keyed = program.to_vec();
    }
    keyed.iter_mut().for_each(|channel| channel.iter_mut().for_each(|sample| *sample *= gain));
    keyed
}

/// Makes `ways` silent ways of the shape of `channels`.
fn silent_ways(way_buffers: &mut Vec<Vec<Vec<f32>>>, ways: usize, channels: &[Vec<f32>]) {
    way_buffers.resize_with(ways, Vec::new);
    for way in way_buffers.iter_mut() {
        way.resize_with(channels.len(), Vec::new);
        way.iter_mut().zip(channels).for_each(|(output, input)| {
            output.clear();
            output.resize(input.len(), 0.0);
        });
    }
}

/// Gives the block in double precision, as the writer takes it.
fn double_precision(channels: &[Vec<f32>]) -> Vec<Vec<f64>> {
    channels.iter().map(|channel| channel.iter().map(|sample| *sample as f64).collect()).collect()
}

impl BlockWorker for Worker<'_> {
    /// Ends the thread when the module was stopped; else opens the source when it is not open.
    fn rewire(&mut self) {
        self.hold = if self.stopped() { Some(Duration::ZERO) } else { self.open_source() };
    }

    /// Works on the new frames of the source: the DSP, then the output. Gives the time to wait before the next pass.
    fn mix_block(&mut self) -> Duration {
        if let Some(wait) = self.hold.take() {
            return wait;
        }
        let Some(frames) = self.read_source() else {
            return Duration::ZERO; // `read_source` did the waiting
        };
        self.open_key();
        let keyed = self.read_key(frames.frame_count);
        let ways = lock(&self.module).insert.dsp.ways();
        if ways > 1 {
            self.split_into_ways(&frames, ways)
        } else {
            self.process_and_write(frames, keyed)
        }
    }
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
    // a console's module says so: "<console> <module> <source>.<word>"
    let label = match id.split_once('@') {
        Some((module_id, console)) => format!("{console} {module_id} {}.{}", reader.label(), word(model_of(id))),
        None => format!("{}.{}", reader.label(), word(model_of(id))),
    };
    {
        let mut locked = lock(module);
        locked.source_label = reader.label();
        if locked.out.as_ref().is_some_and(|flow| flow.channel_count == channel_count && flow.sample_rate == rate && flow.label == label) {
            return;
        }
    }
    close_output(module);
    let mxl_engine = engine();
    let flow = Arc::new(MxlFlow::new(&mxl_engine.shared_memory_base_folder(), &mxl_engine.domain_id(), &out_flow_id(id), &label, rate, channel_count, rate as usize * RING_SECONDS, 256, "rack"));
    wbs_mxl::register_flow(flow.clone());
    wbs_log::information("racks", &format!("{id}: writing {} ({channel_count} ch, {rate} Hz) as '{label}'", flow.flow_id));
    let mut locked = lock(module);
    locked.channels = channel_count;
    locked.rate = rate;
    locked.out = Some(flow);
}

#[cfg(test)]
#[path = "worker_pass_tests.rs"]
mod pass_tests;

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
