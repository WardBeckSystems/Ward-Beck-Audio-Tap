// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! CCU: the MXL VIDEO ▸ CCU BUCKET's Tap plugin. It paints eight cameras (XTM.WBSps.ca#194).
//!
//! Why: the RCP side of SPOG's camera-control (iris, master black, master gain, gamma, shutter, R G B gain and black,
//! auto white balance, bars), driven from the console. Control only: no picture comes through the Tap.
//!
//! Each shading value goes to the camera's head over VISCA where the camera has that control, else onto the camera's
//! MXL flow through the mxl-color-corrector (LeeO86, MIT; its own container, HTTP only, never linked), else it is held
//! until a link takes it (route.rs has the table). The face's four modules per RCP are X720 CCU MASTER, X721 RGB GAIN,
//! X722 RGB BLACK and X723 CCU FUNCTIONS; two RCPs (A, B) each pick a camera.
//!
//! API:
//! - GET  /api/ccu: {rcps: [{id, cam}], cams: [{n, name, paint, link, scenes, via, fault}]} (types.rs)
//! - POST /api/ccu: see types::CcuPost. The reply is the new GET reply.
//!
//! Files: model.rs (the state), route.rs (where a control goes), visca.rs (the camera commands), http.rs (the
//! corrector's client), engine.rs (POST → state → plans), types.rs (the typed reply and body), plugin.rs (the host).
//! The state is saved in ccu.json beside the Tap log.

#[cfg(test)]
mod api_tests;
pub mod engine;
pub mod http;
pub mod model;
mod plugin;
pub mod route;
pub mod types;
pub mod visca;
pub use plugin::plug;

use engine::Engine;
use serde_json::Value;
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};

/// The one shared engine; it loads ccu.json on the first call. Why: the API, the worker and the devices list share it.
fn state() -> &'static Mutex<Engine> {
    static S: OnceLock<Mutex<Engine>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Engine::new(load())))
}
/// Locks the engine; a poisoned lock still gives it. Why: a panic in one thread must not stop the CCU.
fn lock() -> MutexGuard<'static, Engine> {
    state().lock().unwrap_or_else(|e| e.into_inner())
}
/// Wakes the sender. Why: a POST leaves work; the worker sends it without a poll loop.
fn wake() -> &'static Condvar {
    static C: OnceLock<Condvar> = OnceLock::new();
    C.get_or_init(Condvar::new)
}

/// Gives the path of ccu.json: beside the Tap log. Why: each Tap setting file is in the log's folder.
fn save_path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("ccu.json")
}
/// Reads ccu.json; a missing or bad file gives the defaults. Why: the paint, links and scenes stay over a restart.
fn load() -> model::Ccu {
    let Some(top) = std::fs::read_to_string(save_path()).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()) else { return Default::default() };
    let mut base = serde_json::to_value(model::Ccu::default()).unwrap_or(Value::Null);
    overlay(&mut base, top);
    serde_json::from_value(base).unwrap_or_default()
}
/// Writes ccu.json. A write error is ignored. Why: `load` reads it back.
fn save(c: &model::Ccu) {
    if let Ok(s) = serde_json::to_string(c) {
        let _ = std::fs::write(save_path(), s);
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

/// Gives GET /api/ccu. Why: the face polls it; the parameters (IS-12, IS-07, LOGIC) read it. It never acts.
pub fn status() -> Value {
    serde_json::to_value(lock().reply()).unwrap_or(Value::Null)
}

/// Applies POST /api/ccu, saves, wakes the sender, and gives the new GET reply.
///
/// Why: the reply comes at once; the camera and the corrector are reached by the worker, so a slow or missing device
/// never holds the face. Its error, if any, shows as the camera's `fault`.
pub fn post(body: &Value) -> Result<Value, String> {
    let b = types::parse(body)?;
    {
        let mut e = lock();
        e.apply(&b)?;
        save(&e.ccu);
    }
    wake().notify_all();
    Ok(status())
}

/// Sends what is pending, once. Why: the worker loops on it; a test calls it to flush.
pub fn send_pending() {
    let plans = lock().take_plans();
    for (i, link, plan) in plans {
        let r = route::send(&link, &plan);
        let mut e = lock();
        e.faults[i] = r.err().unwrap_or_default();
        if !e.faults[i].is_empty() {
            wbs_log::info("ccu", &format!("CAM {}: {}", i + 1, e.faults[i]));
        }
    }
}

/// Starts the sender thread. Why: it waits for a POST, then sends the latest values (a drag sends once per pass).
pub fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    wbs_plugin::spawn_named("ccu-send", || loop {
        {
            let e = lock();
            let idle = |e: &mut Engine| e.pending.iter().all(|p| p.keys.is_empty() && !p.auto_wb);
            let _e = wake().wait_while(e, |e| idle(e)).unwrap_or_else(|x| x.into_inner());
        }
        send_pending();
        // at most ~20 sends a second: a drag's values in between are folded into the next pass
        std::thread::sleep(std::time::Duration::from_millis(50));
    });
}

/// Gives the eight cameras as devices. Why: GET /api/plugins, NMOS and BCP-008 list each camera and where it goes.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let e = lock();
    e.ccu
        .cams
        .iter()
        .enumerate()
        .map(|(i, c)| wbs_plugin::Device {
            id: format!("cam-{}", i + 1),
            label: if c.name.is_empty() { format!("CCU CAM {}", i + 1) } else { format!("CCU {}", c.name) },
            kind: "camera-control".into(),
            on: !c.link.visca.is_empty() || !c.link.cc.is_empty(),
            endpoints: vec![format!("/api/ccu#cam{}", i + 1)],
            extra: serde_json::json!({"visca": c.link.visca, "cc": c.link.cc, "cc_channel": c.link.cc_channel, "fault": e.faults[i]}),
            ..Default::default()
        })
        .collect()
}
