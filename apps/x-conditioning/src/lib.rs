// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! CONDITIONING: the MXL (Media eXchange Layer) VIDEO ▸ CONDITIONING BUCKET's Tap plugin (XTM.WBSps.ca#200). It makes remote video
//! house-ready by driving two MXL media functions over HTTP (HyperText Transfer Protocol), each in its own container, never linked:
//!
//! - the mxl-color-corrector (LeeO86, MIT): X725 FRAME SYNC 1-2 and X726 COLOUR CORRECT 1-2, each one of its channels;
//! - the mxl-frame-rate-converter (LeeO86, MIT): X727 FRAME RATE.
//!
//! Control only: no picture comes through the Tap. The functions keep their own. SCALER 1-2 (scaler.rs) is the Tap's
//! own video function: a GStreamer child program that the Tap starts, at /api/conditioning/scaler. DYNAMIC RANGE 1-2
//! (dynamic.rs) is another, the Tap's own converter process, at /api/conditioning/dynamic_range.
//!
//! API (Application Programming Interface):
//! - GET  /api/conditioning: types::CondState (the settings, what each function last said, the faults)
//! - POST /api/conditioning: types::CondPost. The reply is the new GET reply.
//!
//! Two threads: the sender (a POST wakes it; it sends the latest settings) and the poll (every 2 s: the corrector's
//! channels and status, the converter's status; 300 milliseconds timeouts). Files: model.rs, types.rs, engine.rs, http.rs, conversion.rs,
//! crop.rs, dynamic_range.rs, pipeline.rs, scaler.rs, dynamic.rs, converter.rs, tables.rs, plugin.rs. The settings are saved in conditioning.json beside the Tap log.

#[cfg(test)]
mod api_tests;
#[cfg(test)]
mod real_tests;
pub mod apply;
pub mod conversion;
pub mod converter;
pub mod crop;
pub mod dynamic;
pub mod dynamic_range;
pub mod engine;
pub mod http;
pub mod model;
pub mod pipeline;
mod plugin;
pub mod scaler;
pub mod scan;
pub mod tables;
pub mod types;
pub use plugin::plug;

/// The programs of this plugin that run apart from the Tap: the dynamic range converter and the scan converter. None
/// for other arguments.
pub fn subcommand(arguments: &[String]) -> Option<i32> {
    match arguments.first()?.as_str() {
        "--convert-dynamic-range" => Some(converter::run(&arguments[1..])),
        "--convert-scan" => Some(scan::run(&arguments[1..])),
        _ => None,
    }
}

use engine::{Engine, Live};
use serde_json::Value;
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

/// The one shared engine; it loads conditioning.json on the first call.
fn state() -> &'static Mutex<Engine> {
    static ENGINE: OnceLock<Mutex<Engine>> = OnceLock::new();
    ENGINE.get_or_init(|| Mutex::new(Engine::new(load())))
}
/// Locks the engine; a poisoned lock still gives it.
fn lock() -> MutexGuard<'static, Engine> {
    state().lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}
/// Wakes the sender after a POST.
fn wake() -> &'static Condvar {
    static WAKE: OnceLock<Condvar> = OnceLock::new();
    WAKE.get_or_init(Condvar::new)
}

/// conditioning.json, beside the Tap log.
fn save_path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("conditioning.json")
}
/// Reads conditioning.json; a missing or bad file gives the defaults.
fn load() -> model::Settings {
    let Some(top) = std::fs::read_to_string(save_path()).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()) else { return Default::default() };
    let mut base = serde_json::to_value(model::Settings::default()).unwrap_or(Value::Null);
    overlay(&mut base, top);
    serde_json::from_value(base).unwrap_or_default()
}
/// Writes conditioning.json; a write error is ignored.
fn save(settings: &model::Settings) {
    if let Ok(text) = serde_json::to_string(settings) {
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

/// Gives GET /api/conditioning. It never acts (the poll thread reads the functions, not this).
pub fn status() -> Value {
    serde_json::to_value(lock().reply()).unwrap_or(Value::Null)
}

/// Applies POST /api/conditioning, saves, wakes the sender, gives the new GET reply.
pub fn post(body: &Value) -> Result<Value, String> {
    let (body, unit) = types::parse(body)?;
    let restart = {
        let mut engine = lock();
        engine.apply(&body, unit);
        save(&engine.settings);
        match body.apply {
            Some(true) => {
                let program = apply::program().ok_or("APPLY: the installer gave no program (WBS_CONDITIONING_APPLY)")?;
                Some((program, engine.start_apply()?))
            }
            _ => None,
        }
    };
    if let Some((program, jobs)) = restart {
        wbs_plugin::spawn_named("cond-apply", move || {
            for job in &jobs {
                let result = apply::run(&program, job);
                wbs_log::information("conditioning", &format!("APPLY {}: {}", job.function, result.as_ref().err().map_or("done", String::as_str)));
                lock().applied(job, result);
            }
            lock().applying = false;
        });
    }
    wake().notify_all();
    Ok(status())
}

/// Sends what is pending, once, and notes each result. Why: the sender loops on it; a test calls it to flush.
pub fn send_pending() {
    let sends = lock().take_sends();
    for request in sends {
        let result = http::send(request.method, &request.url, Some(&request.body));
        if let Err(error) = &result {
            wbs_log::information("conditioning", &format!("{} {}: {error}", request.method, request.url));
        }
        lock().sent(&request, &result);
    }
}

/// Reads both functions once (300 milliseconds each at most). Why: the poll thread calls it; GET never does.
pub fn poll_once() {
    let (corrector_base, converter_base) = {
        let engine = lock();
        (engine.settings.links.cc.clone(), engine.settings.links.frame_rate_converter.clone())
    };
    let get = |base: &str, path: &str| -> Option<Value> {
        if base.trim().is_empty() {
            return None;
        }
        let agent = ureq::AgentBuilder::new().timeout(Duration::from_millis(300)).build();
        serde_json::from_str(&agent.get(&http::join(base, path)).call().ok()?.into_string().ok()?).ok()
    };
    let corrector_live = get(&corrector_base, "/api/v1/channels").map(|channels| {
        let simd = get(&corrector_base, "/api/v1/status").and_then(|status| status.pointer("/simd/level").and_then(Value::as_str).map(String::from)).unwrap_or_default();
        (engine::channels_of(&channels), simd)
    });
    let converter_live = get(&converter_base, "/api/v1/status").map(|answer| engine::frame_rate_converter_of(&answer));
    let corrector_start = corrector_live.as_ref().and_then(|_| get(&corrector_base, "/api/v1/config")).and_then(|answer| engine::corrector_start_of(&answer));
    let mut engine = lock();
    engine.polled(Live { cc: corrector_live, frame_rate_converter: converter_live, corrector_start });
    if !engine.dirty.is_empty() {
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
            let guard = lock();
            let _woken = wake().wait_while(guard, |guard| guard.dirty.is_empty() && guard.frame_rate_converter_keys.is_empty()).unwrap_or_else(|poisoned| poisoned.into_inner());
        }
        send_pending();
        std::thread::sleep(Duration::from_millis(50));
    });
    wbs_plugin::spawn_named("cond-poll", || loop {
        poll_once();
        std::thread::sleep(Duration::from_secs(2));
    });
}

/// Gives the nine units as devices. Why: GET /api/plugins, NMOS (Networked Media Open Specifications) and BCP-008 list each and whether its function answers.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let reply_value = lock().reply();
    let mut devices = Vec::new();
    for (index, frame_sync) in reply_value.frame_syncs.iter().enumerate() {
        devices.push(wbs_plugin::Device {
            id: format!("fs{}", index + 1),
            label: format!("X725 FRAME SYNC {}", index + 1),
            kind: "frame-sync".into(),
            on: reply_value.cc_up && !frame_sync.unit.bypass,
            endpoints: vec![format!("/api/conditioning#fs{}", index + 1)],
            extra: serde_json::json!({"cc_channel": frame_sync.unit.cc_channel, "fault": frame_sync.fault}),
            ..Default::default()
        });
    }
    for (index, colour_correct) in reply_value.cc.iter().enumerate() {
        devices.push(wbs_plugin::Device {
            id: format!("cc{}", index + 1),
            label: format!("X726 COLOUR CORRECT {}", index + 1),
            kind: "colour-corrector".into(),
            on: reply_value.cc_up && !colour_correct.unit.bypass,
            endpoints: vec![format!("/api/conditioning#cc{}", index + 1)],
            extra: serde_json::json!({"cc_channel": colour_correct.unit.cc_channel, "fault": colour_correct.fault}),
            ..Default::default()
        });
    }
    devices.push(wbs_plugin::Device {
        id: "frc".into(),
        label: "X727 FRAME RATE".into(),
        kind: "frame-rate-converter".into(),
        on: reply_value.frame_rate_converter_up,
        endpoints: vec!["/api/conditioning#frc".into()],
        extra: serde_json::json!({"rate": reply_value.frame_rate_converter.unit.rate, "mode": reply_value.frame_rate_converter.unit.mode, "restart": reply_value.frame_rate_converter.restart, "fault": reply_value.frame_rate_converter.fault}),
        ..Default::default()
    });
    let scaler = scaler::status();
    for (position, unit) in scaler["units"].as_array().into_iter().flatten().enumerate() {
        devices.push(wbs_plugin::Device {
            id: format!("sc{}", position + 1),
            label: format!("X728 SCALER {}", position + 1),
            kind: "scaler".into(),
            on: unit["running"] == true,
            endpoints: vec![format!("/api/conditioning/scaler#sc{}", position + 1)],
            extra: serde_json::json!({"ratio": unit["ratio"], "raster": unit["raster"], "rate": unit["rate"], "fault": unit["fault"]}),
            ..Default::default()
        });
    }
    let dynamic_range = dynamic::status();
    for (position, unit) in dynamic_range["units"].as_array().into_iter().flatten().enumerate() {
        devices.push(wbs_plugin::Device {
            id: format!("dr{}", position + 1),
            label: format!("X729 DYNAMIC RANGE {}", position + 1),
            kind: "dynamic-range-converter".into(),
            on: unit["running"] == true,
            endpoints: vec![format!("/api/conditioning/dynamic_range#dr{}", position + 1)],
            extra: serde_json::json!({"direction": unit["direction"], "table": unit["table"], "warning": unit["warning"], "fault": unit["fault"]}),
            ..Default::default()
        });
    }
    devices
}
