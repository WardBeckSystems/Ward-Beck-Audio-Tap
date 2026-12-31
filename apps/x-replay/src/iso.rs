// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! X751 `ISO` RECORD (isolated camera recording): the plugin `x-iso`, route /api/x-iso.
//!
//! The replay records each camera (an `ISO`: the clean feed of one source) into its ring on the TAI (International Atomic Time) timeline. This
//! module is its `REC` key per camera, STOP ALL / `REC ALL`, and the DISK LEFT readout (SPOG (Like.audio SPOG) iso-recorder: `ch<N>_record`,
//! RECORD ALL, the disk bar).
//!
//!   `REC` n      the camera's CAM<n>_RECORD setting, set through the replay's configuration import (only `version` and the
//!              one changed key are sent). It applies at the replay's next start (RESTART lamp). The red lamp is lit
//!              while its frames arrive (the status's `recording`).
//!   DISK LEFT  minutes: free bytes ÷ the bytes it writes each second now.
//!
//! OBS (Open Broadcaster Software) as an `ISO` destination is the ENCODE bucket's X757 RECORD DESTINATION (one plugin per far program).

use crate::commands;
use crate::replay::{camera_labels, link};
use crate::state;
use crate::types::{IsoCamera, IsoPost, IsoState};
use crate::CAMERAS;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::sync::Mutex;
use wbs_plugin::reply::{json_error, loads};
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The plugin of the X751.
struct IsoPlugin;

/// The `REC` settings asked of the replay, by camera number. Why: they apply at its next start (see `record`).
static WANTED: Mutex<BTreeMap<u32, bool>> = Mutex::new(BTreeMap::new());

/// Locks the asked `REC` settings; a poisoned lock still gives them.
fn lock_wanted() -> std::sync::MutexGuard<'static, BTreeMap<u32, bool>> {
    WANTED.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
/// Forgets the asked `REC` settings. Why: each test starts clean.
pub fn forget_wanted() {
    lock_wanted().clear();
}

impl Plugin for IsoPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "x-iso"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        let state = status();
        vec![wbs_plugin::Device {
            id: "x751".into(),
            label: "X751 ISO RECORD".into(),
            kind: "iso-recorder".into(),
            on: state.cameras.iter().any(|camera| camera.recording),
            endpoints: vec!["/api/x-iso".into()],
            extra: json!({"cameras": state.cameras.len(), "disk_left_min": state.disk_left_minutes}),
            ..Default::default()
        }]
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/x-iso").then(|| Ok(json_reply(&serde_json::to_value(status()).unwrap_or(Value::Null))))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/x-iso").then(|| {
            Ok(match loads(body).and_then(|value| post(&value)) {
                Ok(state) => json_reply(&serde_json::to_value(state).unwrap_or(Value::Null)),
                Err(error) => json_error(400, &error),
            })
        })
    }
}

/// Registers the plugin and its parameters.
pub fn plug() {
    wbs_plugin::register(&IsoPlugin);
    wbs_plugin::params::declare(params());
}

/// Gives GET /api/x-iso from the replay's status and its `/metrics` (the write rate is only there).
pub fn status() -> IsoState {
    let answer = state::status();
    let document = answer.as_ref().ok().cloned().unwrap_or(Value::Null);
    let labels = camera_labels(&document);
    let listed = crate::http::list(&document, "cameras");
    let wanted = lock_wanted().clone();
    let mut restart_required = false;
    let cameras = labels
        .iter()
        .enumerate()
        .map(|(place, label)| {
            let number = place as u32 + 1;
            let camera = listed.get(place).cloned().unwrap_or(Value::Null);
            // `record` is the setting the running replay has; a `REC` press shows from the next start.
            let running = camera["record"].as_bool().unwrap_or(true);
            let record = wanted.get(&number).copied().unwrap_or(running);
            restart_required |= answer.is_ok() && record != running;
            IsoCamera {
                number,
                label: label.clone(),
                record,
                recording: camera["recording"].as_bool().unwrap_or(false),
                write_error: camera["write_error"].as_str().unwrap_or("").to_string(),
            }
        })
        .collect();
    let free = document["free_bytes"].as_f64();
    let rate = answer.as_ref().ok().and_then(|_| write_rate(&state::metrics().unwrap_or_default()));
    IsoState {
        link: link(&answer),
        cameras,
        disk_free_bytes: free.unwrap_or(-1.0),
        disk_left_minutes: disk_left_minutes(free, rate),
        restart_required,
    }
}

/// Gives the bytes each second the replay writes now, from its Prometheus text.
pub fn write_rate(metrics: &str) -> Option<f64> {
    metrics.lines().find_map(|line| line.strip_prefix("mxl_replay_write_bytes_per_second ")?.trim().parse().ok())
}

/// Gives the minutes left on the disk at the rate written now (-1 when either is unknown or nothing writes).
pub fn disk_left_minutes(free: Option<f64>, rate: Option<f64>) -> f64 {
    match (free, rate) {
        (Some(free_bytes), Some(bytes_each_second)) if bytes_each_second > 0.0 && free_bytes >= 0.0 => (free_bytes / bytes_each_second / 60.0 * 10.0).round() / 10.0,
        _ => -1.0,
    }
}

/// Applies POST /api/x-iso: `REC` of one camera, STOP ALL, `REC ALL`.
pub fn post(value: &Value) -> Result<IsoState, String> {
    let body: IsoPost = serde_json::from_value(value.clone()).map_err(|error| format!("body: {error}"))?;
    let mut set: Vec<(u32, bool)> = Vec::new();
    match (body.camera, body.record) {
        (Some(camera), Some(on)) if camera >= 1 && camera as usize <= CAMERAS => set.push((camera, on)),
        (Some(_), Some(_)) => return Err(format!("cam: 1 … {CAMERAS}")),
        (Some(_), None) | (None, Some(_)) => return Err("cam and record go together".into()),
        _ => {}
    }
    let count = status().cameras.len() as u32;
    if body.stop == Some(true) {
        set.extend((1..=count).map(|camera| (camera, false)));
    }
    if body.all == Some(true) {
        set.extend((1..=count).map(|camera| (camera, true)));
    }
    if !set.is_empty() {
        record(&set)?;
    }
    Ok(status())
}

/// Sets CAM<n>_RECORD for each (number, on) through one configuration import: `version` and those keys alone, as the
/// words "true" / "false" (the replay refuses a setting that is not a string).
///
/// Why only the changed keys: the whole document would import the clips and playlists again. The replay (1.9) saves
/// the key and applies it at its next start, though it answers `restart_required: false`: so the module keeps what
/// was asked and lights RESTART while the running setting differs.
fn record(set: &[(u32, bool)]) -> Result<(), String> {
    let document = commands::configuration_export()?;
    let settings: Map<String, Value> = set.iter().map(|(number, on)| (format!("CAM{number}_RECORD"), json!(on.to_string()))).collect();
    commands::configuration_import(&json!({"version": document["version"].clone(), "settings": settings}))?;
    lock_wanted().extend(set.iter().copied());
    wbs_log::information("x-iso", &format!("REC {} (from the next start of the replay)", set.iter().map(|(number, on)| format!("CAM {number} {}", if *on { "ON" } else { "OFF" })).collect::<Vec<_>>().join(", ")));
    Ok(())
}

/// Gives the parameters of the X751: `REC` per camera (boolean: IS-07 tally), STOP ALL, DISK LEFT (read only).
pub fn params() -> Vec<wbs_plugin::params::Parameter> {
    use wbs_plugin::params::Parameter;
    let module = "x-iso";
    let route = "/api/x-iso";
    let mut parameters: Vec<Parameter> = (1..=CAMERAS)
        .map(|number| {
            Parameter::boolean(module, format!("x-iso/cam/{number}/record"), format!("X751 ISO · CAM {number} REC"))
                .read(route, format!("/cameras/{}/record", number - 1))
                .write(route, format!(r#"{{"cam": {number}, "record": $v}}"#))
        })
        .collect();
    parameters.push(Parameter::action(module, "x-iso/stop", "X751 ISO · STOP ALL").write(route, r#"{"stop": true}"#));
    parameters.push(Parameter::action(module, "x-iso/all", "X751 ISO · REC ALL").write(route, r#"{"all": true}"#));
    parameters.push(Parameter::number(module, "x-iso/disk_left", "X751 ISO · DISK LEFT", -1.0, 1e7, "min", 0.1).read(route, "/disk_left_min"));
    parameters
}
