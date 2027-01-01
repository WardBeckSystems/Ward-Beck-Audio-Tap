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
//!
//! The opener thread of the module (wbs_rackio opener.rs, clerk.rs) opens and closes the source and the KEY, and makes the
//! output flows. Each buffer stays from pass to pass, so that a pass opens no file and allocates nothing
//! (WardBeckSystems/WBSps.ca-Site-building-tools#64; allocation_tests.rs is the proof).

use crate::clerk::{close_output, Link, RackClerk, KEY, PLACES, SOURCE};
use crate::Shared;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Once};
use std::time::{Duration, Instant};
use wbs_mxl::CommitWatch;
use wbs_rackio::block_loop::{self, BlockWorker};
use wbs_rackio::opener::Opener;
use wbs_rackio::pace::{loud, Pace, REST_WAKE};
use wbs_rackio::{lock, peaks_at_rate, Buffers, HeldReader, Reader, MAXIMUM_CHANNELS};

/// How often the watch looks for the missing sources: a module plays within this time after its source appears.
const LOOK_FOR_SOURCE: Duration = Duration::from_secs(1);

/// Points module `id` at the flow `source` (empty: no flow). The module's thread stops and, with a source, starts again.
///
/// Why: a new SOURCE or a new KEY needs a new thread, because the thread wants both flows when it starts.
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

/// Runs one module until its stop flag is set, or its source goes away, in the loop that the audio workers share
/// (wbs_rackio `block_loop`).
///
/// Why: each rack module is an MXL (Media eXchange Layer) receiver, its DSP and an MXL transmitter. The opener thread opens
/// the source again when the writer goes away (the flow can be made again in a different place). A source that is gone ends
/// the thread: the module goes back on the watch (`wait_for_source`).
fn worker(entry: Waiting) {
    let done = AtomicBool::new(false);
    let link = Arc::new(Link::default());
    let opener = Opener::start("rack-open", PLACES, RackClerk::new(&entry.id, &entry.module, &entry.stop, &link));
    block_loop::run(|| Worker::new(entry, &done, opener, link, Instant::now), Some(&done));
}

/// What the thread of one module keeps from one pass to the next.
///
/// Why: `pass` (wbs_rackio `BlockWorker`) does one block and comes back, so a test can drive the module one pass at a
/// time.
struct Worker<'done> {
    module: Shared,
    /// The entry of the watch: its stop flag, and what goes back on the watch when the source is gone.
    entry: Option<Waiting>,
    /// Set when the module's thread must end; the loop looks at it before each pass.
    done: &'done AtomicBool,
    opener: Opener,
    link: Arc<Link>,
    /// The monotonic clock. A test gives its own.
    now: fn() -> Instant,
    reader: Option<HeldReader>,
    /// The thread sleeps until the source writes again (Tap #30), not a 5 milliseconds poll.
    watch: Option<Arc<CommitWatch>>,
    /// The KEY input. The thread reads it beside the source, as far as the KEY flow has data. Where the KEY flow
    /// has no data, the module keys from itself.
    key: Option<HeldReader>,
    buffers: RackBuffers,
    /// The pace of the loop: 2 milliseconds while there is sound, one pass each 80 milliseconds at rest (Tap #31).
    pace: Pace,
    /// Set by `rewire` when this pass has no block to work on: the wait of the pass.
    hold: Option<Duration>,
}

/// The blocks that the worker keeps from pass to pass.
struct RackBuffers {
    /// The block of the source, on which the DSP works.
    block: Buffers<f32>,
    /// The KEY after its level.
    key: Buffers<f32>,
    /// The ways of a split module.
    ways: Vec<Vec<Vec<f32>>>,
    /// The block in double precision, as the writer takes it.
    written: Buffers<f64>,
    /// The block through the insert that leaves after a change of letter (pair.rs).
    leaving: Buffers<f32>,
}

/// The size of the block of one pass.
#[derive(Clone, Copy)]
struct Frames {
    channel_count: usize,
    frame_count: usize,
    rate: u32,
}

impl<'done> Worker<'done> {
    /// Makes the worker of the module of `entry`, with no flow open yet.
    fn new(entry: Waiting, done: &'done AtomicBool, mut opener: Opener, link: Arc<Link>, now: fn() -> Instant) -> Worker<'done> {
        {
            let locked = lock(&entry.module);
            opener.want(SOURCE, &locked.source, now());
            opener.want(KEY, &locked.key, now());
        }
        Worker {
            module: entry.module.clone(),
            entry: Some(entry),
            done,
            opener,
            link,
            now,
            reader: None,
            watch: None,
            key: None,
            buffers: RackBuffers { block: Buffers::new(MAXIMUM_CHANNELS), key: Buffers::new(MAXIMUM_CHANNELS), ways: Vec::new(), written: Buffers::new(MAXIMUM_CHANNELS), leaving: Buffers::new(MAXIMUM_CHANNELS) },
            pace: Pace::new(now(), ACTIVE_WAKE, REST_WAKE),
            hold: None,
        }
    }

    /// Ends the thread when the module's stop flag is set: the ways' flows go away. Gives true then.
    fn stopped(&mut self) -> bool {
        if !self.entry.as_ref().is_some_and(|entry| entry.stop.load(Ordering::Acquire)) {
            return false;
        }
        self.link.close_ways();
        self.done.store(true, Ordering::Release);
        true
    }

    /// Gives back the flows that are gone, and takes those that were opened. Gives the wait of a pass that has no source to
    /// read.
    fn meet(&mut self) -> Option<Duration> {
        if self.link.is_missing.load(Ordering::Acquire) {
            self.give_back();
            return Some(Duration::ZERO);
        }
        let now = (self.now)();
        for (place, held) in [(SOURCE, &mut self.reader), (KEY, &mut self.key)] {
            if let Some(gone) = held.take_if(|reader| reader.is_let_go()) {
                if place == SOURCE {
                    self.watch = None;
                }
                self.opener.again(place, gone, now);
            }
        }
        let Worker { opener, link, reader, watch, key, .. } = self;
        opener.meet(|place, opened| {
            if place == KEY {
                return key.replace(opened);
            }
            watch.clone_from(&lock(&link.watch));
            reader.replace(opened)
        });
        match &self.reader {
            Some(_) => None,
            None if self.opener.is_waiting(SOURCE, now) => Some(POLL),
            None => Some(REST_WAKE),
        }
    }

    /// Puts the module back on the watch of the missing sources, and ends the thread.
    fn give_back(&mut self) {
        self.link.close_ways();
        if let Some(entry) = self.entry.take() {
            wait_for_source(entry);
        }
        self.done.store(true, Ordering::Release);
    }

    /// Reads the new frames of the source into `buffers.block`. With none, it waits for the writer and gives the rest of the
    /// wait.
    fn read_source(&mut self) -> Result<Frames, Duration> {
        let Some(reader) = &mut self.reader else { return Err(Duration::ZERO) };
        // The commit count before the head, so that a commit after this look ends the wait at once.
        let seen = self.watch.as_ref().map_or(0, |watch| watch.seen());
        let frame_count = reader.available().ok_or(Duration::ZERO)?; // None: the writer went away
        if frame_count == 0 {
            return match &self.watch {
                Some(watch) => {
                    watch.wait(seen, wbs_mxl::WAKE_TIMEOUT);
                    Err(Duration::ZERO)
                }
                None => Err(POLL),
            };
        }
        let channels = reader.read(frame_count, frame_count);
        let block = self.buffers.block.silent(channels.len(), frame_count);
        block.iter_mut().zip(channels).for_each(|(copy, channel)| copy.copy_from_slice(channel));
        Ok(Frames { channel_count: block.len(), frame_count, rate: reader.reader().rate() })
    }

    /// Reads the KEY flow, at most as many frames as the source gave.
    fn read_key(&mut self, source_frames: usize) {
        if let Some(key) = &mut self.key {
            if let Some(ready) = key.available() {
                let ready = ready.min(source_frames);
                key.read(ready, ready);
            }
        }
    }

    /// Splits the block into the ways of a crossover and writes each way as its own flow. Gives the wait.
    fn split_into_ways(&mut self, frames: Frames, ways: usize) -> Duration {
        self.run_split(frames, ways);
        let RackBuffers { block, ways: way_buffers, written, .. } = &mut self.buffers;
        let heard = loud(block.first(frames.channel_count)) || way_buffers.iter().any(|way| loud(way));
        let flows = lock(&self.link.ways);
        for (flow, way) in flows.iter().zip(way_buffers.iter()).filter(|(flow, way)| flow.channel_count == way.len()) {
            wbs_mxl::write_planar(flow, double_precision(way, written));
        }
        if flows.len() != ways {
            self.opener.ask(); // the WAYS knob moved
        }
        drop(flows);
        self.pace.after(heard, (self.now)())
    }

    /// Fills the buffers of the ways: the DSP's split, or silence while the module is out.
    fn run_split(&mut self, frames: Frames, ways: usize) {
        let RackBuffers { block, ways: way_buffers, .. } = &mut self.buffers;
        let channels = block.first(frames.channel_count);
        let mut locked = lock(&self.module);
        peaks_at_rate(channels, &mut locked.in_peak, frames.rate);
        if locked.insert.on {
            locked.insert.dsp.split(frames.rate, &slices_of(channels)[..channels.len()], way_buffers);
        } else {
            silent_ways(way_buffers, ways, channels);
        }
        locked.error.clear();
    }

    /// Runs the DSP on the block, with its KEY, and writes the module's one output flow. Gives the wait.
    fn process_and_write(&mut self, frames: Frames) -> Duration {
        // `heard_in`: sound in or in the KEY this pass. Why: the module rests after TAIL with none (Pace).
        let heard_in = self.run_insert(frames);
        let heard = heard_in || loud(self.buffers.block.first(frames.channel_count));
        self.pace.after(heard, (self.now)())
    }

    /// Runs the module's DSP on the block in place, holds its peaks and writes the output. Gives whether sound came in.
    fn run_insert(&mut self, frames: Frames) -> bool {
        let RackBuffers { block, key: key_buffer, written, leaving: leaving_buffer, .. } = &mut self.buffers;
        let channels = block.first_mutable(frames.channel_count);
        let keyed = self.key.as_ref().filter(|key| !key.is_let_go()).map_or(&[][..], |key| key.block());
        let mut locked = lock(&self.module);
        let locked = &mut *locked;
        let keyed = level_key(locked, frames.rate, keyed, channels, key_buffer);
        if self.key.is_some() || self.opener.source(KEY).is_empty() {
            locked.error.clear();
        }
        peaks_at_rate(channels, &mut locked.in_peak, frames.rate);
        let heard_in = loud(channels) || loud(keyed);
        if !keyed.is_empty() {
            peaks_at_rate(keyed, &mut locked.key_peak, frames.rate);
        }
        // After a change of letter (pair.rs) the insert that leaves gets the same block, before the one in use changes it.
        let old = match &locked.leaving {
            Some(leaving) if !leaving.is_over() => {
                let copy = leaving_buffer.silent(channels.len(), frames.frame_count);
                copy.iter_mut().zip(channels.iter()).for_each(|(copy, channel)| copy.copy_from_slice(channel));
                Some(copy)
            }
            _ => None,
        };
        if locked.insert.on {
            locked.insert.dsp.process_keyed(frames.rate, &mut mutable_slices_of(channels)[..frames.channel_count], &slices_of(keyed)[..keyed.len()]);
        }
        if let (Some(old), Some(leaving)) = (old, &mut locked.leaving) {
            if leaving.insert.on {
                leaving.insert.dsp.process_keyed(frames.rate, &mut mutable_slices_of(old)[..frames.channel_count], &[]);
            }
            leaving.blend(frames.rate, channels, old);
        }
        peaks_at_rate(channels, &mut locked.out_peak, frames.rate);
        // Under the lock of the module: the clerk takes the flow out under it before it closes it.
        if let Some(flow) = &locked.out {
            wbs_mxl::write_planar(flow, double_precision(channels, written));
        }
        heard_in
    }
}

/// The KEY level makes the key louder or softer. When the module keys from itself, the key is a copy of the program.
/// With the sidechain equaliser IN, the key also goes through its bands (sidechain.rs).
fn level_key<'key>(module: &mut crate::Module, rate: u32, keyed: &'key [Vec<f32>], program: &[Vec<f32>], buffer: &'key mut Buffers<f32>) -> &'key [Vec<f32>] {
    if !module.insert.dsp.keyed() {
        return keyed;
    }
    if module.sidechain.setting.on {
        return module.sidechain.feed(rate, module.key_decibels, keyed, program, buffer);
    }
    if module.key_decibels == 0.0 {
        return keyed;
    }
    let gain = 10f32.powf(module.key_decibels / 20.0);
    let heard = if keyed.is_empty() { program } else { keyed };
    let louder = buffer.silent(heard.len(), heard.first().map_or(0, Vec::len));
    for (louder, channel) in louder.iter_mut().zip(heard) {
        louder.iter_mut().zip(channel).for_each(|(sample, original)| *sample = original * gain);
    }
    louder
}

/// Gives `channels` as slices that the DSP changes, on the stack.
fn mutable_slices_of(channels: &mut [Vec<f32>]) -> [&mut [f32]; MAXIMUM_CHANNELS] {
    let mut slices: [&mut [f32]; MAXIMUM_CHANNELS] = std::array::from_fn(|_| <&mut [f32]>::default());
    slices.iter_mut().zip(channels.iter_mut()).for_each(|(slice, channel)| *slice = channel);
    slices
}

/// Gives `channels` as slices on the stack. Why: the DSP takes slices, and a list of them would allocate in each pass.
fn slices_of(channels: &[Vec<f32>]) -> [&[f32]; MAXIMUM_CHANNELS] {
    std::array::from_fn(|channel_index| channels.get(channel_index).map_or(&[][..], Vec::as_slice))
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

/// Gives the block in double precision, as the writer takes it, in `buffer`.
fn double_precision<'buffer>(channels: &[Vec<f32>], buffer: &'buffer mut Buffers<f64>) -> &'buffer [Vec<f64>] {
    let doubles = buffer.silent(channels.len(), channels.first().map_or(0, Vec::len));
    for (double, channel) in doubles.iter_mut().zip(channels) {
        double.iter_mut().zip(channel).for_each(|(double, sample)| *double = f64::from(*sample));
    }
    doubles
}

impl BlockWorker for Worker<'_> {
    /// Ends the thread when the module was stopped, or when its source is gone; else takes what was opened.
    fn rewire(&mut self) {
        self.hold = if self.stopped() { Some(Duration::ZERO) } else { self.meet() };
    }

    /// Works on the new frames of the source: the DSP, then the output. Gives the time to wait before the next pass.
    fn mix_block(&mut self) -> Duration {
        if let Some(wait) = self.hold.take() {
            return wait;
        }
        let frames = match self.read_source() {
            Ok(frames) => frames,
            Err(wait) => return wait,
        };
        self.read_key(frames.frame_count);
        let ways = lock(&self.module).insert.dsp.ways();
        if ways > 1 {
            return self.split_into_ways(frames, ways);
        }
        if !lock(&self.link.ways).is_empty() {
            self.opener.ask(); // the module splits no more
        }
        self.process_and_write(frames)
    }
}

/// The pass of a module while there is sound: 2 milliseconds, so that its output follows the source closely. At rest it
/// is `REST_WAKE`, one block each 80 milliseconds (wbs-rackio pace.rs, Ward-Beck-Audio-Tap#31).
const ACTIVE_WAKE: Duration = Duration::from_millis(2);

/// The wait for the next frames of a source whose commits cannot be watched, or that is being opened.
const POLL: Duration = Duration::from_millis(5);

#[cfg(test)]
#[path = "worker_pass_tests.rs"]
mod pass_tests;

/// The recorded blocks of a run.
#[cfg(test)]
#[path = "recording_tests.rs"]
pub(crate) mod recording_tests;

/// The proof that a warm pass allocates nothing and opens no file, and what comes later.
#[cfg(test)]
#[path = "allocation_tests.rs"]
mod allocation_tests;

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
