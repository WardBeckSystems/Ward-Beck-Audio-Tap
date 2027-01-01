// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The audio thread of the changeover: it probes both sources, decides, mixes and writes the output flow.
//!
//! Why a separate file: engine.rs decides with no flow; this file gives it the flows. It runs whether or not a page
//! looks.
//!
//! The opener thread (wbs_rackio opener.rs) opens the sources, and does all that needs a file or a list (clerk.rs), so that
//! a pass opens no file and allocates nothing (WardBeckSystems/WBSps.ca-Site-building-tools#64; allocation_tests.rs is the
//! proof).

use crate::clerk::{output, ChangeoverClerk};
use crate::groups::{faults_of_source, GroupMonitors, Spans};
use crate::engine::{Gains, Monitor, ReturnMode, Rules, Side, Transition, CONDITIONS, CUT_SECONDS, NO_SOURCE};
use crate::{lock, AutomaticTake, Configuration, State};
use std::time::{Duration, Instant};
use wbs_rackio::block_loop::{self, BlockWorker};
use wbs_rackio::lead::Lead;
use wbs_rackio::opener::Opener;
use wbs_rackio::{peaks, Buffers, HeldReader, MAXIMUM_BLOCK, MAXIMUM_CHANNELS};

/// The sample rate of the changeover.
pub(crate) const RATE: u32 = 48_000;
/// The pass of the loop while there is a source.
const TICK: Duration = Duration::from_millis(5);
/// The pass of the loop while no source is picked.
const IDLE: Duration = Duration::from_millis(100);
/// A writer whose head stands still this long is lost (longer than the 40 millisecond chunks of a browser).
const STALL: Duration = Duration::from_millis(250);
/// The audio a source is read behind its head when it opens: the cushion of the source that is not the clock.
const CUSHION: usize = RATE as usize / 50;

/// What a pass takes of the settings: no text, so the copy allocates nothing.
struct Settings {
    rules: Rules,
    return_mode: ReturnMode,
    return_hold_seconds: f64,
    transition: Transition,
    transition_seconds: f64,
    /// the groups of the map (groups.rs)
    spans: Spans,
}

impl Settings {
    fn of(configuration: &Configuration) -> Settings {
        let Configuration { return_mode, return_hold_seconds, transition, transition_seconds, .. } = *configuration;
        Settings { rules: configuration.rules.clone(), return_mode, return_hold_seconds, transition, transition_seconds, spans: Spans::of(configuration.groups.as_ref()) }
    }
}

/// One source in the worker.
struct Input {
    /// a flow is picked
    is_picked: bool,
    reader: Option<HeldReader>,
    /// where the detectors read: every sample, apart from the mix
    probe_cursor: usize,
    head: usize,
    moved: Instant,
    monitor: Monitor,
    /// the detectors of each group of the map
    groups: GroupMonitors,
    /// what the detectors read
    probed: Vec<Vec<f32>>,
    /// the peak of each channel in this pass
    peak: Vec<f32>,
    /// the frames for the mix
    block: Buffers<f64>,
    /// the last sample given of each channel, to ramp down when the source runs out
    tail: Vec<f64>,
}

impl Input {
    fn new(now: Instant) -> Input {
        Input {
            is_picked: false,
            reader: None,
            probe_cursor: 0,
            head: 0,
            moved: now,
            monitor: Monitor::default(),
            groups: GroupMonitors::default(),
            probed: (0..MAXIMUM_CHANNELS).map(|_| Vec::with_capacity(MAXIMUM_BLOCK)).collect(),
            peak: Vec::with_capacity(MAXIMUM_CHANNELS),
            block: Buffers::new(MAXIMUM_CHANNELS),
            tail: Vec::with_capacity(MAXIMUM_CHANNELS),
        }
    }

    /// Starts again for another flow. The detectors start as new.
    fn pick(&mut self, is_picked: bool, now: Instant) {
        (self.is_picked, self.moved, self.monitor) = (is_picked, now, Monitor::default());
        self.groups = GroupMonitors::default();
        self.tail.clear();
    }

    /// Takes the reader that was opened: the mix reads a cushion behind its head, the detectors from it.
    fn take_reader(&mut self, mut reader: HeldReader, now: Instant) -> Option<HeldReader> {
        reader.keep(CUSHION);
        self.head = reader.head().unwrap_or(0);
        (self.probe_cursor, self.moved) = (self.head, now);
        self.reader.replace(reader)
    }

    /// Feeds the detectors with every sample since the last pass, or with the time passed when there is none.
    /// A source that `is_waiting` is about to come: that is no lost stream.
    fn probe(&mut self, settings: &Settings, now: Instant, seconds: f64, is_waiting: bool) {
        let rules = &settings.rules;
        self.peak.clear();
        let was_fed = self.probe_new_frames(settings, now);
        if !was_fed && !is_waiting && (self.reader.is_none() || now.duration_since(self.moved) >= STALL) {
            self.monitor.idle(rules, seconds);
            self.groups.idle(&settings.spans, rules, seconds);
        }
    }

    /// Feeds the detectors with the new frames. Gives false when there are none.
    fn probe_new_frames(&mut self, settings: &Settings, now: Instant) -> bool {
        let rules = &settings.rules;
        let Some(open) = &self.reader else { return false };
        let Some(head) = open.head() else { return false };
        let (reader, length) = (open.reader(), open.reader().ring_length().max(1));
        let new_frames = (head + length - self.probe_cursor) % length;
        if head != self.head {
            (self.head, self.moved) = (head, now);
        }
        // More than half a ring behind: skip to the live edge.
        let mut left = if new_frames <= length / 2 { new_frames } else { 0 };
        self.probe_cursor = (head + length - left) % length;
        let was_fed = left > 0;
        while left > 0 {
            let frame_count = left.min(MAXIMUM_BLOCK);
            // `facts_only`: the opener thread sets the reader mark, which opens a file.
            wbs_mxl::facts_only(|| reader.read_into(self.probe_cursor, frame_count, &mut self.probed));
            let planar = &self.probed[..reader.channels()];
            self.monitor.feed(rules, planar, f64::from(RATE));
            self.groups.feed(&settings.spans, rules, planar, f64::from(RATE));
            peaks(planar, &mut self.peak);
            self.probe_cursor = (self.probe_cursor + frame_count) % length;
            left -= frame_count;
        }
        was_fed
    }

    /// The channels of the open flow (None: not open).
    fn channels(&self) -> Option<usize> {
        self.reader.as_ref().map(|open| open.reader().channels())
    }

    /// The new frames that the mix can take (None: not open). A late reader skips ahead.
    fn available(&mut self) -> Option<usize> {
        self.reader.as_mut().and_then(HeldReader::available)
    }

    /// Takes `frame_count` frames of every channel into the block. A source that runs out goes down from its last sample
    /// in 5 milliseconds, so a lost stream does not click.
    fn take(&mut self, frame_count: usize) {
        let count = self.available().unwrap_or(0).min(frame_count);
        match &mut self.reader {
            Some(open) if count > 0 => {
                let planar = open.read(count, count);
                self.tail.resize(planar.len(), 0.0);
                for (channel, samples) in self.block.silent(planar.len(), frame_count).iter_mut().zip(planar) {
                    channel.iter_mut().zip(samples).for_each(|(sample, read)| *sample = f64::from(*read));
                }
            }
            _ => _ = self.block.silent(self.tail.len(), frame_count),
        }
        let ramp = (CUT_SECONDS * f64::from(RATE)) as usize;
        for (channel, tail) in self.block.first_mutable(self.tail.len()).iter_mut().zip(&mut self.tail) {
            if count > 0 {
                *tail = channel[count - 1];
            }
            for (frame, sample) in channel[count..].iter_mut().enumerate() {
                *sample = *tail * (1.0 - (frame + 1) as f64 / ramp as f64).max(0.0);
            }
            if frame_count > count {
                *tail *= (1.0 - (frame_count - count) as f64 / ramp as f64).max(0.0);
            }
        }
    }

    /// The block of the last `take`.
    fn block(&self) -> &[Vec<f64>] {
        self.block.first(self.tail.len())
    }
}

/// What the tallies show that this thread changes. Why: the clerk sets the tallies only when it is another one.
#[derive(Clone, Copy, PartialEq)]
struct Shown {
    faults: [[bool; CONDITIONS]; 2],
    severity: [u8; 2],
    active: Side,
    return_ready: bool,
}

/// The worker between two passes.
pub struct Worker {
    inputs: [Input; 2],
    /// The thread that opens and closes the sources, and does the work of the clerk.
    opener: Opener,
    revision: u64,
    lead: Lead,
    gains: Gains,
    mixed: Buffers<f64>,
    shown: Option<Shown>,
    /// the width that the clerk was asked for
    wanted_width: usize,
    /// the groups of the last pass: another map starts the detectors of the groups as new
    spans: Spans,
    last: Instant,
}

impl Worker {
    /// Makes a worker with no opener thread. Why: a test does its looks itself ([`Worker::look`]).
    pub fn new(now: Instant) -> Worker {
        Worker::with(Opener::new(2), now)
    }

    fn with(opener: Opener, now: Instant) -> Worker {
        let mut state = lock();
        for seen in &mut state.seen {
            // Room for the widest flow, so that the audio thread never makes the list longer.
            seen.peak.reserve(MAXIMUM_CHANNELS.saturating_sub(seen.peak.len()));
        }
        state.wanted_width = 0;
        Worker {
            inputs: [Input::new(now), Input::new(now)],
            opener,
            revision: u64::MAX,
            lead: Lead::new(RATE, now),
            gains: Gains::new(state.selector.active),
            mixed: Buffers::new(MAXIMUM_CHANNELS),
            shown: None,
            wanted_width: 0,
            spans: Spans::default(),
            last: now,
        }
    }

    /// Does one look of the opener thread. Why: the tests have no such thread, so that each run is the same.
    pub fn look(&self, now: Instant) {
        self.opener.desk().look(now, &mut ChangeoverClerk);
    }

    /// One pass at `now`: probe, decide, mix, write. Gives false when no source is picked (nothing to do).
    pub fn pass_at(&mut self, now: Instant) -> bool {
        let seconds = now.duration_since(self.last).as_secs_f64();
        self.last = now;
        let settings = self.take_settings(now);
        if settings.spans != self.spans {
            self.spans = settings.spans;
            self.inputs.iter_mut().for_each(|input| input.groups = GroupMonitors::default());
        }
        self.take_readers(now);
        if self.inputs.iter().all(|input| !input.is_picked) && output().is_none() {
            return false;
        }
        for (place, input) in self.inputs.iter_mut().enumerate() {
            input.probe(&settings, now, seconds, self.opener.is_waiting(place, now));
        }
        let side = self.decide(&settings, seconds, now);
        self.write(side, &settings, now);
        true
    }

    /// Copies the settings, and wants the flows that the operator picked since the last pass.
    fn take_settings(&mut self, now: Instant) -> Settings {
        let mut guard = lock();
        let state = &mut *guard;
        if state.revision != self.revision {
            self.revision = state.revision;
            for (place, input) in self.inputs.iter_mut().enumerate() {
                let flow = &state.configuration.sources[place].audio;
                if self.opener.source(place) != flow {
                    if let Some(reader) = input.reader.take() {
                        self.opener.give_back(reader);
                    }
                    self.opener.want(place, flow, now);
                    input.pick(!flow.is_empty(), now);
                    (state.seen[place].is_open, state.seen[place].is_missing) = (false, false);
                    self.lead.reset(now);
                }
            }
        }
        Settings::of(&state.configuration)
    }

    /// Gives a reader back whose writer made its flow anew, and takes those that were opened.
    fn take_readers(&mut self, now: Instant) {
        let Worker { inputs, opener, .. } = self;
        for (place, input) in inputs.iter_mut().enumerate() {
            if let Some(gone) = input.reader.take_if(|open| open.is_let_go()) {
                opener.again(place, gone, now);
            }
        }
        opener.meet(|place, reader| inputs[place].take_reader(reader, now));
    }

    /// Judges both sources and takes the better one when the rules say so. Gives the source on air.
    fn decide(&mut self, settings: &Settings, seconds: f64, now: Instant) -> Side {
        let mut guard = lock();
        let state = &mut *guard;
        let severity: [u8; 2] = std::array::from_fn(|place| judge(&self.inputs[place], place, state, settings));
        // PRIMARY with no flow: there is nothing to protect yet.
        let taken = if self.inputs[0].is_picked { state.selector.step(severity, seconds, settings.return_mode, settings.return_hold_seconds) } else { None };
        if let Some(side) = taken {
            state.take_serial += 1;
            state.automatic_take = Some(AutomaticTake { side, severity });
        }
        let shown = Shown { faults: std::array::from_fn(|place| state.seen[place].faults), severity, active: state.selector.active, return_ready: state.selector.return_ready };
        if taken.is_some() || self.shown != Some(shown) {
            self.shown = Some(shown);
            self.opener.ask();
        }
        if let Some(width) = self.width(now).filter(|width| *width != self.wanted_width) {
            (self.wanted_width, state.wanted_width) = (width, width);
            self.opener.ask();
        }
        state.selector.active
    }

    /// The width that the output needs: PRIMARY's, else SECONDARY's. None: keep the width that the output has, because no
    /// source is open, or because the first one is about to come.
    fn width(&self, now: Instant) -> Option<usize> {
        for (place, input) in self.inputs.iter().enumerate() {
            if input.reader.is_some() || self.opener.is_waiting(place, now) {
                return input.channels();
            }
        }
        None
    }

    /// Mixes the frames that are due and writes them, in the width that the output has now.
    fn write(&mut self, side: Side, settings: &Settings, now: Instant) {
        let Some(width) = output().as_ref().map(|flow| flow.channel_count) else {
            self.lead.reset(now); // the time of the output starts with its flow
            return;
        };
        let opener = &self.opener;
        let mut places = self.inputs.iter_mut().enumerate();
        let available: [Option<usize>; 2] = std::array::from_fn(|_| {
            // A source that is about to come is one with no frames yet, so the clock stays the clock.
            places.next().and_then(|(place, input)| input.available().or(opener.is_waiting(place, now).then_some(0)))
        });
        let was = self.lead.at();
        let frame_count = self.lead.frames(&available, MAXIMUM_BLOCK, now);
        if let Some(clock) = self.lead.at().filter(|_| self.lead.at() != was) {
            // What waited in the new clock input is not time of the output.
            if let Some(reader) = self.inputs[clock].reader.as_mut().filter(|_| available[clock] > Some(frame_count)) {
                reader.keep(frame_count);
            }
        }
        if frame_count == 0 {
            return;
        }
        self.inputs.iter_mut().for_each(|input| input.take(frame_count));
        let seconds = if settings.transition == Transition::Cut { CUT_SECONDS } else { settings.transition_seconds };
        let mixed = self.mixed.silent(width, frame_count);
        self.gains.mix([self.inputs[0].block(), self.inputs[1].block()], mixed, side, settings.transition, (seconds * f64::from(RATE)) as f32);
        if let Some(flow) = output().as_ref().filter(|flow| flow.channel_count == width) {
            wbs_mxl::write_planar(flow, mixed);
        }
    }
}

/// Puts what the probes say of one source into the state. Gives its severity.
fn judge(input: &Input, place: usize, state: &mut State, settings: &Settings) -> u8 {
    let rules = &settings.rules;
    let seen = &mut state.seen[place];
    seen.faults = Default::default();
    seen.groups = Default::default();
    seen.severity = NO_SOURCE;
    if input.is_picked {
        seen.groups = input.groups.faults_of_each(&settings.spans, rules);
        // With a map the groups of the main programme decide; with none the flow is judged as one.
        seen.faults = faults_of_source(&settings.spans, &seen.groups).unwrap_or_else(|| input.monitor.faults(rules));
        for (fault, picture) in seen.faults.iter_mut().zip(state.pictures[place].faults) {
            *fault |= picture;
        }
        seen.severity = rules.severity(&seen.faults);
    }
    seen.is_open = input.reader.is_some();
    seen.channels = input.channels().unwrap_or(0);
    seen.peak.clear();
    seen.peak.extend_from_slice(&input.peak);
    seen.severity
}

impl BlockWorker for Worker {
    /// Nothing: `pass_at` follows the settings itself. Why: the whole pass has one time.
    fn rewire(&mut self) {}

    /// Does the pass of now. Gives the time to wait before the next one: longer while no source is picked.
    fn mix_block(&mut self) -> Duration {
        if self.pass_at(Instant::now()) { TICK } else { IDLE }
    }
}

/// Runs the changeover until the Tap stops. Why: an automatic changeover runs whether or not somebody looks. The loop is
/// the shared one of wbs_rackio, at ordinary priority as always.
fn run() {
    let make = || Worker::with(Opener::start("changeover-open", 2, ChangeoverClerk), Instant::now());
    block_loop::run_at_ordinary_priority(make, Some(&wbs_common::shutdown_flag()));
}

/// Starts the worker thread. Why: the plugin's start calls it once.
pub fn start() {
    wbs_plugin::spawn_named("changeover", run);
}

/// The recorded blocks of a run.
#[cfg(test)]
#[path = "recording_tests.rs"]
mod recording_tests;

/// The proof that a warm pass allocates nothing and opens no file, and what comes later.
#[cfg(test)]
#[path = "allocation_tests.rs"]
mod allocation_tests;
