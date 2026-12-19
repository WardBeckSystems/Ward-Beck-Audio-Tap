// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! X751 ISO RECORD: the plugin `x-iso`, route /api/x-iso.
//!
//! The replay records each camera (an ISO: the clean feed of one source) into its ring on the TAI timeline. This
//! module is its REC key per camera, STOP ALL / REC ALL, and the DISK LEFT readout (SPOG iso-recorder: ch<N>_record,
//! RECORD ALL, the disk bar).
//!
//!   REC n      the camera's CAM<n>_RECORD setting, set through the replay's config import (only `version` and the
//!              one changed key are sent). The red lamp is lit while its frames arrive (newest under 1 s old).
//!   DISK LEFT  minutes: free bytes ÷ the bytes it writes each second now.
//!
//! OBS as an ISO destination is the ENCODE bucket's X757 RECORD DESTINATION (one plugin per far program).

use crate::cmd;
use crate::http::first;
use crate::replay::{camera_labels, link};
use crate::state;
use crate::types::{IsoCam, IsoPost, IsoState};
use crate::CAMERAS;
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use wbs_plugin::reply::{json_error, loads};
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The plugin of the X751.
struct IsoPlugin;

/// The last import asked for a restart of the replay. Why: the face lights RESTART until it reads a fresh change.
static RESTART: AtomicBool = AtomicBool::new(false);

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

/// Gives GET /api/x-iso from the replay's status.
pub fn status() -> IsoState {
    let r = state::status();
    let st = r.as_ref().ok().cloned().unwrap_or(Value::Null);
    let labels = camera_labels(&st);
    let raw = crate::http::list(&st, "cameras");
    let cameras = labels
        .iter()
        .enumerate()
        .map(|(i, label)| {
            let c = raw.get(i).cloned().unwrap_or(Value::Null);
            let age = first(&c, &["/last_frame_age_s"]).and_then(|v| v.as_f64());
            IsoCam {
                n: i as u32 + 1,
                label: label.clone(),
                record: first(&c, &["/record", "/record_enabled", "/recording"]).is_none_or(truthy),
                recording: r.is_ok() && age.is_some_and(|a| a < 1.0),
                write_error: first(&c, &["/write_error"]).and_then(|v| v.as_str()).unwrap_or("").to_string(),
            }
        })
        .collect();
    let free = first(&st, &["/storage/free_bytes", "/storage_free_bytes", "/free_bytes", "/storage/free"]).and_then(|v| v.as_f64());
    let rate = first(&st, &["/storage/write_bytes_per_second", "/write_bytes_per_second", "/storage/write_bps"]).and_then(|v| v.as_f64());
    IsoState {
        link: link(&r),
        cameras,
        disk_free_bytes: free.unwrap_or(-1.0),
        disk_left_min: disk_left_min(free, rate),
        restart_required: RESTART.load(Ordering::Relaxed),
    }
}

/// Gives the minutes left on the disk at the rate written now (-1 when either is unknown or nothing writes).
pub fn disk_left_min(free: Option<f64>, rate: Option<f64>) -> f64 {
    match (free, rate) {
        (Some(f), Some(r)) if r > 0.0 && f >= 0.0 => (f / r / 60.0 * 10.0).round() / 10.0,
        _ => -1.0,
    }
}

/// A setting's value as true / false (true, "true", 1, "1", "on").
fn truthy(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().unwrap_or(0.0) != 0.0,
        Value::String(s) => matches!(s.to_ascii_lowercase().as_str(), "true" | "1" | "on" | "yes"),
        _ => false,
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

/// Sets CAM<n>_RECORD for each (n, on) through one config import: `version` and those keys alone, each in the type
/// the export gives it (a word "true" / "false" when the export has words).
///
/// Why only the changed keys: the whole document would import the clips and playlists again.
fn record(set: &[(u32, bool)]) -> Result<(), String> {
    let doc = cmd::config_export()?;
    let mut settings = Map::new();
    for (n, on) in set {
        let key = format!("CAM{n}_RECORD");
        let v = match doc["settings"].get(&key) {
            Some(Value::String(_)) => json!(if *on { "true" } else { "false" }),
            _ => json!(on),
        };
        settings.insert(key, v);
    }
    let answer = cmd::config_import(&json!({"version": doc["version"].clone(), "settings": settings}))?;
    RESTART.store(answer["restart_required"].as_bool().unwrap_or(false), Ordering::Relaxed);
    wbs_log::info("x-iso", &format!("REC {}", set.iter().map(|(n, on)| format!("CAM {n} {}", if *on { "ON" } else { "OFF" })).collect::<Vec<_>>().join(", ")));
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
