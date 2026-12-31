// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! X757 RECORD DESTINATION: the plugin `x-record`, route /api/x-record. OBS (Open Broadcaster Software) Studio as the record destination.
//!
//! The console's sound reaches OBS through the Ward-Beck OBS plugin (the WBS (Ward-Beck Systems) TAP source: MASTER, SUB, `AUX` …); this
//! module starts and stops OBS's recording and picks its programme scene, over OBS's own obs-websocket v5 server
//! (obs.rs). The controls (SPOG (Like.audio SPOG) obs-recorder):
//!
//!   `REC`     StartRecord (the red lamp: OBS records)
//!   STOP    StopRecord
//!   PAUSE   PauseRecord / ResumeRecord (OBS cannot pause while its Recording Quality is "Same as stream", its default:
//!           it answers the request and records on; so the record state is read back, and a PAUSE that did not take is
//!           the `fault`, answered as an error, until the next key that works)
//!   SCENE   ring: OBS's scenes, top first as OBS lists them; a pick is SetCurrentProgramScene
//!   TIME    the record time (a readout)
//!
//! SPROCKETS' A/V record key drives this plugin too (audio and video on one timecode frame boundary): it reads the
//! recording length, frame rate, format and disk space, and the command time and file of a key's reply.

use crate::obs;
use crate::state::{self, lock};
use crate::types::{Link, RecordPost, RecordState, Scene};
use serde_json::{json, Value};
use std::time::{Duration, Instant};
use wbs_plugin::reply::{json_error, loads};
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The plugin of the X757.
struct RecordPlugin;

impl Plugin for RecordPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "x-record"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        let state = status();
        vec![wbs_plugin::Device {
            id: "x757".into(),
            label: "X757 RECORD DESTINATION".into(),
            kind: "recorder".into(),
            on: state.recording,
            endpoints: vec!["/api/x-record".into()],
            extra: json!({"scene": state.scenes.get(state.scene as usize).map(|scene| scene.name.clone()), "timecode": state.timecode}),
            ..Default::default()
        }]
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/x-record").then(|| Ok(json_reply(&serde_json::to_value(status()).unwrap_or(Value::Null))))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/x-record").then(|| {
            Ok(match loads(body).and_then(|value| post(&value)) {
                Ok(state) => json_reply(&serde_json::to_value(state).unwrap_or(Value::Null)),
                Err(error) => json_error(400, &error),
            })
        })
    }
}

/// Registers the plugin and its parameters.
pub fn plug() {
    wbs_plugin::register(&RecordPlugin);
    wbs_plugin::params::declare(params());
}

/// The cache key of OBS's state. Why: one session a second at most, however often the registry reads.
const KEY: &str = "obs:status";

/// Gives OBS's record status and scene list: [GetRecordStatus, GetSceneList], from the cache when under 1 s old.
fn read() -> Result<Value, String> {
    if let Some(answer) = state::fresh(KEY, Duration::from_secs(1)) {
        return answer;
    }
    let (url, password) = {
        let state = lock();
        (state.obs.clone(), state.obs_password.clone())
    };
    let answer = obs::session(&url, &password, &[("GetRecordStatus", Value::Null), ("GetSceneList", Value::Null)]).map(Value::Array);
    state::keep(KEY, answer.clone());
    answer
}

/// The recording formats of OBS whose file can be read while it grows (plain MP4 and MOV cannot: their index is
/// written at the end).
const GROWING_FORMATS: [&str; 7] = ["mkv", "hybrid_mp4", "hybrid_mov", "fragmented_mp4", "fragmented_mov", "flv", "mpegts"];

/// The cache key of OBS's recording set-up.
const SETUP_KEY: &str = "obs:setup";

/// Gives OBS's recording set-up: [GetStats, GetVideoSettings, output mode, simple format, advanced format], from the
/// cache when under 1 s old.
///
/// Why a session of its own: an OBS that does not answer one of these still records and switches.
fn read_setup() -> Result<Value, String> {
    if let Some(answer) = state::fresh(SETUP_KEY, Duration::from_secs(1)) {
        return answer;
    }
    let (url, password) = {
        let state = lock();
        (state.obs.clone(), state.obs_password.clone())
    };
    let parameter = |category: &str, name: &str| ("GetProfileParameter", json!({"parameterCategory": category, "parameterName": name}));
    let requests = [("GetStats", Value::Null), ("GetVideoSettings", Value::Null), parameter("Output", "Mode"), parameter("SimpleOutput", "RecFormat2"), parameter("AdvOut", "RecFormat2")];
    let answer = obs::session(&url, &password, &requests).map(Value::Array);
    state::keep(SETUP_KEY, answer.clone());
    answer
}

/// Puts OBS's recording set-up into the reply.
fn add_setup(out: &mut RecordState, setup: &Value) {
    out.disk_free_megabytes = setup[0]["availableDiskSpace"].as_f64().unwrap_or(-1.0);
    let denominator = setup[1]["fpsDenominator"].as_f64().filter(|denominator| *denominator > 0.0);
    out.video_frames_per_second = denominator.map_or(0.0, |denominator| setup[1]["fpsNumerator"].as_f64().unwrap_or(0.0) / denominator);
    let value = |index: usize| setup[index]["parameterValue"].as_str().or_else(|| setup[index]["defaultParameterValue"].as_str()).unwrap_or("");
    out.format = value(if value(2) == "Advanced" { 4 } else { 3 }).to_string();
    out.readable_while_recording = GROWING_FORMATS.contains(&out.format.as_str());
}

/// Gives OBS's scenes, top first (OBS's list is bottom first: sceneIndex 0 is the lowest).
fn scenes(list: &Value) -> Vec<String> {
    let mut found: Vec<(i64, String)> = list["scenes"].as_array().into_iter().flatten().filter_map(|scene| Some((scene["sceneIndex"].as_i64().unwrap_or(0), scene["sceneName"].as_str()?.to_string()))).collect();
    found.sort_by(|left, right| right.0.cmp(&left.0));
    found.into_iter().map(|(_, name)| name).collect()
}

/// Gives GET /api/x-record.
pub fn status() -> RecordState {
    let answer = read();
    let url = lock().obs.clone();
    let mut out = RecordState { link: Link { online: answer.is_ok(), error: answer.as_ref().err().cloned().unwrap_or_default(), url }, disk_free_megabytes: -1.0, ..Default::default() };
    if let Ok(document) = &answer {
        let record_status = &document[0];
        out.recording = record_status["outputActive"].as_bool().unwrap_or(false);
        out.paused = record_status["outputPaused"].as_bool().unwrap_or(false);
        // a fault is over once OBS is paused or records no more, whoever did it
        if out.paused || !out.recording {
            lock().record_fault.clear();
        }
        out.fault = lock().record_fault.clone();
        out.timecode = if out.recording { record_status["outputTimecode"].as_str().unwrap_or("").split('.').next().unwrap_or("").to_string() } else { String::new() };
        let names = scenes(&document[1]);
        let current = document[1]["currentProgramSceneName"].as_str().unwrap_or("");
        out.scene = names.iter().position(|name| name == current).unwrap_or(0) as u32;
        out.scenes = names.into_iter().map(|name| Scene { name }).collect();
        out.duration_milliseconds = if out.recording { record_status["outputDuration"].as_f64().unwrap_or(0.0) } else { 0.0 };
        if let Ok(setup) = read_setup() {
            add_setup(&mut out, &setup);
        }
    }
    out
}

/// Applies POST /api/x-record: the address, the password, `REC` / STOP / PAUSE, a scene.
pub fn post(value: &Value) -> Result<RecordState, String> {
    let arrived = Instant::now();
    let (mut command_milliseconds, mut output_path) = (0.0, String::new());
    let body: RecordPost = serde_json::from_value(value.clone()).map_err(|error| format!("body: {error}"))?;
    if let Some(key) = &body.key {
        if !["rec", "stop", "pause"].contains(&key.as_str()) {
            return Err("key: rec, stop or pause".into());
        }
    }
    if let Some(address) = &body.url {
        if !address.starts_with("ws://") {
            return Err("url: ws://host:4455".into());
        }
    }
    {
        let mut state = lock();
        if let Some(address) = &body.url {
            state.obs = address.trim_end_matches('/').into();
        }
        if let Some(password) = &body.password {
            state.obs_password = password.clone();
        }
    }
    state::stale();
    let mut requests: Vec<(&str, Value)> = Vec::new();
    if let Some(index) = body.scene {
        let value = read()?;
        let names = scenes(&value[1]);
        let name = names.get(index as usize).ok_or_else(|| format!("scene: 0 … {}", names.len().saturating_sub(1)))?;
        requests.push(("SetCurrentProgramScene", json!({"sceneName": name})));
    }
    match body.key.as_deref() {
        Some("rec") => requests.push(("StartRecord", Value::Null)),
        Some("stop") => requests.push(("StopRecord", Value::Null)),
        Some("pause") => {
            let paused = read().ok().and_then(|value| value[0]["outputPaused"].as_bool()).unwrap_or(false);
            requests.push((if paused { "ResumeRecord" } else { "PauseRecord" }, Value::Null));
        }
        _ => {}
    }
    if !requests.is_empty() {
        let (url, password) = {
            let state = lock();
            (state.obs.clone(), state.obs_password.clone())
        };
        let answer = obs::session(&url, &password, &requests);
        command_milliseconds = arrived.elapsed().as_secs_f64() * 1000.0;
        state::stale();
        output_path = answer?.iter().find_map(|data| data["outputPath"].as_str()).unwrap_or("").to_string();
        wbs_log::information("x-record", &requests.iter().map(|(key, _)| *key).collect::<Vec<_>>().join(", "));
        if body.key.is_some() {
            lock().record_fault.clear();
        }
        if requests.iter().any(|(kind, _)| *kind == "PauseRecord") && !paused_after(&url, &password) {
            let fault = "OBS DID NOT PAUSE: set its Recording Quality to other than \"Same as stream\"".to_string();
            lock().record_fault = fault.clone();
            state::stale();
            wbs_log::information("x-record", &fault);
            return Err(fault);
        }
    }
    state::save();
    Ok(RecordState { command_milliseconds, output_path, ..status() })
}

/// Whether OBS says it is paused, asked for up to half a second. Why: it answers PauseRecord before it acts, or
/// without acting at all. An OBS that does not answer the question is not reported as a failed pause.
fn paused_after(url: &str, password: &str) -> bool {
    for _ in 0..5 {
        std::thread::sleep(Duration::from_millis(100));
        match obs::session(url, password, &[("GetRecordStatus", Value::Null)]) {
            Ok(answer) if answer[0]["outputPaused"] != true && answer[0]["outputActive"] == true => {}
            _ => return true,
        }
    }
    false
}

/// Gives the parameters of the X757.
pub fn params() -> Vec<wbs_plugin::params::Parameter> {
    use wbs_plugin::params::Parameter;
    let module = "x-record";
    let route = "/api/x-record";
    vec![
        Parameter::boolean(module, "x-record/online", "X757 RECORD · LINK").read(route, "/link/online"),
        Parameter::boolean(module, "x-record/recording", "X757 RECORD · REC").read(route, "/recording"),
        Parameter::boolean(module, "x-record/paused", "X757 RECORD · PAUSED").read(route, "/paused"),
        Parameter::text(module, "x-record/fault", "X757 RECORD · FAULT").read(route, "/fault"),
        Parameter::action(module, "x-record/rec", "X757 RECORD · REC").write(route, r#"{"key": "rec"}"#),
        Parameter::action(module, "x-record/stop", "X757 RECORD · STOP").write(route, r#"{"key": "stop"}"#),
        Parameter::action(module, "x-record/pause", "X757 RECORD · PAUSE").write(route, r#"{"key": "pause"}"#),
        Parameter::number(module, "x-record/scene", "X757 RECORD · SCENE", 0.0, 199.0, "", 1.0).read(route, "/scene").write(route, r#"{"scene": $v}"#).on_air(),
    ]
}
