// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! X751 ISO RECORD: the plugin `x-iso`, route /api/x-iso.
//!
//! The replay records each camera (an ISO: the clean feed of one source) into its ring on the TAI timeline. This
//! module is its REC key per camera, STOP ALL / REC ALL, and the DISK LEFT readout (SPOG iso-recorder: ch<N>_record,
//! RECORD ALL, the disk bar).
//!
//!   REC n      the camera's CAM<n>_RECORD setting, set through the replay's config import (only `version` and the
//!              one changed key are sent). It applies at the replay's next start (RESTART lamp). The red lamp is lit
//!              while its frames arrive (the status's `recording`).
//!   DISK LEFT  minutes: free bytes ÷ the bytes it writes each second now.
//!
//! OBS as an ISO destination is the ENCODE bucket's X757 RECORD DESTINATION (one plugin per far program).

use crate::cmd;
use crate::replay::{camera_labels, link};
use crate::state;
use crate::types::{IsoCam, IsoPost, IsoState};
use crate::CAMERAS;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::sync::Mutex;
use wbs_plugin::reply::{json_error, loads};
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The plugin of the X751.
struct IsoPlugin;

/// The REC settings asked of the replay, by camera number. Why: they apply at its next start (see `record`).
static WANTED: Mutex<BTreeMap<u32, bool>> = Mutex::new(BTreeMap::new());

/// Locks the asked REC settings; a poisoned lock still gives them.
fn lock_wanted() -> std::sync::MutexGuard<'static, BTreeMap<u32, bool>> {
    WANTED.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
/// Forgets the asked REC settings. Why: each test starts clean.
pub fn forget_wanted() {
    lock_wanted().clear();
}

impl Plugin for IsoPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "x-iso"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        let s = status();
        vec![wbs_plugin::Device {
            id: "x751".into(),
            label: "X751 ISO RECORD".into(),
            kind: "iso-recorder".into(),
            on: s.cameras.iter().any(|c| c.recording),
            endpoints: vec!["/api/x-iso".into()],
            extra: json!({"cameras": s.cameras.len(), "disk_left_min": s.disk_left_min}),
            ..Default::default()
        }]
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/x-iso").then(|| Ok(json_reply(&serde_json::to_value(status()).unwrap_or(Value::Null))))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/x-iso").then(|| {
            Ok(match loads(body).and_then(|v| post(&v)) {
                Ok(s) => json_reply(&serde_json::to_value(s).unwrap_or(Value::Null)),
                Err(e) => json_error(400, &e),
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
            // `record` is the setting the running replay has; a REC press shows from the next start.
            let running = camera["record"].as_bool().unwrap_or(true);
            let record = wanted.get(&number).copied().unwrap_or(running);
            restart_required |= answer.is_ok() && record != running;
            IsoCam {
                n: number,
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
        disk_left_min: disk_left_min(free, rate),
        restart_required,
    }
}

/// Gives the bytes each second the replay writes now, from its Prometheus text.
pub fn write_rate(metrics: &str) -> Option<f64> {
    metrics.lines().find_map(|line| line.strip_prefix("mxl_replay_write_bytes_per_second ")?.trim().parse().ok())
}

/// Gives the minutes left on the disk at the rate written now (-1 when either is unknown or nothing writes).
pub fn disk_left_min(free: Option<f64>, rate: Option<f64>) -> f64 {
    match (free, rate) {
        (Some(f), Some(r)) if r > 0.0 && f >= 0.0 => (f / r / 60.0 * 10.0).round() / 10.0,
        _ => -1.0,
    }
}

/// Applies POST /api/x-iso: REC of one camera, STOP ALL, REC ALL.
pub fn post(v: &Value) -> Result<IsoState, String> {
    let b: IsoPost = serde_json::from_value(v.clone()).map_err(|e| format!("body: {e}"))?;
    let mut set: Vec<(u32, bool)> = Vec::new();
    match (b.cam, b.record) {
        (Some(c), Some(on)) if c >= 1 && c as usize <= CAMERAS => set.push((c, on)),
        (Some(_), Some(_)) => return Err(format!("cam: 1 … {CAMERAS}")),
        (Some(_), None) | (None, Some(_)) => return Err("cam and record go together".into()),
        _ => {}
    }
    let count = status().cameras.len() as u32;
    if b.stop == Some(true) {
        set.extend((1..=count).map(|c| (c, false)));
    }
    if b.all == Some(true) {
        set.extend((1..=count).map(|c| (c, true)));
    }
    if !set.is_empty() {
        record(&set)?;
    }
    Ok(status())
}

/// Sets CAM<n>_RECORD for each (number, on) through one config import: `version` and those keys alone, as the
/// words "true" / "false" (the replay refuses a setting that is not a string).
///
/// Why only the changed keys: the whole document would import the clips and playlists again. The replay (1.9) saves
/// the key and applies it at its next start, though it answers `restart_required: false`: so the module keeps what
/// was asked and lights RESTART while the running setting differs.
fn record(set: &[(u32, bool)]) -> Result<(), String> {
    let document = cmd::config_export()?;
    let settings: Map<String, Value> = set.iter().map(|(number, on)| (format!("CAM{number}_RECORD"), json!(on.to_string()))).collect();
    cmd::config_import(&json!({"version": document["version"].clone(), "settings": settings}))?;
    lock_wanted().extend(set.iter().copied());
    wbs_log::info("x-iso", &format!("REC {} (from the next start of the replay)", set.iter().map(|(number, on)| format!("CAM {number} {}", if *on { "ON" } else { "OFF" })).collect::<Vec<_>>().join(", ")));
    Ok(())
}

/// Gives the parameters of the X751: REC per camera (bool: IS-07 tally), STOP ALL, DISK LEFT (read only).
pub fn params() -> Vec<wbs_plugin::params::Param> {
    use wbs_plugin::params::Param;
    let m = "x-iso";
    let r = "/api/x-iso";
    let mut v: Vec<Param> = (1..=CAMERAS)
        .map(|n| {
            Param::boolean(m, format!("x-iso/cam/{n}/record"), format!("X751 ISO · CAM {n} REC"))
                .read(r, format!("/cameras/{}/record", n - 1))
                .write(r, format!(r#"{{"cam": {n}, "record": $v}}"#))
        })
        .collect();
    v.push(Param::action(m, "x-iso/stop", "X751 ISO · STOP ALL").write(r, r#"{"stop": true}"#));
    v.push(Param::action(m, "x-iso/all", "X751 ISO · REC ALL").write(r, r#"{"all": true}"#));
    v.push(Param::number(m, "x-iso/disk_left", "X751 ISO · DISK LEFT", -1.0, 1e7, "min", 0.1).read(r, "/disk_left_min"));
    v
}
