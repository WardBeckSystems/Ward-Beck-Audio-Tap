// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The settings the three modules share (which LSM channel, the lever's window, the picked clip …), saved in
//! x-replay.json beside the Tap log, and the replay's status, read at most once each 400 ms.
//!
//! Why one state: the REPLAY CONTROL picks the channel that CLIPS plays to and that ISO's disk readout comes with;
//! the parameter registry reads all three plugins each 250 ms, and the far replay must not be asked three times.

use crate::http::Far;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// The replay's own default web port (its README: WEB_PORT 8150).
pub const DEFAULT_URL: &str = "http://127.0.0.1:8150";
/// How long a status read stays good. Why: three plugins and the registry read it; the replay answers once.
const FRESH: Duration = Duration::from_millis(400);

/// The settings, and the last status read.
pub struct State {
    /// The address of mxl-replay.
    pub url: String,
    /// The LSM channel driven (0 = A).
    pub channel: usize,
    /// The camera picked (1-based, as the replay counts them).
    pub angle: u32,
    /// The SPEED key lit ("25" … "100").
    pub speed: String,
    /// The lever, 0 … 100 % (100 = the live edge, 0 = `window_s` back).
    pub position: f64,
    /// The lever's travel in seconds (the orange WINDOW knob).
    pub window_s: f64,
    /// The CLIP ring's place in the clip list.
    pub clip: usize,
    /// The PLAYLIST ring's place in the playlists.
    pub playlist: usize,
    /// The last read of each far path: when, and what (or the error).
    cache: HashMap<String, (Instant, Result<Value, String>)>,
}

impl Default for State {
    fn default() -> State {
        State { url: DEFAULT_URL.into(), channel: 0, angle: 1, speed: "100".into(), position: 100.0, window_s: 60.0, clip: 0, playlist: 0, cache: HashMap::new() }
    }
}

/// Gives the one shared state (loaded from x-replay.json the first time).
fn cell() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(load()))
}

/// Locks the state. A poisoned lock still gives it. Why: a panic in one request must not stop the bucket.
pub fn lock() -> MutexGuard<'static, State> {
    cell().lock().unwrap_or_else(|e| e.into_inner())
}

/// Gives the client of the replay. Why: each call takes the address as it is now.
pub fn far() -> Far {
    Far::new(&lock().url)
}

/// Gives the replay's status (`GET /api/v1/status`), from the cache when it is fresh.
pub fn status() -> Result<Value, String> {
    cached("/api/v1/status")
}

/// Gives GET `path` of the replay, from the cache when it is fresh (400 ms).
///
/// Why: three plugins and the parameter registry read each 250 ms; the replay answers once. The lock is not held
/// during the HTTP call: a slow replay must not block the other plugins' reads.
pub fn cached(path: &str) -> Result<Value, String> {
    let url = {
        let s = lock();
        if let Some((at, r)) = s.cache.get(path) {
            if at.elapsed() < FRESH {
                return r.clone();
            }
        }
        s.url.clone()
    };
    let r = Far::new(&url).get(path);
    lock().cache.insert(path.to_string(), (Instant::now(), r.clone()));
    r
}

/// Gives the replay's `/metrics` text, from the cache when it is fresh (400 ms).
pub fn metrics() -> Result<String, String> {
    let url = {
        let state = lock();
        if let Some((at, answer)) = state.cache.get("/metrics") {
            if at.elapsed() < FRESH {
                return answer.clone().map(|value| value.as_str().unwrap_or_default().to_string());
            }
        }
        state.url.clone()
    };
    let answer = Far::new(&url).get_text("/metrics");
    lock().cache.insert("/metrics".into(), (Instant::now(), answer.clone().map(Value::String)));
    answer
}

/// Forgets the cached status. Why: after a command the next read shows its result.
pub fn stale() {
    lock().cache.clear();
}

/// Gives the 1-based number of the driven channel, as the replay's paths count it (`/channels/{n}`).
pub fn channel_no() -> usize {
    lock().channel + 1
}

/// Gives the TAI time now, in ns since 1970. Why: the lever sets an absolute position (`tai_ns`); the replay stamps
/// every frame with its TAI grain time. TAI = UTC + 37 s (since 2017).
pub fn tai_now_ns() -> i128 {
    let utc = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    utc.as_nanos() as i128 + 37_000_000_000
}

/// Gives the path of x-replay.json: beside the Tap log.
fn path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("x-replay.json")
}

/// Reads the settings (the env address first). Why: the choices stay over a restart of the Tap. In the tests: the
/// defaults, never the live Tap's file.
fn load() -> State {
    let mut s = State::default();
    if !cfg!(test) {
        if let Some(v) = std::fs::read_to_string(path()).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) {
            if let Some(u) = v["url"].as_str().filter(|u| u.starts_with("http")) {
                s.url = u.into();
            }
            s.channel = v["channel"].as_u64().map_or(0, |c| (c as usize).min(crate::CHANNELS.len() - 1));
            s.window_s = v["window_s"].as_f64().map_or(60.0, |w| w.clamp(5.0, 600.0));
            s.angle = v["angle"].as_u64().map_or(1, |a| a.clamp(1, crate::CAMERAS as u64) as u32);
            if let Some(sp) = v["speed"].as_str().filter(|x| crate::SPEEDS.contains(x)) {
                s.speed = sp.into();
            }
        }
        if let Ok(u) = std::env::var("WBS_MXL_REPLAY_URL") {
            if u.starts_with("http") {
                s.url = u;
            }
        }
    }
    s
}

/// Writes the settings. Why: `load` reads them back. Not in the tests. A write error is ignored.
pub fn save() {
    if cfg!(test) {
        return;
    }
    let v = {
        let s = lock();
        json!({"url": s.url, "channel": s.channel, "window_s": s.window_s, "angle": s.angle, "speed": s.speed})
    };
    let _ = std::fs::write(path(), v.to_string());
}

/// Sets the address of the replay. Why: POST {"url": …} from the API card, and the tests (a mock far end).
pub fn set_url(url: &str) -> Result<(), String> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("url: http://host:port".into());
    }
    let mut s = lock();
    s.url = url.trim_end_matches('/').to_string();
    s.cache.clear();
    Ok(())
}

#[cfg(test)]
/// Puts the state back to the defaults at `url`. Why: each test starts clean against its own mock.
pub fn reset(url: &str) {
    *lock() = State { url: url.into(), ..State::default() };
}
