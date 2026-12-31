// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The thread of the changeover: it probes both sources, decides, mixes and writes the output flow, and sets the
//! tallies.
//!
//! Why a separate file: engine.rs decides with no flow; this file gives it the flows. It runs whether or not a page
//! looks.

use crate::engine::{Condition, Gains, Monitor, Side, CUT_SECONDS, NO_SOURCE};
use crate::{lock, State, OUTPUT_FLOW};
use serde_json::json;
use std::sync::Arc;
use std::time::{Duration, Instant};
use wbs_mxl::{engine, MxlFlow};
use wbs_rackio::lead::Lead;
use wbs_rackio::{peaks, Reader, MAXIMUM_BLOCK, MAXIMUM_CHANNELS, RING_SECONDS};

/// The sample rate of the changeover.
const RATE: u32 = 48_000;
/// The pass of the loop while there is a source.
const TICK: Duration = Duration::from_millis(5);
/// A writer whose head stands still this long is lost (longer than the 40 millisecond chunks of a browser).
const STALL: Duration = Duration::from_millis(250);
/// The time between two tries to open a flow.
const TRY_AGAIN: Duration = Duration::from_secs(1);
/// The audio a source is read behind its head when it opens: the cushion of the source that is not the clock.
const CUSHION: usize = RATE as usize / 50;

/// One source in the worker.
struct Input {
    flow: String,
    reader: Option<Reader>,
    /// where the mix reads
    cursor: usize,
    /// where the detectors read: every sample, apart from the mix
    probe_cursor: usize,
    head: usize,
    moved: Instant,
    tried: Option<Instant>,
    monitor: Monitor,
    /// the last sample given of each channel, to ramp down when the source runs out
    tail: Vec<f64>,
}

impl Input {
    fn new(flow: &str, now: Instant) -> Input {
        Input { flow: flow.to_string(), reader: None, cursor: 0, probe_cursor: 0, head: 0, moved: now, tried: None, monitor: Monitor::default(), tail: Vec::new() }
    }

    /// Opens the flow, or opens it again when its writer made it anew.
    fn open(&mut self, now: Instant) {
        if let Some(Reader::Own(flow)) = &self.reader {
            if engine().flow(&self.flow).is_none_or(|current| !Arc::ptr_eq(&current, flow)) {
                self.reader = None;
            }
        }
        if self.reader.is_some() || self.flow.is_empty() || self.tried.is_some_and(|tried| now.duration_since(tried) < TRY_AGAIN) {
            return;
        }
        self.tried = Some(now);
        let Some(reader) = Reader::open(&self.flow).filter(|reader| reader.rate() == RATE && (1..=MAXIMUM_CHANNELS).contains(&reader.channels())) else { return };
        let (head, length) = (reader.head().unwrap_or(0), reader.ring_length().max(1));
        self.head = head;
        self.probe_cursor = head;
        self.cursor = (head + length - CUSHION.min(length)) % length;
        self.moved = now;
        self.reader = Some(reader);
    }

    /// Feeds the detectors with every sample since the last pass, or with the time passed when there is none.
    fn probe(&mut self, state_rules: &crate::engine::Rules, now: Instant, seconds: f64, peak: &mut Vec<f32>) {
        let mut fed = false;
        if let Some(reader) = &self.reader {
            if let Some(head) = reader.head() {
                let length = reader.ring_length().max(1);
                let new_frames = (head + length - self.probe_cursor) % length;
                if head != self.head {
                    self.head = head;
                    self.moved = now;
                }
                // More than half a ring behind: skip to the live edge.
                if new_frames > 0 && new_frames <= length / 2 {
                    let planar = reader.read(self.probe_cursor, new_frames);
                    self.monitor.feed(state_rules, &planar, f64::from(RATE));
                    peaks(&planar, peak);
                    fed = true;
                }
                self.probe_cursor = head;
            } else {
                self.reader = None;
            }
        }
        if !fed && (self.reader.is_none() || now.duration_since(self.moved) >= STALL) {
            peak.clear();
            self.monitor.idle(state_rules, seconds);
        }
    }

    /// The new frames that the mix can take (None: not open). A late reader skips ahead.
    fn available(&mut self) -> Option<usize> {
        let reader = self.reader.as_ref()?;
        let (head, length) = (reader.head()?, reader.ring_length().max(1));
        let mut available = (head + length - self.cursor) % length;
        if available > MAXIMUM_BLOCK {
            self.cursor = (head + length - MAXIMUM_BLOCK) % length;
            available = MAXIMUM_BLOCK;
        }
        Some(available)
    }

    /// Takes `frame_count` frames of every channel. A source that runs out goes down from its last sample in 5
    /// milliseconds, so a lost stream does not click.
    fn take(&mut self, frame_count: usize) -> Vec<Vec<f64>> {
        let count = self.available().unwrap_or(0).min(frame_count);
        let mut block: Vec<Vec<f64>> = match &self.reader {
            Some(reader) if count > 0 => {
                let planar = reader.read(self.cursor, count);
                self.cursor = (self.cursor + count) % reader.ring_length().max(1);
                planar.into_iter().map(|channel| channel.into_iter().map(f64::from).collect()).collect()
            }
            _ => vec![Vec::new(); self.tail.len()],
        };
        self.tail.resize(block.len(), 0.0);
        let ramp = (CUT_SECONDS * f64::from(RATE)) as usize;
        for (channel, tail) in block.iter_mut().zip(&mut self.tail) {
            if let Some(&last) = channel.last() {
                *tail = last;
            }
            let short = frame_count - channel.len();
            channel.extend((0..short).map(|frame| *tail * (1.0 - (frame + 1) as f64 / ramp as f64).max(0.0)));
            if short > 0 {
                *tail *= (1.0 - short as f64 / ramp as f64).max(0.0);
            }
        }
        block
    }
}

/// The worker between two passes.
pub struct Worker {
    inputs: [Input; 2],
    revision: u64,
    lead: Lead,
    gains: Gains,
    output: Option<Arc<MxlFlow>>,
    last: Instant,
}

impl Worker {
    pub fn new(now: Instant) -> Worker {
        Worker { inputs: [Input::new("", now), Input::new("", now)], revision: u64::MAX, lead: Lead::new(RATE, now), gains: Gains::new(lock().selector.active), output: None, last: now }
    }

    /// Makes (again) the output flow when the width of the sources changed.
    fn ensure_output(&mut self, width: usize) {
        if self.output.as_ref().is_some_and(|flow| flow.channel_count == width) {
            return;
        }
        if let Some(flow) = self.output.take() {
            wbs_mxl::unregister_flow(&flow.flow_id);
            flow.close();
        }
        let mxl_engine = engine();
        let flow = Arc::new(MxlFlow::new(&mxl_engine.shared_memory_base_folder(), &mxl_engine.domain_id(), OUTPUT_FLOW, "CHANGEOVER", RATE, width, RATE as usize * RING_SECONDS, 256, "rack"));
        wbs_mxl::register_flow(flow.clone());
        wbs_log::information("changeover", &format!("writing {OUTPUT_FLOW} ({width} channels)"));
        self.output = Some(flow);
    }

    /// One pass at `now`: probe, decide, mix, write. Gives false when no source is picked (nothing to do).
    pub fn pass(&mut self, now: Instant) -> bool {
        let seconds = now.duration_since(self.last).as_secs_f64();
        self.last = now;
        let (configuration, revision) = {
            let state = lock();
            (state.configuration.clone(), state.revision)
        };
        if revision != self.revision {
            self.revision = revision;
            for (input, flows) in self.inputs.iter_mut().zip(&configuration.sources) {
                if input.flow != flows.audio {
                    *input = Input::new(&flows.audio, now);
                    self.lead.reset(now);
                }
            }
        }
        if self.inputs.iter().all(|input| input.flow.is_empty()) && self.output.is_none() {
            return false;
        }
        let mut peak: [Vec<f32>; 2] = Default::default();
        for (input, peak) in self.inputs.iter_mut().zip(&mut peak) {
            input.open(now);
            input.probe(&configuration.rules, now, seconds, peak);
        }
        let side = {
            let mut guard = lock();
            let state = &mut *guard;
            let mut severity = [0; 2];
            for (index, (input, seen)) in self.inputs.iter().zip(&mut state.seen).enumerate() {
                seen.faults = input.monitor.faults(&configuration.rules);
                for (fault, picture) in seen.faults.iter_mut().zip(state.pictures[index].faults) {
                    *fault |= picture;
                }
                seen.severity = if input.flow.is_empty() { NO_SOURCE } else { configuration.rules.severity(&seen.faults) };
                if input.flow.is_empty() {
                    seen.faults = Default::default();
                }
                seen.label = input.reader.as_ref().map(Reader::label).unwrap_or_default();
                seen.channels = input.reader.as_ref().map_or(0, Reader::channels);
                seen.peak = std::mem::take(&mut peak[index]);
                severity[index] = seen.severity;
            }
            // PRIMARY with no flow: there is nothing to protect yet.
            let taken = if self.inputs[0].flow.is_empty() { None } else { state.selector.step(severity, seconds, configuration.return_mode, configuration.return_hold_seconds) };
            if let Some(side) = taken {
                state.take_serial += 1;
                wbs_log::log(wbs_log::Level::Warn, "changeover", &format!("automatic take of {} (severity PRIMARY {}, SECONDARY {})", side.word(), severity[0], severity[1]));
                crate::save(state);
            }
            state.error = Side::BOTH
                .into_iter()
                .zip(&self.inputs)
                .filter(|(_, input)| !input.flow.is_empty() && input.reader.is_none())
                .map(|(side, input)| format!("{}: {} not open (48 kHz audio only)", side.word().to_uppercase(), input.flow))
                .collect::<Vec<_>>()
                .join("; ");
            publish(state);
            state.selector.active
        };
        self.write(side, &configuration, now);
        true
    }

    fn write(&mut self, side: Side, configuration: &crate::Configuration, now: Instant) {
        // The width is PRIMARY's, else SECONDARY's; a lost source keeps the width the output has.
        let width = self.inputs.iter().find_map(|input| input.reader.as_ref().map(Reader::channels)).or_else(|| self.output.as_ref().map(|flow| flow.channel_count)).unwrap_or(2);
        self.ensure_output(width);
        let available: Vec<Option<usize>> = self.inputs.iter_mut().map(Input::available).collect();
        let was = self.lead.at();
        let frame_count = self.lead.frames(&available, MAXIMUM_BLOCK, now);
        if let Some(clock) = self.lead.at().filter(|_| self.lead.at() != was) {
            // What waited in the new clock input is not time of the output.
            let input = &mut self.inputs[clock];
            if let (Some(available), Some(reader)) = (input.available(), &input.reader) {
                input.cursor = (input.cursor + available.saturating_sub(frame_count)) % reader.ring_length().max(1);
            }
        }
        if frame_count == 0 {
            return;
        }
        let blocks = [self.inputs[0].take(frame_count), self.inputs[1].take(frame_count)];
        let seconds = if configuration.transition == crate::engine::Transition::Cut { CUT_SECONDS } else { configuration.transition_seconds };
        let mixed = self.gains.mix(&blocks, width, frame_count, side, configuration.transition, (seconds * f64::from(RATE)) as f32);
        if let Some(flow) = &self.output {
            wbs_mxl::write_planar(flow, &mixed);
        }
    }
}

/// The tallies of the state: (path under `changeover/`, what the label says, value).
pub(crate) fn tally_values(state: &State) -> Vec<(String, String, bool)> {
    let secondary = state.selector.active == Side::Secondary;
    let in_use = !state.configuration.sources[0].audio.is_empty();
    let faulty = state.seen.iter().zip(&state.configuration.sources).any(|(seen, flows)| !flows.audio.is_empty() && seen.severity > 0);
    let mut values = vec![
        ("primary".to_string(), "PRIMARY ON AIR".to_string(), in_use && !secondary),
        ("secondary".to_string(), "SECONDARY ON AIR".to_string(), secondary),
        ("automatic".to_string(), "AUTOMATIC".to_string(), state.selector.automatic),
        ("return_ready".to_string(), "PRIMARY READY".to_string(), state.selector.return_ready),
        ("alarm".to_string(), "ALARM".to_string(), in_use && (secondary || faulty || !state.follow_error.is_empty())),
    ];
    for side in Side::BOTH {
        for condition in Condition::ALL {
            let word = format!("{}/{}", side.word(), condition.word());
            let label = format!("{} {}", side.word(), condition.word()).to_uppercase().replace('_', " ");
            values.push((word, label, state.seen[side as usize].faults[condition as usize]));
        }
    }
    values
}

/// Sets the tallies (the store keeps a value that did not change). Why: every state is an IS-07 tally.
pub(crate) fn publish(state: &State) {
    for (path, what, on) in tally_values(state) {
        wbs_tally::set(&format!("changeover/{path}"), &format!("M445 · {what}"), "CHANGEOVER", json!(on), "changeover");
    }
}

/// Runs the changeover for ever. Why: an automatic changeover runs whether or not somebody looks.
fn run() {
    let mut worker = Worker::new(Instant::now());
    while !wbs_common::is_shutting_down() {
        let busy = worker.pass(Instant::now());
        std::thread::sleep(if busy { TICK } else { Duration::from_millis(100) });
    }
}

/// Starts the worker thread. Why: the plugin's start calls it once.
pub fn start() {
    wbs_plugin::spawn_named("changeover", run);
}
