// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! CONDITIONING: the MXL VIDEO ▸ CONDITIONING BUCKET's Tap plugin (XTM.WBSps.ca#200). It makes remote video
//! house-ready by driving two MXL media functions over HTTP, each in its own container, never linked:
//!
//! - the mxl-color-corrector (LeeO86, MIT): X725 FRAME SYNC 1-2 and X726 COLOUR CORRECT 1-2, each one of its channels;
//! - the mxl-frame-rate-converter (LeeO86, MIT): X727 FRAME RATE.
//!
//! Control only: no picture comes through the Tap. The functions keep their own.
//!
//! API:
//! - GET  /api/conditioning: types::CondState (the settings, what each function last said, the faults)
//! - POST /api/conditioning: types::CondPost. The reply is the new GET reply.
//!
//! Two threads: the sender (a POST wakes it; it sends the latest settings) and the poll (every 2 s: the corrector's
//! channels and status, the converter's status; 300 ms timeouts). Files: model.rs, types.rs, engine.rs, http.rs,
//! plugin.rs. The settings are saved in conditioning.json beside the Tap log.

#[cfg(test)]
mod api_tests;
pub mod engine;
pub mod http;
pub mod model;
mod plugin;
pub mod types;
pub use plugin::plug;

use engine::{Engine, Live};
use serde_json::Value;
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

/// The one shared engine; it loads conditioning.json on the first call.
fn state() -> &'static Mutex<Engine> {
    static S: OnceLock<Mutex<Engine>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Engine::new(load())))
}
/// Locks the engine; a poisoned lock still gives it.
fn lock() -> MutexGuard<'static, Engine> {
    state().lock().unwrap_or_else(|e| e.into_inner())
}
/// Wakes the sender after a POST.
fn wake() -> &'static Condvar {
    static C: OnceLock<Condvar> = OnceLock::new();
    C.get_or_init(Condvar::new)
}

/// conditioning.json, beside the Tap log.
fn save_path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("conditioning.json")
}
/// Reads conditioning.json; a missing or bad file gives the defaults.
fn load() -> model::Settings {
    let Some(top) = std::fs::read_to_string(save_path()).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()) else { return Default::default() };
    let mut base = serde_json::to_value(model::Settings::default()).unwrap_or(Value::Null);
    overlay(&mut base, top);
    serde_json::from_value(base).unwrap_or_default()
}
/// Writes conditioning.json; a write error is ignored.
fn save(s: &model::Settings) {
    if let Ok(t) = serde_json::to_string(s) {
        let _ = std::fs::write(save_path(), t);
    }
}

/// Lays `top` over `base`: objects key by key, arrays item by item, anything else replaced.
///
/// Why: a saved file from an older build lacks the newer keys; laid over the defaults, it still loads whole (the
/// structs carry no serde defaults, so the reply's schema keeps every key required).
pub fn overlay(base: &mut Value, top: Value) {
    match (base, top) {
        (Value::Object(b), Value::Object(t)) => {
            for (k, v) in t {
                match b.get_mut(&k) {
                    Some(slot) => overlay(slot, v),
                    None => {
                        b.insert(k, v);
                    }
                }
            }
        }
        (Value::Array(b), Value::Array(t)) => {
            for (i, v) in t.into_iter().enumerate() {
                match b.get_mut(i) {
                    Some(slot) => overlay(slot, v),
                    None => b.push(v),
                }
            }
        }
        (b, t) => *b = t,
    }
}

/// Gives GET /api/conditioning. It never acts (the poll thread reads the functions, not this).
pub fn status() -> Value {
    serde_json::to_value(lock().reply()).unwrap_or(Value::Null)
}

/// Applies POST /api/conditioning, saves, wakes the sender, gives the new GET reply.
pub fn post(body: &Value) -> Result<Value, String> {
    let (b, unit) = types::parse(body)?;
    {
        let mut e = lock();
        e.apply(&b, unit);
        save(&e.s);
    }
    wake().notify_all();
    Ok(status())
}

/// Sends what is pending, once, and notes each result. Why: the sender loops on it; a test calls it to flush.
pub fn send_pending() {
    let sends = lock().take_sends();
    for s in sends {
        let r = http::send(s.method, &s.url, Some(&s.body));
        if let Err(e) = &r {
            wbs_log::info("conditioning", &format!("{} {}: {e}", s.method, s.url));
        }
        lock().sent(&s, &r);
    }
}

/// Reads both functions once (300 ms each at most). Why: the poll thread calls it; GET never does.
pub fn poll_once() {
    let (cc, frc) = {
        let e = lock();
        (e.s.links.cc.clone(), e.s.links.frc.clone())
    };
    let get = |base: &str, path: &str| -> Option<Value> {
        if base.trim().is_empty() {
            return None;
        }
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_millis(300)).build();
        serde_json::from_str(&agent.get(&http::join(base, path)).call().ok()?.into_string().ok()?).ok()
    };
    let cc_live = get(&cc, "/api/v1/channels").map(|chans| {
        let simd = get(&cc, "/api/v1/status").and_then(|s| s.pointer("/simd/level").and_then(Value::as_str).map(String::from)).unwrap_or_default();
        (engine::chans_of(&chans), simd)
    });
    let frc_live = get(&frc, "/api/v1/status").map(|v| engine::frc_of(&v));
    let mut e = lock();
    e.polled(Live { cc: cc_live, frc: frc_live });
    if !e.dirty.is_empty() {
        wake().notify_all();
    }
}

/// Starts the sender and the poll. A second call does nothing.
pub fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    wbs_plugin::spawn_named("cond-send", || loop {
        {
            let e = lock();
            let _e = wake().wait_while(e, |e| e.dirty.is_empty() && e.frc_keys.is_empty()).unwrap_or_else(|x| x.into_inner());
        }
        send_pending();
        std::thread::sleep(Duration::from_millis(50));
    });
    wbs_plugin::spawn_named("cond-poll", || loop {
        poll_once();
        std::thread::sleep(Duration::from_secs(2));
    });
}

/// Gives the five units as devices. Why: GET /api/plugins, NMOS and BCP-008 list each and whether its function answers.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let r = lock().reply();
    let mut out = Vec::new();
    for (i, f) in r.fs.iter().enumerate() {
        out.push(wbs_plugin::Device {
            id: format!("fs{}", i + 1),
            label: format!("X725 FRAME SYNC {}", i + 1),
            kind: "frame-sync".into(),
            on: r.cc_up && !f.unit.bypass,
            endpoints: vec![format!("/api/conditioning#fs{}", i + 1)],
            extra: serde_json::json!({"cc_channel": f.unit.cc_channel, "fault": f.fault}),
            ..Default::default()
        });
    }
    for (i, c) in r.cc.iter().enumerate() {
        out.push(wbs_plugin::Device {
            id: format!("cc{}", i + 1),
            label: format!("X726 COLOUR CORRECT {}", i + 1),
            kind: "colour-corrector".into(),
            on: r.cc_up && !c.unit.bypass,
            endpoints: vec![format!("/api/conditioning#cc{}", i + 1)],
            extra: serde_json::json!({"cc_channel": c.unit.cc_channel, "fault": c.fault}),
            ..Default::default()
        });
    }
    out.push(wbs_plugin::Device {
        id: "frc".into(),
        label: "X727 FRAME RATE".into(),
        kind: "frame-rate-converter".into(),
        on: r.frc_up,
        endpoints: vec!["/api/conditioning#frc".into()],
        extra: serde_json::json!({"rate": r.frc.unit.rate, "mode": r.frc.unit.mode, "restart": r.frc.restart, "fault": r.frc.fault}),
        ..Default::default()
    });
    out
}
