// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! ROOM RESPONSE (issue 346 of the XTM (Ward-Beck XTM console)): plays a logarithmic sine sweep, records one chosen flow
//! (a measurement microphone), and gives the decay of the room in slices that CM-6 WATERFALL draws.
//!
//! No default device: the sweep goes only to the flow `wbs-room-sweep`, which the operator sends to an output, and the
//! microphone is the flow that the operator names. Nothing sounds until a request says `start`, and the sweep's peak
//! is never above −12 decibels relative to full scale (`response::LEVELS`). Any error stops the sweep at once: an input
//! that is not there, that stops, that jumps or that clips, and a Tap that was held up.
//!
//! The flow is there from the start of the Tap (silent, with no ring until something reads it), so the operator can send
//! it to an output before the microphone is chosen, and the AES67 transmitters give it its SDP (Session Description
//! Protocol) text. `output` and `input_path` of the answer say, in the words of the SDP, what was chosen.
//!
//! API (Application Programming Interface):
//! - GET /api/room-response: the choice, the state, the flows and the last measurement.
//! - POST /api/room-response: any of {"input": flow id} · {"level_decibels": −60 … −12} · {"seconds": 2 … 10} ·
//!   {"start": true} · {"stop": true}.
//!
//! Files: lib.rs has the state and the API, worker.rs the sweep and the recording, response.rs the arithmetic,
//! plugin.rs the connection to the host.

mod plugin;
pub mod response;
mod worker;

pub use plugin::plug;
pub use worker::start;

use response::{Measurement, LEVELS, RATE};
use serde_json::{json, Map, Value};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};

/// The flow that carries the sweep.
pub const SWEEP_FLOW: &str = "wbs-room-sweep";

#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub enum Stage {
    #[default]
    Idle,
    Running,
    Computing,
    Done,
    Failed,
}

#[derive(Clone, Debug)]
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
    /// the last measurement that succeeded, with the number of its run. Shared, so that a copy of the state is short
    pub measurement: Option<(u64, Arc<Measurement>)>,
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
    if start && stop {
        return Err("start or stop, not both".into());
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

/// Gives the sweep's flow as it leaves the Tap: its AES67 transmitter, off until the operator switches it on, with its SDP
/// text. Null values: this Tap has no transmitters.
///
/// Why: an output is chosen by its SDP. The host's routes join the applications: no crate depends on another.
fn output() -> Value {
    let reply = wbs_plugin::route_get("/api/aes67", &format!("flow={SWEEP_FLOW}&fields=running,sdp"));
    let transmitters: Value = match reply {
        Some(Ok(wbs_plugin::Reply::Json(200, body))) => serde_json::from_slice(&body).unwrap_or_default(),
        _ => Value::Null,
    };
    let transmitter = &transmitters["transmitters"][0];
    json!({"flow": SWEEP_FLOW, "transmitting": transmitter["running"], "sdp": transmitter["sdp"]})
}

/// Gives GET /api/room-response.
pub fn status() -> Value {
    let mxl = wbs_plugin::services::mxl();
    let flows: Vec<Value> = mxl.flow_ids().into_iter().filter(|id| id != SWEEP_FLOW).filter_map(|id| mxl.flow_information(&id)).map(|flow| json!({"id": flow.flow_id, "label": flow.label})).collect();
    // asked before the lock below is taken: the lookups of the path read the state too (plugin.rs)
    let output = output();
    let input = lock().input.clone();
    let input_path = if input.is_empty() { Vec::new() } else { wbs_plugin::path::chain(&input) };
    let input_path: Vec<&str> = input_path.iter().map(|step| wbs_plugin::path::text_of(step)).collect();
    // The audio thread waits for this lock: it is held for the copy only.
    let state = lock().clone();
    let result = state.measurement.as_ref().map(|(run, measured)| {
        json!({"delay_seconds": measured.delay_seconds, "slice_seconds": response::SLICE_STEP as f64 / RATE as f64, "full": measured.full, "bass": measured.bass, "run": run})
    });
    json!({
        "input": state.input, "level_decibels": state.level_decibels, "seconds": state.seconds, "sweep_flow": SWEEP_FLOW,
        "state": match state.stage { Stage::Idle => "idle", Stage::Running => "running", Stage::Computing => "computing", Stage::Done => "done", Stage::Failed => "failed" },
        "progress": state.progress, "error": state.error, "flows": flows, "result": result,
        "output": output, "input_path": input_path,
    })
}

/// Gives one test at a time the one state of the measurement and the one sweep flow. Why: the tests of the plugin and
/// of the worker set and read the same state, and the test program runs them at the same time.
#[cfg(test)]
pub(crate) fn alone() -> std::sync::MutexGuard<'static, ()> {
    static ALONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ALONE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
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
        for wrong in [json!({"start": true}), json!({"level_decibels": -6.0}), json!({"seconds": 60}), json!({"input": SWEEP_FLOW}), json!({"input": "microphone", "mystery": 1}), json!({"input": "microphone", "start": true, "stop": true}), json!({"level_decibels": -11.999, "input": "microphone", "start": true})] {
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
