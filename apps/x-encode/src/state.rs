// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The settings of the three ENCODE modules (the far addresses, the encoder's two destinations, the picks), saved in
//! x-encode.json beside the Tap log, and a 400 milliseconds cache of the far reads.
//!
//! Why one state: one file, one lock; the parameter registry reads each plugin each 250 milliseconds, and the far ends must not
//! be asked that often.
//!
//! Secrets: the SRT (Secure Reliable Transport) passphrase (DRM (Digital Rights Management)) and the OBS (Open Broadcaster Software) password are kept here and in the environment only. No GET sends them.

use crate::http::Far;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// How long a far read stays good.
const FRESH: Duration = Duration::from_millis(400);

/// The two SRT destinations of one egress channel ("host:port"), and the leg on air.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Route {
    pub primary: String,
    pub secondary: String,
}

/// The settings, and the far reads.
pub struct State {
    /// mxl-srt-gateway (its WEB_PORT default 8120).
    pub gateway: String,
    /// mxl-webrtc-monitor (its WEB_PORT default 8100).
    pub monitor: String,
    /// The monitor's NMOS (Networked Media Open Specifications) Node API (Application Programming Interface) (its NMOS_PORT default 3242): IS-05 routes its receivers.
    pub monitor_nmos: String,
    /// OBS Studio's obs-websocket v5 server (default ws://127.0.0.1:4455).
    pub obs: String,
    /// The obs-websocket password ("" = none). Never sent in a GET.
    pub obs_password: String,
    /// The SRT passphrase the DRM key sets (AES-256). Never sent in a GET.
    pub passphrase: String,
    /// The DESTINATION ring's place among the gateway's egress channels.
    pub destination: usize,
    /// Each egress channel's two destinations, by channel id.
    pub routes: HashMap<String, Route>,
    /// AUTO: the Tap moves to SECONDARY when PRIMARY is down `failover_s` seconds.
    pub auto: bool,
    pub failover_seconds: f64,
    /// The MONITOR OUT's channel (0 = 1).
    pub monitor_channel: usize,
    /// The last PAUSE that OBS answered but did not act on ("" = none).
    pub record_fault: String,
    /// When the driven egress was last seen down (AUTO).
    pub down_since: Option<Instant>,
    /// The far reads: (base + path) → (when, what).
    cache: HashMap<String, (Instant, Result<Value, String>)>,
}

impl Default for State {
    fn default() -> State {
        State {
            gateway: "http://127.0.0.1:8120".into(),
            monitor: "http://127.0.0.1:8100".into(),
            monitor_nmos: "http://127.0.0.1:3242".into(),
            obs: "ws://127.0.0.1:4455".into(),
            obs_password: String::new(),
            passphrase: String::new(),
            destination: 0,
            routes: HashMap::new(),
            auto: false,
            failover_seconds: 3.0,
            monitor_channel: 0,
            record_fault: String::new(),
            down_since: None,
            cache: HashMap::new(),
        }
    }
}

fn cell() -> &'static Mutex<State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(load()))
}

/// Locks the state; a poisoned lock still gives it.
pub fn lock() -> MutexGuard<'static, State> {
    cell().lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Gives GET `base` + `path`, from the cache when it is fresh. The lock is not held during the call.
pub fn cached(base: &str, path: &str) -> Result<Value, String> {
    let key = format!("{base}{path}");
    if let Some((at, answer)) = lock().cache.get(&key) {
        if at.elapsed() < FRESH {
            return answer.clone();
        }
    }
    let answer = Far::new(base).get(path);
    lock().cache.insert(key, (Instant::now(), answer.clone()));
    answer
}

/// Keeps a read made elsewhere (OBS) in the cache under `key`.
pub fn keep(key: &str, answer: Result<Value, String>) {
    lock().cache.insert(key.to_string(), (Instant::now(), answer));
}

/// Gives a cached read under `key` when fresh (and no read when not).
pub fn fresh(key: &str, time_to_live: Duration) -> Option<Result<Value, String>> {
    lock().cache.get(key).filter(|(at, _)| at.elapsed() < time_to_live).map(|(_, answer)| answer.clone())
}

/// Forgets every cached read. Why: after a command the next read shows its result.
pub fn stale() {
    lock().cache.clear();
}

fn path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("x-encode.json")
}

/// Reads the settings, then the environment (WBS_MXL_SRT_GATEWAY_URL, WBS_MXL_WEBRTC_MONITOR_URL,
/// WBS_MXL_WEBRTC_MONITOR_NMOS_URL, WBS_OBS_WEBSOCKET_URL, WBS_OBS_PASSWORD, WBS_SRT_PASSPHRASE). In the tests: the
/// defaults alone.
fn load() -> State {
    let mut state = State::default();
    if cfg!(test) {
        return state;
    }
    // a file of an earlier version has the default file mode: write it again for its owner only
    if let Ok(contents) = std::fs::read_to_string(path()) {
        let _ = wbs_common::guard::write_private(&path(), &contents);
    }
    if let Some(saved) = std::fs::read_to_string(path()).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()) {
        let text = |key: &str| saved[key].as_str().filter(|value| !value.is_empty()).map(String::from);
        if let Some(value) = text("gateway") { state.gateway = value; }
        if let Some(value) = text("monitor") { state.monitor = value; }
        if let Some(value) = text("monitor_nmos") { state.monitor_nmos = value; }
        if let Some(value) = text("obs") { state.obs = value; }
        if let Some(value) = text("obs_password") { state.obs_password = value; }
        if let Some(value) = text("passphrase") { state.passphrase = value; }
        state.destination = saved["dest"].as_u64().unwrap_or(0) as usize;
        state.auto = saved["auto"].as_bool().unwrap_or(false);
        state.failover_seconds = saved["failover_s"].as_f64().unwrap_or(3.0).clamp(1.0, 30.0);
        state.monitor_channel = (saved["mon_channel"].as_u64().unwrap_or(0) as usize).min(3);
        for (id, route) in saved["routes"].as_object().into_iter().flatten() {
            state.routes.insert(id.clone(), Route { primary: route["primary"].as_str().unwrap_or("").into(), secondary: route["secondary"].as_str().unwrap_or("").into() });
        }
    }
    let environment = |key: &str| std::env::var(key).ok().filter(|value| !value.is_empty());
    if let Some(value) = environment("WBS_MXL_SRT_GATEWAY_URL") { state.gateway = value; }
    if let Some(value) = environment("WBS_MXL_WEBRTC_MONITOR_URL") { state.monitor = value; }
    if let Some(value) = environment("WBS_MXL_WEBRTC_MONITOR_NMOS_URL") { state.monitor_nmos = value; }
    if let Some(value) = environment("WBS_OBS_WEBSOCKET_URL") { state.obs = value; }
    if let Some(value) = environment("WBS_OBS_PASSWORD") { state.obs_password = value; }
    if let Some(value) = environment("WBS_SRT_PASSPHRASE") { state.passphrase = value; }
    state
}

/// Writes the settings (not in the tests). A write error is ignored.
pub fn save() {
    if cfg!(test) {
        return;
    }
    let document = {
        let state = lock();
        let routes: Map<String, Value> = state.routes.iter().map(|(channel_id, route)| (channel_id.clone(), json!({"primary": route.primary, "secondary": route.secondary}))).collect();
        json!({"gateway": state.gateway, "monitor": state.monitor, "monitor_nmos": state.monitor_nmos, "obs": state.obs, "obs_password": state.obs_password,
               "passphrase": state.passphrase, "dest": state.destination, "auto": state.auto, "failover_s": state.failover_seconds, "mon_channel": state.monitor_channel, "routes": routes})
    };
    // the file holds the OBS password and the SRT passphrase: only its owner can read it
    let _ = wbs_common::guard::write_private(&path(), &document.to_string());
}

#[cfg(test)]
/// The defaults, with the far ends at the mocks. Why: each test starts clean.
pub fn reset(gateway: &str, monitor: &str, nmos: &str, obs: &str) {
    *lock() = State { gateway: gateway.into(), monitor: monitor.into(), monitor_nmos: nmos.into(), obs: obs.into(), ..State::default() };
}
