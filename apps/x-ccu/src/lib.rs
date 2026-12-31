// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! CCU (Camera Control Unit): the MXL (Media eXchange Layer) VIDEO ▸ CCU BUCKET's Tap plugin. It paints eight cameras (XTM.WBSps.ca#194).
//!
//! Why: the RCP (Remote Control Panel) side of SPOG's (Like.audio SPOG) camera-control (iris, master black, master gain, gamma, shutter, R G B gain and black,
//! auto white balance, bars), driven from the console. Control only: no picture comes through the Tap.
//!
//! Each shading value goes to the camera's head over VISCA (Video System Control Architecture) where the camera has that control, else onto the camera's
//! MXL flow through the mxl-color-corrector (LeeO86, MIT; its own container, HTTP (HyperText Transfer Protocol) only, never linked), else it is held
//! until a link takes it (route.rs has the table). The face's four modules per RCP are X720 CCU MASTER, X721 RED GAIN,
//! X722 RED BLACK and X723 CCU FUNCTIONS; two RCPs (A, B) each pick a camera.
//!
//! API (Application Programming Interface):
//! - GET  /api/ccu: {rcps: [{id, cam}], cams: [{n, name, paint, link, scenes, via, fault}]} (types.rs)
//! - POST /api/ccu: see types::CcuPost. The reply is the new GET reply.
//!
//! Files: model.rs (the state), route.rs (where a control goes), visca.rs (the camera commands), head.rs (what each camera model takes), http.rs (the
//! corrector's client), engine.rs (POST → state → plans), types.rs (the typed reply and body), plugin.rs (the host).
//! The state is saved in ccu.json beside the Tap log.

#[cfg(test)]
mod api_tests;
pub mod engine;
pub mod head;
pub mod http;
pub mod model;
mod model_share;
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
    static ENGINE: OnceLock<Mutex<Engine>> = OnceLock::new();
    ENGINE.get_or_init(|| Mutex::new(Engine::new(load())))
}
/// Locks the engine; a poisoned lock still gives it. Why: a panic in one thread must not stop the CCU.
fn lock() -> MutexGuard<'static, Engine> {
    state().lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}
/// Wakes the sender. Why: a POST leaves work; the worker sends it without a poll loop.
fn wake() -> &'static Condvar {
    static WAKE: OnceLock<Condvar> = OnceLock::new();
    WAKE.get_or_init(Condvar::new)
}

/// Gives the path of ccu.json: beside the Tap log. Why: each Tap setting file is in the log's folder.
fn save_path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("ccu.json")
}
/// Reads ccu.json; a missing or bad file gives the defaults. Why: the paint, links and scenes stay over a restart.
fn load() -> model::Ccu {
    let Some(top) = std::fs::read_to_string(save_path()).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()) else { return Default::default() };
    let mut base = serde_json::to_value(model::Ccu::default()).unwrap_or(Value::Null);
    overlay(&mut base, top);
    serde_json::from_value(base).unwrap_or_default()
}
/// Writes ccu.json. A write error is ignored. Why: `load` reads it back.
fn save(ccu: &model::Ccu) {
    if let Ok(text) = serde_json::to_string(ccu) {
        let _ = std::fs::write(save_path(), text);
    }
}

/// Lays `top` over `base`: objects key by key, arrays item by item, anything else replaced.
///
/// Why: a saved file from an older build lacks the newer keys; laid over the defaults, it still loads whole (the
/// structs carry no serde defaults, so the reply's schema keeps every key required).
pub fn overlay(base: &mut Value, top: Value) {
    match (base, top) {
        (Value::Object(base_entries), Value::Object(top_entries)) => {
            for (key, value) in top_entries {
                match base_entries.get_mut(&key) {
                    Some(slot) => overlay(slot, value),
                    None => {
                        base_entries.insert(key, value);
                    }
                }
            }
        }
        (Value::Array(base_entries), Value::Array(top_entries)) => {
            for (index, value) in top_entries.into_iter().enumerate() {
                match base_entries.get_mut(index) {
                    Some(slot) => overlay(slot, value),
                    None => base_entries.push(value),
                }
            }
        }
        (base_entries, top_entries) => *base_entries = top_entries,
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
    let parsed = types::parse(body)?;
    {
        let mut engine = lock();
        engine.apply(&parsed)?;
        save(&engine.ccu);
    }
    wake().notify_all();
    if let (Some(number), Some(link)) = (parsed.cam, &parsed.link) {
        if link.model.is_some() || link.visca.is_some() {
            model_share::settle(number, link.model.is_some());
        }
    }
    Ok(status())
}

/// Sends what is pending, once. Why: the worker loops on it; a test calls it to flush.
pub fn send_pending() {
    let plans = lock().take_plans();
    for (index, link, plan) in plans {
        let result = route::send(&link, &plan);
        let mut engine = lock();
        engine.faults[index] = result.err().unwrap_or_default();
        if !engine.faults[index].is_empty() {
            wbs_log::information("ccu", &format!("CAM {}: {}", index + 1, engine.faults[index]));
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
            let guard = lock();
            let idle = |engine: &mut Engine| engine.pending.iter().all(|pending| pending.keys.is_empty() && !pending.auto_white_balance);
            let _woken = wake().wait_while(guard, |guard| idle(guard)).unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        send_pending();
        // at most ~20 sends a second: a drag's values in between are folded into the next pass
        std::thread::sleep(std::time::Duration::from_millis(50));
    });
}

/// Gives the eight cameras as devices. Why: GET /api/plugins, NMOS (Networked Media Open Specifications) and BCP-008 list each camera and where it goes.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let engine = lock();
    engine.ccu
        .cams
        .iter()
        .enumerate()
        .map(|(index, camera)| wbs_plugin::Device {
            id: format!("cam-{}", index + 1),
            label: if camera.name.is_empty() { format!("CCU CAM {}", index + 1) } else { format!("CCU {}", camera.name) },
            kind: "camera-control".into(),
            on: !camera.link.visca.is_empty() || !camera.link.cc.is_empty(),
            endpoints: vec![format!("/api/ccu#cam{}", index + 1)],
            extra: serde_json::json!({"visca": camera.link.visca, "cc": camera.link.cc, "cc_channel": camera.link.cc_channel, "fault": engine.faults[index]}),
            ..Default::default()
        })
        .collect()
}
