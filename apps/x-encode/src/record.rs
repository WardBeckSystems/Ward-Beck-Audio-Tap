// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! X757 RECORD DESTINATION: the plugin `x-record`, route /api/x-record. OBS Studio as the record destination.
//!
//! The console's sound reaches OBS through the Ward-Beck OBS plugin (the WBS TAP source: MASTER, SUB, AUX …); this
//! module starts and stops OBS's recording and picks its programme scene, over OBS's own obs-websocket v5 server
//! (obs.rs). The controls (SPOG obs-recorder):
//!
//!   REC     StartRecord (the red lamp: OBS records)
//!   STOP    StopRecord
//!   PAUSE   PauseRecord / ResumeRecord
//!   SCENE   ring: OBS's scenes, top first as OBS lists them; a pick is SetCurrentProgramScene
//!   TIME    the record time (a readout)

use crate::obs;
use crate::state::{self, lock};
use crate::types::{Link, RecordPost, RecordState, Scene};
use serde_json::{json, Value};
use std::time::Duration;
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
        let s = status();
        vec![wbs_plugin::Device {
            id: "x757".into(),
            label: "X757 RECORD DESTINATION".into(),
            kind: "recorder".into(),
            on: s.recording,
            endpoints: vec!["/api/x-record".into()],
            extra: json!({"scene": s.scenes.get(s.scene as usize).map(|x| x.name.clone()), "timecode": s.timecode}),
            ..Default::default()
        }]
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/x-record").then(|| Ok(json_reply(&serde_json::to_value(status()).unwrap_or(Value::Null))))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/x-record").then(|| {
            Ok(match loads(body).and_then(|v| post(&v)) {
                Ok(s) => json_reply(&serde_json::to_value(s).unwrap_or(Value::Null)),
                Err(e) => json_error(400, &e),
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
    if let Some(r) = state::fresh(KEY, Duration::from_secs(1)) {
        return r;
    }
    let (url, pw) = {
        let s = lock();
        (s.obs.clone(), s.obs_password.clone())
    };
    let r = obs::session(&url, &pw, &[("GetRecordStatus", Value::Null), ("GetSceneList", Value::Null)]).map(Value::Array);
    state::keep(KEY, r.clone());
    r
}

/// Gives OBS's scenes, top first (OBS's list is bottom first: sceneIndex 0 is the lowest).
fn scenes(list: &Value) -> Vec<String> {
    let mut s: Vec<(i64, String)> = list["scenes"].as_array().into_iter().flatten().filter_map(|x| Some((x["sceneIndex"].as_i64().unwrap_or(0), x["sceneName"].as_str()?.to_string()))).collect();
    s.sort_by(|a, b| b.0.cmp(&a.0));
    s.into_iter().map(|(_, n)| n).collect()
}

/// Gives GET /api/x-record.
pub fn status() -> RecordState {
    let r = read();
    let url = lock().obs.clone();
    let mut out = RecordState { link: Link { online: r.is_ok(), error: r.as_ref().err().cloned().unwrap_or_default(), url }, ..Default::default() };
    if let Ok(v) = &r {
        let rec = &v[0];
        out.recording = rec["outputActive"].as_bool().unwrap_or(false);
        out.paused = rec["outputPaused"].as_bool().unwrap_or(false);
        out.timecode = if out.recording { rec["outputTimecode"].as_str().unwrap_or("").split('.').next().unwrap_or("").to_string() } else { String::new() };
        let names = scenes(&v[1]);
        let cur = v[1]["currentProgramSceneName"].as_str().unwrap_or("");
        out.scene = names.iter().position(|n| n == cur).unwrap_or(0) as u32;
        out.scenes = names.into_iter().map(|name| Scene { name }).collect();
    }
    out
}

/// Applies POST /api/x-record: the address, the password, REC / STOP / PAUSE, a scene.
pub fn post(v: &Value) -> Result<RecordState, String> {
    let b: RecordPost = serde_json::from_value(v.clone()).map_err(|e| format!("body: {e}"))?;
    if let Some(k) = &b.key {
        if !["rec", "stop", "pause"].contains(&k.as_str()) {
            return Err("key: rec, stop or pause".into());
        }
    }
    if let Some(u) = &b.url {
        if !u.starts_with("ws://") {
            return Err("url: ws://host:4455".into());
        }
    }
    {
        let mut s = lock();
        if let Some(u) = &b.url {
            s.obs = u.trim_end_matches('/').into();
        }
        if let Some(p) = &b.password {
            s.obs_password = p.clone();
        }
    }
    state::stale();
    let mut reqs: Vec<(&str, Value)> = Vec::new();
    if let Some(i) = b.scene {
        let v = read()?;
        let names = scenes(&v[1]);
        let name = names.get(i as usize).ok_or_else(|| format!("scene: 0 … {}", names.len().saturating_sub(1)))?;
        reqs.push(("SetCurrentProgramScene", json!({"sceneName": name})));
    }
    match b.key.as_deref() {
        Some("rec") => reqs.push(("StartRecord", Value::Null)),
        Some("stop") => reqs.push(("StopRecord", Value::Null)),
        Some("pause") => {
            let paused = read().ok().and_then(|v| v[0]["outputPaused"].as_bool()).unwrap_or(false);
            reqs.push((if paused { "ResumeRecord" } else { "PauseRecord" }, Value::Null));
        }
        _ => {}
    }
    if !reqs.is_empty() {
        let (url, pw) = {
            let s = lock();
            (s.obs.clone(), s.obs_password.clone())
        };
        let r = obs::session(&url, &pw, &reqs);
        state::stale();
        r?;
        wbs_log::info("x-record", &reqs.iter().map(|(k, _)| *k).collect::<Vec<_>>().join(", "));
    }
    state::save();
    Ok(status())
}

/// Gives the parameters of the X757.
pub fn params() -> Vec<wbs_plugin::params::Param> {
    use wbs_plugin::params::Param;
    let m = "x-record";
    let r = "/api/x-record";
    vec![
        Param::boolean(m, "x-record/online", "X757 RECORD · LINK").read(r, "/link/online"),
        Param::boolean(m, "x-record/recording", "X757 RECORD · REC").read(r, "/recording"),
        Param::boolean(m, "x-record/paused", "X757 RECORD · PAUSED").read(r, "/paused"),
        Param::action(m, "x-record/rec", "X757 RECORD · REC").write(r, r#"{"key": "rec"}"#),
        Param::action(m, "x-record/stop", "X757 RECORD · STOP").write(r, r#"{"key": "stop"}"#),
        Param::action(m, "x-record/pause", "X757 RECORD · PAUSE").write(r, r#"{"key": "pause"}"#),
        Param::number(m, "x-record/scene", "X757 RECORD · SCENE", 0.0, 199.0, "", 1.0).read(r, "/scene").write(r, r#"{"scene": $v}"#).on_air(),
    ]
}
