// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The audio thread: for each line with an account it writes the receive flow (the caller through the caller chain)
//! and reads the send sources (the mix-minus through the echo canceller and the limiter).
//!
//! Why a separate file: the flows keep the 48 kilohertz clock of this computer; the call keeps the 20 millisecond
//! clock of its packets (calls.rs). Two queues a line join them.

use crate::audio::{send_mix, Down, Keypad, Queue, Up, CALL_RATE, FLOW_RATE};
use crate::{lock, Call, State, LINES};
use serde_json::json;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use wbs_mxl::{engine, MxlFlow};
use wbs_rackio::block_loop::{self, BlockWorker};
use wbs_rackio::{Reader, MAXIMUM_BLOCK, MAXIMUM_CHANNELS, RING_SECONDS};

/// The pass of the loop while a line has an account.
const TICK: Duration = Duration::from_millis(5);
/// The pass of the loop while no line has an account.
const IDLE: Duration = Duration::from_millis(100);
/// The audio a send source is read behind its head.
const BEHIND: usize = FLOW_RATE / 50;
/// How often the signal paths of the send sources are read again.
const PATHS_EVERY: Duration = Duration::from_secs(1);

/// The queues between the flow clock and the packet clock of one line, at the call rate.
pub struct Queues {
    pub call_rate: usize,
    pub from_caller: Queue,
    pub to_caller: Queue,
    pub keypad: Keypad,
}

impl Queues {
    fn new(call_rate: usize) -> Queues {
        // 40 milliseconds of cushion, 120 at the most
        let queue = || Queue::new(call_rate / 25, call_rate * 12 / 100);
        Queues { call_rate, from_caller: queue(), to_caller: queue(), keypad: Keypad::default() }
    }

    /// Takes the rate of a new call. Keys that wait stay.
    pub fn set_rate(&mut self, call_rate: usize) {
        if call_rate != self.call_rate {
            let mut keypad = std::mem::take(&mut self.keypad);
            keypad.restart();
            *self = Queues { keypad, ..Queues::new(call_rate) };
        }
    }

    pub fn clear(&mut self) {
        self.from_caller.clear();
        self.to_caller.clear();
        self.keypad.clear();
    }
}

/// The queues of line `index`.
pub fn queues(index: usize) -> MutexGuard<'static, Queues> {
    static QUEUES: OnceLock<Vec<Mutex<Queues>>> = OnceLock::new();
    QUEUES.get_or_init(|| (0..LINES).map(|_| Mutex::new(Queues::new(CALL_RATE))).collect())[index].lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The id of the receive flow of line `index`.
pub fn receive_flow(index: usize) -> String {
    format!("wbs-telephone-{}", index + 1)
}

/// One send source as the worker reads it.
struct Source {
    id: String,
    reader: Option<Reader>,
    cursor: usize,
    tried: Option<Instant>,
    /// it carries this line's own caller: left out (mix-minus)
    left_out: bool,
    /// why it is refused ("": it is not)
    problem: String,
}

/// Gives why a send source of `channel_count` channels is refused ("": it is not). Why: the audio thread reads every channel
/// of it, and a flow of another program can have 1024.
fn refusal(id: &str, channel_count: usize) -> String {
    if (1..=MAXIMUM_CHANNELS).contains(&channel_count) { String::new() } else { format!("{id}: {channel_count} channels (1 … {MAXIMUM_CHANNELS})") }
}

impl Source {
    fn read(&mut self, frame_count: usize, now: Instant) -> Vec<Vec<f32>> {
        if self.reader.is_none() && self.tried.is_none_or(|tried| now.duration_since(tried) >= Duration::from_secs(1)) {
            self.tried = Some(now);
            let opened = Reader::open(&self.id);
            self.problem = opened.as_ref().map(|reader| refusal(&self.id, reader.channels())).unwrap_or_default();
            self.reader = opened.filter(|reader| reader.rate() as usize == FLOW_RATE && self.problem.is_empty());
            if let Some(reader) = &self.reader {
                let length = reader.ring_length().max(1);
                self.cursor = (reader.head().unwrap_or(0) + length - BEHIND.min(length)) % length;
            }
        }
        let Some(reader) = &self.reader else { return Vec::new() };
        let (Some(head), length) = (reader.head(), reader.ring_length().max(1)) else {
            self.reader = None;
            return Vec::new();
        };
        let mut available = (head + length - self.cursor) % length;
        // too far behind (or a writer that started again): back to just behind the live edge
        if available > FLOW_RATE / 5 {
            self.cursor = (head + length - BEHIND) % length;
            available = BEHIND;
        }
        let count = available.min(frame_count);
        let channels = reader.read(self.cursor, count);
        self.cursor = (self.cursor + count) % length;
        channels
    }
}

/// One line in the worker.
struct Strip {
    output: Option<Arc<MxlFlow>>,
    sources: Vec<Source>,
    /// the call rate that `up` and `down` are made for
    call_rate: usize,
    up: Up,
    down: Down,
    /// call samples taken from the queue and not yet written, at the flow rate
    ready: Vec<f32>,
    paths_read: Option<Instant>,
}

impl Strip {
    fn new() -> Strip {
        Strip { output: None, sources: Vec::new(), call_rate: CALL_RATE, up: Up::new(CALL_RATE), down: Down::new(CALL_RATE), ready: Vec::new(), paths_read: None }
    }

    /// Makes the resamplers anew when the rate of the call differs from theirs.
    fn set_rate(&mut self, call_rate: usize) {
        if self.call_rate != call_rate {
            (self.call_rate, self.up, self.down) = (call_rate, Up::new(call_rate), Down::new(call_rate));
            self.ready.clear();
        }
    }
}

/// The worker between two passes.
pub struct Worker {
    strips: Vec<Strip>,
    last: Instant,
    /// time not yet turned into whole samples, in nanoseconds times the flow rate
    remainder: u128,
}

impl Worker {
    pub fn new(now: Instant) -> Worker {
        Worker { strips: (0..LINES).map(|_| Strip::new()).collect(), last: now, remainder: 0 }
    }

    /// One pass at `now`. Gives false when no line has an account (nothing to do).
    pub fn pass_at(&mut self, now: Instant) -> bool {
        let scaled = now.duration_since(self.last).as_nanos() * FLOW_RATE as u128 + self.remainder;
        self.last = now;
        self.remainder = scaled % 1_000_000_000;
        // after a stall, time that is gone is not made up
        let frame_count = ((scaled / 1_000_000_000) as usize).min(MAXIMUM_BLOCK);
        let mut busy = false;
        for index in 0..LINES {
            busy |= self.line(index, frame_count, now);
        }
        busy
    }

    fn line(&mut self, index: usize, frame_count: usize, now: Instant) -> bool {
        let (configured, wanted, connected, on_air, held) = {
            let state = lock();
            let line = &state.lines[index];
            (!line.settings.exchange.is_empty(), line.settings.send.clone(), line.call == Call::Connected, line.on_air, line.held)
        };
        let strip = &mut self.strips[index];
        if !configured {
            if let Some(flow) = strip.output.take() {
                wbs_mxl::unregister_flow(&flow.flow_id);
                flow.close();
            }
            return false;
        }
        if strip.output.is_none() {
            let mxl_engine = engine();
            let label = format!("TELEPHONE LINE {}", index + 1);
            let flow = Arc::new(MxlFlow::new(&mxl_engine.shared_memory_base_folder(), &mxl_engine.domain_id(), &receive_flow(index), &label, FLOW_RATE as u32, 1, FLOW_RATE * RING_SECONDS, 256, "rack"));
            wbs_mxl::register_flow(flow.clone());
            strip.output = Some(flow);
        }
        // Mix-minus: a source is checked before it is ever heard, and again each second (a route may change).
        let changed = strip.sources.iter().map(|source| &source.id).ne(wanted.iter());
        if changed || strip.paths_read.is_none_or(|read| now.duration_since(read) >= PATHS_EVERY) {
            if changed {
                strip.sources = wanted.iter().map(|id| Source { id: id.clone(), reader: None, cursor: 0, tried: None, left_out: true, problem: String::new() }).collect();
            }
            let own = receive_flow(index);
            for source in &mut strip.sources {
                source.left_out = crate::carries(&source.id, &own, &wbs_plugin::path::upstream);
            }
            strip.paths_read = Some(now);
            let mut state = lock();
            state.lines[index].left_out = strip.sources.iter().filter(|source| source.left_out).map(|source| source.id.clone()).collect();
            state.lines[index].send_problems = strip.sources.iter().filter(|source| !source.problem.is_empty()).map(|source| source.problem.clone()).collect();
            publish(&state);
        }
        if frame_count == 0 {
            return true;
        }

        // the caller: queue → 48 kilohertz → caller chain → the receive flow
        let call_rate = queues(index).call_rate;
        strip.set_rate(call_rate);
        while strip.ready.len() < frame_count {
            // 10 milliseconds at a time
            let mut call = vec![0.0; call_rate / 100];
            queues(index).from_caller.pop(&mut call);
            strip.up.push(&call, &mut strip.ready);
        }
        let mut caller: Vec<f32> = strip.ready.drain(..frame_count).collect();
        lock().chains.process(&crate::caller_slot(index), FLOW_RATE as u32, &mut [&mut caller]);
        let heard = connected && !held;
        let on_the_flow: Vec<f64> = caller.iter().map(|&sample| if heard && on_air { f64::from(sample) } else { 0.0 }).collect();
        let caller_peak = caller.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs()));

        // the send: the sources without the caller → echo canceller (keyed by the caller) and limiter → the queue
        let read: Vec<(bool, Vec<Vec<f32>>)> = strip.sources.iter_mut().map(|source| (source.left_out, source.read(frame_count, now))).collect();
        let mut send = send_mix(read.iter().map(|(left_out, channels)| (*left_out, channels.as_slice())), frame_count);
        {
            let mut state = lock();
            if let Some(chain) = state.chains.chains.get_mut(&crate::send_slot(index)) {
                for insert in chain.iter_mut().filter(|insert| insert.on) {
                    insert.dsp.process_keyed(FLOW_RATE as u32, &mut [&mut send], &[&caller]);
                }
            }
            let line = &mut state.lines[index];
            line.caller_peak = line.caller_peak.max(if heard { caller_peak } else { 0.0 });
            line.send_peak = line.send_peak.max(if heard { send.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs())) } else { 0.0 });
        }
        let mut call = Vec::new();
        strip.down.push(&send, &mut call);
        if heard {
            queues(index).to_caller.push(call);
        }
        if let Some(flow) = &strip.output {
            wbs_mxl::write_planar(flow, &[on_the_flow]);
        }
        true
    }
}

/// The tallies of the state: (path under `telephone/`, what the label says, value).
pub(crate) fn tally_values(state: &State) -> Vec<(String, String, bool)> {
    let mut values = Vec::new();
    for (index, line) in state.lines.iter().enumerate() {
        let number = index + 1;
        for (word, label, on) in [
            ("registered", "REGISTERED", line.registration == crate::Registration::Registered),
            ("ringing", "RINGING", line.call == Call::Ringing),
            ("connected", "CONNECTED", line.call == Call::Connected),
            ("on_air", "ON AIR", line.call == Call::Connected && line.on_air && !line.held),
            ("held", "HELD", line.held),
            ("waiting", "A CALLER WAITS", !line.waiting.is_empty()),
            ("left_out", "A SEND SOURCE CARRIES THE CALLER", !line.left_out.is_empty()),
        ] {
            values.push((format!("{number}/{word}"), format!("LINE {number} {label}"), on));
        }
    }
    values
}

/// Sets the tallies (the store keeps a value that did not change). Why: every state is an IS-07 tally.
pub(crate) fn publish(state: &State) {
    for (path, what, on) in tally_values(state) {
        wbs_tally::set(&format!("telephone/{path}"), &format!("M447 · {what}"), "TELEPHONE", json!(on), "telephone");
    }
}

impl BlockWorker for Worker {
    /// Nothing: `pass_at` follows the settings itself. Why: the whole pass has one time.
    fn rewire(&mut self) {}

    /// Does the pass of now. Gives the time to wait before the next one: longer while no line has an account.
    fn mix_block(&mut self) -> Duration {
        if self.pass_at(Instant::now()) { TICK } else { IDLE }
    }
}

/// Runs the audio until the Tap stops, on the shared loop of wbs_rackio, at ordinary priority as always
/// (XTM.WBSps.ca#301).
fn run() {
    block_loop::run_at_ordinary_priority(|| Worker::new(Instant::now()), Some(&wbs_common::shutdown_flag()));
}

/// Starts the worker thread. Why: the plugin's start calls it once.
pub fn start() {
    wbs_plugin::spawn_named("telephone-audio", run);
}

/// The recorded blocks of a run.
#[cfg(test)]
#[path = "recording_tests.rs"]
mod recording_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_send_source_with_too_many_channels_is_refused() {
        let base = std::env::temp_dir().join(format!("wbs-telephone-wide-{}", std::process::id()));
        for (channel_count, problem) in [(MAXIMUM_CHANNELS, ""), (MAXIMUM_CHANNELS + 1, "wbs-test-wide-65: 65 channels (1 … 64)")] {
            let id = format!("wbs-test-wide-{channel_count}");
            let flow = Arc::new(MxlFlow::new(&base.to_string_lossy(), "dom", &id, "WIDE", FLOW_RATE as u32, channel_count, FLOW_RATE, 256, "generator"));
            wbs_mxl::register_flow(flow);
            let mut source = Source { id: id.clone(), reader: None, cursor: 0, tried: None, left_out: false, problem: String::new() };
            source.read(480, Instant::now());
            assert_eq!((source.reader.is_some(), source.problem.as_str()), (problem.is_empty(), problem));
            wbs_mxl::unregister_flow(&id);
        }
    }

    #[test]
    fn the_resamplers_follow_the_call_rate_up_and_down() {
        let mut strip = Strip::new();
        for call_rate in [16_000, 8_000, 48_000, 16_000] {
            strip.set_rate(call_rate);
            let (mut narrowed, mut widened) = (Vec::new(), Vec::new());
            strip.down.push(&[0.0; FLOW_RATE / 100], &mut narrowed);
            strip.up.push(&narrowed, &mut widened);
            assert_eq!((narrowed.len(), widened.len()), (call_rate / 100, FLOW_RATE / 100), "{call_rate}");
        }
    }

    #[test]
    fn keys_that_wait_stay_over_a_change_of_rate_and_still_end() {
        let mut queues = Queues::new(16_000);
        queues.keypad.press("5");
        // past the whole length of a key at 8 kilohertz (1280 samples), short of its length at 16
        queues.keypad.sound(&mut [0.0; 2000], 16_000);
        queues.set_rate(8_000);
        let mut frame = [0.5; 1280];
        queues.keypad.sound(&mut frame, 8_000);
        assert!(frame.iter().take(800).any(|sample| sample.abs() > 0.1), "the key sounds at the new rate");
        let mut after = [0.5; 160];
        queues.keypad.sound(&mut after, 8_000);
        assert_eq!(after, [0.5; 160], "the key has ended: the audio passes");
    }
}
