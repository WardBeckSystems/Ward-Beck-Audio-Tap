// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The settings of the three ENCODE modules (the far addresses, the encoder's two destinations, the picks), saved in
//! x-encode.json beside the Tap log, and a 400 ms cache of the far reads.
//!
//! Why one state: one file, one lock; the parameter registry reads each plugin each 250 ms, and the far ends must not
//! be asked that often.
//!
//! Secrets: the SRT passphrase (DRM) and the OBS password are kept here and in the environment only. No GET sends them.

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
    /// The monitor's NMOS Node API (its NMOS_PORT default 3242): IS-05 routes its receivers.
    pub monitor_nmos: String,
    /// OBS Studio's obs-websocket v5 server (default ws://127.0.0.1:4455).
    pub obs: String,
    /// The obs-websocket password ("" = none). Never sent in a GET.
    pub obs_password: String,
    /// The SRT passphrase the DRM key sets (AES-256). Never sent in a GET.
    pub passphrase: String,
    /// The DESTINATION ring's place among the gateway's egress channels.
    pub dest: usize,
    /// Each egress channel's two destinations, by channel id.
    pub routes: HashMap<String, Route>,
    /// AUTO: the Tap moves to SECONDARY when PRIMARY is down `failover_s` seconds.
    pub auto: bool,
    pub failover_s: f64,
    /// The MONITOR OUT's channel (0 = 1).
    pub mon_channel: usize,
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
            dest: 0,
            routes: HashMap::new(),
            auto: false,
            failover_s: 3.0,
            mon_channel: 0,
            down_since: None,
            cache: HashMap::new(),
        }
    }
}

fn cell() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(load()))
}

/// Locks the state; a poisoned lock still gives it.
pub fn lock() -> MutexGuard<'static, State> {
    cell().lock().unwrap_or_else(|e| e.into_inner())
}

/// Gives GET `base` + `path`, from the cache when it is fresh. The lock is not held during the call.
pub fn cached(base: &str, path: &str) -> Result<Value, String> {
    let key = format!("{base}{path}");
    if let Some((at, r)) = lock().cache.get(&key) {
        if at.elapsed() < FRESH {
            return r.clone();
        }
    }
    let r = Far::new(base).get(path);
    lock().cache.insert(key, (Instant::now(), r.clone()));
    r
}

/// Keeps a read made elsewhere (OBS) in the cache under `key`.
pub fn keep(key: &str, r: Result<Value, String>) {
    lock().cache.insert(key.to_string(), (Instant::now(), r));
}

/// Gives a cached read under `key` when fresh (and no read when not).
pub fn fresh(key: &str, ttl: Duration) -> Option<Result<Value, String>> {
    lock().cache.get(key).filter(|(at, _)| at.elapsed() < ttl).map(|(_, r)| r.clone())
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
    let mut s = State::default();
    if cfg!(test) {
        return s;
    }
    if let Some(v) = std::fs::read_to_string(path()).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
        let text = |k: &str| v[k].as_str().filter(|x| !x.is_empty()).map(String::from);
        if let Some(x) = text("gateway") { s.gateway = x; }
        if let Some(x) = text("monitor") { s.monitor = x; }
        if let Some(x) = text("monitor_nmos") { s.monitor_nmos = x; }
        if let Some(x) = text("obs") { s.obs = x; }
        if let Some(x) = text("obs_password") { s.obs_password = x; }
        if let Some(x) = text("passphrase") { s.passphrase = x; }
        s.dest = v["dest"].as_u64().unwrap_or(0) as usize;
        s.auto = v["auto"].as_bool().unwrap_or(false);
        s.failover_s = v["failover_s"].as_f64().unwrap_or(3.0).clamp(1.0, 30.0);
        s.mon_channel = (v["mon_channel"].as_u64().unwrap_or(0) as usize).min(3);
        for (id, r) in v["routes"].as_object().into_iter().flatten() {
            s.routes.insert(id.clone(), Route { primary: r["primary"].as_str().unwrap_or("").into(), secondary: r["secondary"].as_str().unwrap_or("").into() });
        }
    }
    let env = |k: &str| std::env::var(k).ok().filter(|x| !x.is_empty());
    if let Some(x) = env("WBS_MXL_SRT_GATEWAY_URL") { s.gateway = x; }
    if let Some(x) = env("WBS_MXL_WEBRTC_MONITOR_URL") { s.monitor = x; }
    if let Some(x) = env("WBS_MXL_WEBRTC_MONITOR_NMOS_URL") { s.monitor_nmos = x; }
    if let Some(x) = env("WBS_OBS_WEBSOCKET_URL") { s.obs = x; }
    if let Some(x) = env("WBS_OBS_PASSWORD") { s.obs_password = x; }
    if let Some(x) = env("WBS_SRT_PASSPHRASE") { s.passphrase = x; }
    s
}

/// Writes the settings (not in the tests). A write error is ignored.
pub fn save() {
    if cfg!(test) {
        return;
    }
    let v = {
        let s = lock();
        let routes: Map<String, Value> = s.routes.iter().map(|(k, r)| (k.clone(), json!({"primary": r.primary, "secondary": r.secondary}))).collect();
        json!({"gateway": s.gateway, "monitor": s.monitor, "monitor_nmos": s.monitor_nmos, "obs": s.obs, "obs_password": s.obs_password,
               "passphrase": s.passphrase, "dest": s.dest, "auto": s.auto, "failover_s": s.failover_s, "mon_channel": s.mon_channel, "routes": routes})
    };
    let _ = std::fs::write(path(), v.to_string());
}

#[cfg(test)]
/// The defaults, with the far ends at the mocks. Why: each test starts clean.
pub fn reset(gateway: &str, monitor: &str, nmos: &str, obs: &str) {
    *lock() = State { gateway: gateway.into(), monitor: monitor.into(), monitor_nmos: nmos.into(), obs: obs.into(), ..State::default() };
}
