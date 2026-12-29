// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! ROOM RESPONSE (XTM.WBSps.ca#346): plays a logarithmic sine sweep, records one chosen flow (a measurement
//! microphone), and gives the decay of the room in slices that CM-6 WATERFALL draws.
//!
//! No default device: the sweep goes only to the flow `wbs-room-sweep`, which the operator sends to an output, and the
//! microphone is the flow that the operator names. Nothing sounds until a request says `start`, and the sweep's peak
//! is never above −12 decibels relative to full scale.
//!
//! API (Application Programming Interface):
//! - GET /api/room-response: the choice, the state, the flows and the last measurement.
//! - POST /api/room-response: any of {"input": flow id} · {"level_decibels": −60 … −12} · {"seconds": 2 … 10} ·
//!   {"start": true} · {"stop": true}.

mod plugin;
pub mod response;

pub use plugin::plug;

use response::{Measurement, RATE};
use serde_json::{json, Map, Value};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// The flow that carries the sweep.
pub const SWEEP_FLOW: &str = "wbs-room-sweep";
/// The level of the sweep's peak, in decibels relative to full scale: the least, the usual and the most.
pub const LEVELS: (f64, f64, f64) = (-60.0, -30.0, -12.0);
/// What is recorded after the sweep ends, for the room to die away, in seconds.
const TAIL_SECONDS: f64 = 2.0;

#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub enum Stage {
    #[default]
    Idle,
    Running,
    Computing,
    Done,
    Failed,
}

#[derive(Debug)]
pub struct State {
    /// the flow that is recorded; empty: none chosen
    pub input: String,
    pub level_decibels: f64,
    pub seconds: f64,
    pub stage: Stage,
    pub error: String,
    /// counts the runs: a run that was stopped is not the run that is now
    pub run: u64,
    /// from 0 to 1 while running
    pub progress: f64,
    pub measurement: Option<Measurement>,
}

impl Default for State {
    fn default() -> State {
        State { input: String::new(), level_decibels: LEVELS.1, seconds: 5.0, stage: Stage::Idle, error: String::new(), run: 0, progress: 0.0, measurement: None }
    }
}

pub fn lock() -> MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(Mutex::default).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Changes the state by one request. Nothing changes when a part of the request is wrong.
fn apply(state: &mut State, request: &Map<String, Value>) -> Result<(), String> {
    let (mut input, mut level, mut seconds, mut start, mut stop) = (None, None, None, false, false);
    for (key, value) in request {
        match key.as_str() {
            "input" => {
                let id = value.as_str().ok_or("input is a flow")?.trim().trim_start_matches("mxl:");
                if id == SWEEP_FLOW {
                    return Err("the sweep cannot be its own microphone".into());
                }
                input = Some(id.to_string());
            }
            "level_decibels" => level = Some(value.as_f64().filter(|level| (LEVELS.0..=LEVELS.2).contains(level)).ok_or("level_decibels is from -60 to -12")?),
            "seconds" => seconds = Some(value.as_f64().filter(|seconds| (2.0..=10.0).contains(seconds)).ok_or("seconds is from 2 to 10")?),
            "start" => start = value.as_bool().ok_or("start is true or false")?,
            "stop" => stop = value.as_bool().ok_or("stop is true or false")?,
            other => return Err(format!("unknown setting {other}")),
        }
    }
    let busy = matches!(state.stage, Stage::Running | Stage::Computing);
    if busy && !stop && (input.is_some() || level.is_some() || seconds.is_some() || start) {
        return Err("a measurement runs: stop it first".into());
    }
    if start && input.as_deref().unwrap_or(&state.input).is_empty() {
        return Err("choose the input (the microphone) first".into());
    }
    state.input = input.unwrap_or_else(|| state.input.clone());
    state.level_decibels = level.unwrap_or(state.level_decibels);
    state.seconds = seconds.unwrap_or(state.seconds);
    if stop && busy {
        state.run += 1;
        state.stage = Stage::Idle;
    } else if start {
        state.run += 1;
        state.stage = Stage::Running;
        state.progress = 0.0;
        state.error.clear();
    }
    Ok(())
}

/// Handles POST /api/room-response. Gives the new GET.
pub fn post(request: &Map<String, Value>) -> Result<Value, String> {
    apply(&mut lock(), request)?;
    Ok(status())
}

/// Gives GET /api/room-response.
pub fn status() -> Value {
    let mxl = wbs_plugin::services::mxl();
    let flows: Vec<Value> = mxl.flow_ids().into_iter().filter(|id| id != SWEEP_FLOW).filter_map(|id| mxl.flow_info(&id)).map(|flow| json!({"id": flow.flow_id, "label": flow.label})).collect();
    let state = lock();
    let result = state.measurement.as_ref().map(|measured| {
        json!({"delay_seconds": measured.delay_seconds, "slice_seconds": response::SLICE_STEP as f64 / RATE as f64, "full": measured.full, "bass": measured.bass, "run": state.run})
    });
    json!({
        "input": state.input, "level_decibels": state.level_decibels, "seconds": state.seconds, "sweep_flow": SWEEP_FLOW,
        "state": match state.stage { Stage::Idle => "idle", Stage::Running => "running", Stage::Computing => "computing", Stage::Done => "done", Stage::Failed => "failed" },
        "progress": state.progress, "error": state.error, "flows": flows, "result": result,
    })
}

/// The recording of one run: the chosen flow from the moment of the start.
struct Take {
    run: u64,
    reader: wbs_rackio::Reader,
    /// where the recording reads on; None until the input is heard to run
    cursor: Option<usize>,
    /// the first head seen: the input runs when its head has moved from there
    first_head: Option<usize>,
    played: Vec<f32>,
    sent: usize,
    recorded: Vec<f32>,
    wanted: usize,
    began: Instant,
}

impl Take {
    fn open(run: u64, input: &str, seconds: f64, level_decibels: f64, now: Instant) -> Result<Take, String> {
        let reader = wbs_rackio::Reader::open(input).filter(|reader| reader.rate() as usize == RATE).ok_or("the input is not there, or is not at 48 kilohertz")?;
        let played = response::sweep(seconds, level_decibels);
        let wanted = played.len() + (TAIL_SECONDS * RATE as f64) as usize;
        Ok(Take { run, reader, cursor: None, first_head: None, played, sent: 0, recorded: Vec::with_capacity(wanted), wanted, began: now })
    }

    /// Adds what the input has written since the last call.
    fn record(&mut self) {
        let length = self.reader.len().max(1);
        let Some(head) = self.reader.head() else { return };
        let Some(cursor) = self.cursor else {
            // a flow that nothing read may be asleep: asking for its head wakes it
            match self.first_head {
                Some(first) if first != head => self.cursor = Some(head),
                _ => self.first_head = Some(head),
            }
            return;
        };
        let available = (head + length - cursor) % length;
        let count = available.min(wbs_rackio::MAX_BLOCK);
        if count == 0 {
            return;
        }
        let channels = self.reader.read(cursor, count);
        self.cursor = Some((cursor + count) % length);
        if let Some(first) = channels.first() {
            self.recorded.extend_from_slice(first);
        }
    }

    /// The next `frame_count` samples of the sweep, then silence. Silence also while the input is not yet heard to run.
    fn next(&mut self, frame_count: usize) -> Vec<f64> {
        if self.cursor.is_none() {
            return vec![0.0; frame_count];
        }
        let block = (0..frame_count).map(|position| self.played.get(self.sent + position).map_or(0.0, |&sample| f64::from(sample))).collect();
        self.sent += frame_count;
        block
    }
}

/// The worker: it writes the sweep flow (silence between runs, from the first choice of an input on) and records.
fn run_worker() {
    let mut flow = None;
    let mut take: Option<Take> = None;
    let (mut last, mut remainder) = (Instant::now(), 0u128);
    while !wbs_common::is_shutting_down() {
        let now = Instant::now();
        let (wanted, running, run, input, seconds, level) = {
            let state = lock();
            (!state.input.is_empty(), state.stage == Stage::Running, state.run, state.input.clone(), state.seconds, state.level_decibels)
        };
        if wanted && flow.is_none() {
            let engine = wbs_mxl::engine();
            let made = std::sync::Arc::new(wbs_mxl::MxlFlow::new(&engine.shm_base_dir(), &engine.domain_id(), SWEEP_FLOW, "ROOM SWEEP", RATE as u32, 1, RATE * wbs_rackio::RING_S, 256, "rack"));
            wbs_mxl::register_flow(made.clone());
            flow = Some(made);
            (last, remainder) = (now, 0);
        }
        let scaled = now.duration_since(last).as_nanos() * RATE as u128 + remainder;
        last = now;
        remainder = scaled % 1_000_000_000;
        let frame_count = ((scaled / 1_000_000_000) as usize).min(wbs_rackio::MAX_BLOCK);
        if take.as_ref().is_some_and(|take| !running || take.run != run) {
            take = None;
        }
        if running && take.is_none() {
            match Take::open(run, &input, seconds, level, now) {
                Ok(opened) => take = Some(opened),
                Err(error) => fail(run, error),
            }
        }
        if let Some(flow) = &flow {
            if frame_count > 0 {
                let block = take.as_mut().map_or_else(|| vec![0.0; frame_count], |take| take.next(frame_count));
                wbs_mxl::write_planar(flow, &[block]);
            }
        }
        if let Some(current) = take.as_mut() {
            current.record();
            let longest = Duration::from_secs_f64(2.0 * (seconds + TAIL_SECONDS));
            if current.recorded.len() >= current.wanted {
                if let Some(finished) = take.take() {
                    compute(finished);
                }
            } else if now.duration_since(current.began) > longest {
                fail(run, "the input gives no sound, or stopped".into());
                take = None;
            } else {
                let progress = current.recorded.len() as f64 / current.wanted as f64;
                let mut state = lock();
                if state.run == run {
                    state.progress = progress;
                }
            }
        }
        std::thread::sleep(Duration::from_millis(if take.is_some() { 5 } else { 20 }));
    }
}

/// Starts the worker thread. Why: the plugin's start calls it once.
pub fn start() {
    wbs_plugin::spawn_named("room-response", run_worker);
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
                state.measurement = Some(measurement);
            }
        }
        Err(error) => fail(run, error),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn nothing_starts_without_an_input_and_the_level_is_limited() {
        let mut state = State::default();
        for wrong in [json!({"start": true}), json!({"level_decibels": -6.0}), json!({"seconds": 60}), json!({"input": SWEEP_FLOW}), json!({"input": "microphone", "mystery": 1})] {
            assert!(apply(&mut state, &request(wrong.clone())).is_err(), "{wrong}");
        }
        assert_eq!((state.input.as_str(), state.stage), ("", Stage::Idle));
        apply(&mut state, &request(json!({"input": "mxl:microphone"}))).unwrap();
        assert_eq!((state.input.as_str(), state.stage), ("microphone", Stage::Idle), "choosing an input starts nothing");
        apply(&mut state, &request(json!({"start": true, "level_decibels": -40.0}))).unwrap();
        assert_eq!(state.stage, Stage::Running);
        assert!(apply(&mut state, &request(json!({"level_decibels": -20.0}))).is_err(), "not while it runs");
        let run = state.run;
        apply(&mut state, &request(json!({"stop": true}))).unwrap();
        assert!(state.stage == Stage::Idle && state.run > run);
    }
}
