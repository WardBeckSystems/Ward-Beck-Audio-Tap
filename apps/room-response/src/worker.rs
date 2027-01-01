// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The worker of the room response (issue 346 of the XTM (Ward-Beck XTM console)): it writes the sweep's flow and records
//! the chosen input.
//!
//! Why a separate file: the clock and the rings are one job, apart from the state and the API (Application Programming Interface, lib.rs). Any error ends
//! the take, and with it the sweep, in the pass that finds it.
//!
//! A pass with no take, and a pass of a take that runs, allocate nothing and open no file: the block and the samples
//! that were read are kept from pass to pass (allocation_tests.rs, WardBeckSystems/WBSps.ca-Site-building-tools#64).
//! The start and the end of a take do: they open the input, make the sweep and compute the response.

use crate::response::{self, CLIPPING, CLIPS, NOT_NUMBERS, RATE};
use crate::{lock, Stage, SWEEP_FLOW};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wbs_rackio::block_loop::{self, BlockWorker};
use wbs_rackio::{pace, Reader, MAXIMUM_BLOCK, RING_SECONDS};

/// What is recorded after the sweep ends, for the room to die away, in seconds.
const TAIL_SECONDS: f64 = 2.0;
/// How long the input may take to start: the writer of a flow that nothing read sleeps, and is asked for its ring.
const INPUT_WAIT: Duration = Duration::from_secs(5);
/// How long an input that ran may give nothing before the sweep stops. Why: a resting writer writes each 80 milliseconds.
const INPUT_STALL: Duration = Duration::from_millis(500);
/// The time between two passes of a take.
const TAKE_PASS: Duration = Duration::from_millis(5);

/// The gaps that the writer of the input counted in its ring's header (a jump of its head, forward or back), or None for a
/// ring with no such header.
///
/// Why: such a gap moves the sweep under the recording, and the picture of the room would be wrong with nothing said.
fn gaps(reader: &Reader) -> Option<u32> {
    let header = match reader {
        Reader::Own(flow) => flow.header(),
        Reader::Ext(flow) => {
            let bytes = std::fs::read(flow.folder.join("ring.header")).ok()?;
            wbs_mxl::unpack_header(bytes.get(..wbs_mxl::HEADER_SIZE)?)
        }
    };
    Some(header.overrun_count.wrapping_add(header.underrun_count))
}

/// The recording of one run: the chosen flow from the moment of the start.
struct Take {
    run: u64,
    reader: Reader,
    /// where the recording reads on; None until the input is heard to run
    cursor: Option<usize>,
    /// the first head seen: the input runs when its head has moved from there
    first_head: Option<usize>,
    played: Vec<f32>,
    sent: usize,
    recorded: Vec<f32>,
    wanted: usize,
    began: Instant,
    /// the last time that the input gave samples
    heard: Instant,
    /// the gaps of the input when it was heard to run
    gaps: Option<u32>,
    /// what the last pass read from the input, kept so that a pass allocates nothing
    read: Vec<Vec<f32>>,
}

impl Take {
    fn open(run: u64, input: &str, seconds: f64, level_decibels: f64, now: Instant) -> Result<Take, String> {
        let reader = Reader::open(input).filter(|reader| reader.rate() as usize == RATE).ok_or("the input is not there, or is not at 48 kilohertz")?;
        let played = response::sweep(seconds, level_decibels);
        let wanted = played.len() + (TAIL_SECONDS * RATE as f64) as usize;
        Ok(Take { run, reader, cursor: None, first_head: None, played, sent: 0, recorded: Vec::with_capacity(wanted + MAXIMUM_BLOCK), wanted, began: now, heard: now, gaps: None, read: vec![Vec::with_capacity(MAXIMUM_BLOCK)] })
    }

    /// Adds what the input has written since the last call. An error says why the sweep must stop.
    fn record(&mut self, now: Instant) -> Result<(), String> {
        if now.duration_since(self.began).as_secs_f64() > 2.0 * self.wanted as f64 / RATE as f64 {
            return Err("the input runs too slowly".into());
        }
        let Some(cursor) = self.cursor else { return self.wait_for_input(now) };
        let length = self.reader.ring_length().max(1);
        let available = self.reader.head().map_or(0, |head| (head + length - cursor) % length);
        if available == 0 {
            return if now.duration_since(self.heard) > INPUT_STALL { Err("the input stopped: no sound comes from it".into()) } else { Ok(()) };
        }
        // a head that went back looks like almost a whole ring of new samples
        if available > (length / 2).min(RATE) {
            return Err("the input jumped, so the recording is not in one piece: measure again".into());
        }
        let count = available.min(MAXIMUM_BLOCK);
        self.reader.read_into(cursor, count, &mut self.read);
        let block = self.read.first().filter(|block| block.len() == count).ok_or("the input is gone: no sound comes from it")?;
        if block.iter().any(|sample| sample.is_nan()) {
            return Err(NOT_NUMBERS.into());
        }
        if block.iter().any(|sample| sample.abs() >= CLIPPING) {
            return Err(CLIPS.into());
        }
        self.recorded.extend_from_slice(block);
        self.cursor = Some((cursor + count) % length);
        self.heard = now;
        Ok(())
    }

    /// Starts the recording when the input's head moves. Why: a flow that nothing read may be asleep, and asking for its
    /// head wakes it. No sweep sounds before it runs.
    fn wait_for_input(&mut self, now: Instant) -> Result<(), String> {
        if let Some(head) = self.reader.head() {
            if self.first_head.is_some_and(|first| first != head) {
                (self.cursor, self.heard, self.gaps) = (Some(head), now, gaps(&self.reader));
                return Ok(());
            }
            self.first_head = Some(head);
        }
        if now.duration_since(self.began) > INPUT_WAIT { Err("the input gives no sound".into()) } else { Ok(()) }
    }

    /// Puts the next samples of the sweep in `block`, then silence. Silence also while the input is not yet heard to
    /// run.
    fn next_block(&mut self, block: &mut [f64]) {
        if self.cursor.is_none() {
            block.fill(0.0);
            return;
        }
        for (position, sample) in block.iter_mut().enumerate() {
            *sample = self.played.get(self.sent + position).map_or(0.0, |&played| f64::from(played));
        }
        self.sent += block.len();
    }

    /// Tells if the recording is whole. An error: it is not in one piece.
    fn whole(&self) -> Result<bool, String> {
        if self.recorded.len() < self.wanted {
            return Ok(false);
        }
        if gaps(&self.reader) != self.gaps {
            return Err("the input had a gap, so the recording is not in one piece: measure again".into());
        }
        Ok(true)
    }

    fn progress(&self) -> f64 {
        (self.recorded.len() as f64 / self.wanted as f64).min(1.0)
    }
}

/// The sweep's flow, its clock and the take that runs.
struct Worker {
    flow: Arc<wbs_mxl::MxlFlow>,
    last: Instant,
    /// what is left of the last pass, in samples times a thousand million
    remainder: u128,
    take: Option<Take>,
    /// the block of one pass, as the one channel of the flow; kept so that a pass allocates nothing
    block: [Vec<f64>; 1],
}

impl Worker {
    /// Makes the sweep's flow. It has no ring until something reads it.
    fn new(now: Instant) -> Worker {
        let engine = wbs_mxl::engine();
        let flow = Arc::new(wbs_mxl::MxlFlow::new(&engine.shared_memory_base_folder(), &engine.domain_id(), SWEEP_FLOW, "ROOM SWEEP", RATE as u32, 1, RATE * RING_SECONDS, 256, "rack"));
        wbs_mxl::register_flow(flow.clone());
        Worker { flow, last: now, remainder: 0, take: None, block: [Vec::with_capacity(MAXIMUM_BLOCK)] }
    }

    /// Gives the number of samples from the last pass to `now`.
    fn due(&mut self, now: Instant) -> usize {
        let scaled = now.duration_since(self.last).as_nanos() * RATE as u128 + self.remainder;
        self.last = now;
        self.remainder = scaled % 1_000_000_000;
        (scaled / 1_000_000_000) as usize
    }

    /// One pass: the sweep's flow gets its next samples (silence but in a take), and the take gets the input's. Gives the
    /// time to the next pass.
    fn pass_at(&mut self, now: Instant) -> Duration {
        let due = self.due(now);
        // before the input runs only silence goes out, and to make the sweep takes a while: no harm
        if due > MAXIMUM_BLOCK && self.take.as_ref().is_some_and(|take| take.cursor.is_some()) {
            // the sweep on the wire has a hole now
            self.stop_with("the Tap was held up, so the sweep is not in one piece: measure again".into());
        }
        self.follow_state(now);
        let frame_count = due.min(MAXIMUM_BLOCK);
        if frame_count > 0 {
            let block = &mut self.block[0];
            block.clear();
            block.resize(frame_count, 0.0);
            if let Some(take) = self.take.as_mut() {
                take.next_block(block);
            }
            wbs_mxl::write_planar(&self.flow, &self.block);
        }
        self.record(now);
        match &self.take {
            Some(_) => TAKE_PASS,
            None if self.flow.is_born() => pace::MIXER_REST,
            None => pace::REST_WAKE,
        }
    }

    /// Drops a take that was stopped, and opens the one that was started.
    fn follow_state(&mut self, now: Instant) {
        let (running, run) = {
            let state = lock();
            (state.stage == Stage::Running, state.run)
        };
        if self.take.as_ref().is_some_and(|take| !running || take.run != run) {
            self.end_take();
        }
        if running && self.take.is_none() {
            // the name of the input is copied only here, at the start of a take
            let (input, seconds, level_decibels) = {
                let state = lock();
                (state.input.clone(), state.seconds, state.level_decibels)
            };
            match Take::open(run, &input, seconds, level_decibels, now) {
                Ok(take) => {
                    // a page that closes must not put the Tap to sleep in the middle of a sweep
                    wbs_common::demand::hold("room-response", true);
                    self.take = Some(take);
                }
                Err(error) => fail(run, error),
            }
        }
    }

    /// Records the input. Ends the take when it is whole, or at the first error.
    fn record(&mut self, now: Instant) {
        let Some(take) = self.take.as_mut() else { return };
        match take.record(now).and_then(|()| take.whole()) {
            Err(error) => self.stop_with(error),
            Ok(true) => {
                if let Some(finished) = self.end_take() {
                    compute(finished);
                }
            }
            Ok(false) => {
                let mut state = lock();
                if state.run == take.run {
                    state.progress = take.progress();
                }
            }
        }
    }

    /// Ends the take with an error. Why: from the next pass on the flow is silent.
    fn stop_with(&mut self, error: String) {
        if let Some(take) = self.end_take() {
            fail(take.run, error);
        }
    }

    /// Takes the take out, and the sweep out of the flow's ring. Why: the ring holds the last ten seconds. When this thread is
    /// held up later, the head goes on with the clock over what stands there, and an old sweep would sound with no start.
    fn end_take(&mut self) -> Option<Take> {
        let take = self.take.take()?;
        self.flow.clear();
        wbs_common::demand::hold("room-response", false);
        Some(take)
    }
}

impl BlockWorker for Worker {
    /// Nothing: `pass_at` follows the state itself. Why: the whole pass has one time.
    fn rewire(&mut self) {}

    /// Does the pass of now. Gives the time to the next one.
    fn mix_block(&mut self) -> Duration {
        self.pass_at(Instant::now())
    }
}

/// Starts the worker thread. Why: the plugin's start calls it once. The loop is the shared one of wbs_rackio, at
/// ordinary priority as always (XTM.WBSps.ca#301).
pub fn start() {
    wbs_plugin::spawn_named("room-response", || {
        block_loop::run_at_ordinary_priority(|| Worker::new(Instant::now()), Some(&wbs_common::shutdown_flag()));
    });
}

fn fail(run: u64, error: String) {
    wbs_log::warn("room-response", &error);
    let mut state = lock();
    if state.run == run {
        state.stage = Stage::Failed;
        state.error = error;
    }
}

/// Works out the measurement on a thread of its own, so that the sweep flow keeps its clock.
fn compute(take: Take) {
    let run = take.run;
    {
        let mut state = lock();
        if state.run != run {
            return;
        }
        state.stage = Stage::Computing;
        state.progress = 1.0;
    }
    let (played, recorded) = (take.played, take.recorded);
    wbs_plugin::spawn_named("room-response-sum", move || match response::measure(&played, &recorded) {
        Ok(measurement) => {
            let mut state = lock();
            if state.run == run {
                state.stage = Stage::Done;
                state.measurement = Some((run, Arc::new(measurement)));
            }
        }
        Err(error) => fail(run, error),
    });
}

/// The recorded blocks of a run.
#[cfg(test)]
#[path = "recording_tests.rs"]
mod recording_tests;

/// The proof that a pass allocates nothing and opens no file.
#[cfg(test)]
#[path = "allocation_tests.rs"]
mod allocation_tests;

#[cfg(test)]
mod tests {
    use super::*;

    /// Why: in a Tap of one process for each rack, the microphone's flow is written by another process.
    #[test]
    fn the_gaps_of_a_flow_of_another_process_are_read() {
        let base = std::env::temp_dir().join(format!("wbs-room-gaps-{}", std::process::id()));
        let flow = wbs_mxl::MxlFlow::new(&base.to_string_lossy(), "domain", "microphone", "MICROPHONE", RATE as u32, 1, RATE, 256, "rack");
        flow.birth();
        let external = wbs_mxl::ExternalFlow::native("microphone", "MICROPHONE", "domain", flow.flow_folder().into()).expect("a ring");
        let reader = Reader::Ext(Box::new(wbs_mxl::HeldRing::new(external)));
        let before = gaps(&reader).expect("a header");
        flow.count_underrun();
        assert_eq!((gaps(&reader), gaps(&Reader::Own(Arc::new(flow)))), (Some(before + 1), Some(before + 1)));
        let _ = std::fs::remove_dir_all(base);
    }

    /// Why: the ring holds ten seconds, and a head that goes on over them would play an old sweep with no start.
    #[test]
    fn the_end_of_a_take_leaves_no_sweep_in_the_ring() {
        let base = std::env::temp_dir().join(format!("wbs-room-clear-{}", std::process::id()));
        let flow = Arc::new(wbs_mxl::MxlFlow::new(&base.to_string_lossy(), "domain", "sweep", "SWEEP", RATE as u32, 1, RATE, 256, "rack"));
        flow.birth();
        let loudest = |flow: &wbs_mxl::MxlFlow| flow.read_planar(0, RATE)[0].iter().fold(0.0f32, |peak, sample| peak.max(sample.abs()));
        wbs_mxl::write_planar(&flow, &[vec![0.25; 4800]]);
        assert_eq!(loudest(&flow), 0.25);
        let now = Instant::now();
        let take = Take { run: 1, reader: Reader::Own(flow.clone()), cursor: None, first_head: None, played: Vec::new(), sent: 0, recorded: Vec::new(), wanted: 1, began: now, heard: now, gaps: None, read: Vec::new() };
        let mut worker = Worker { flow: flow.clone(), last: now, remainder: 0, take: Some(take), block: [Vec::new()] };
        assert!(worker.end_take().is_some() && worker.take.is_none());
        assert_eq!(loudest(&flow), 0.0);
        let _ = std::fs::remove_dir_all(base);
    }
}
