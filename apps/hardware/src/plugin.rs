// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The hardware grid plugs in /api/hw and offers its links to the patchbay.

use serde_json::{json, Value};
use wbs_common::state_lock;
use wbs_plugin::reply::loads;
use wbs_plugin::{json_reply, services, Plugin, Reply, RouteResult};
use wbs_pyshim as py;

struct Hardware;

impl Plugin for Hardware {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "hardware"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/hw" => Some(Ok(json_reply(&crate::status()))),
            // The system volume (the keyboard's volume keys): the XTM-4 MONITOR knob
            "/api/system_volume" => Some(Ok(json_reply(&crate::system_volume()))),
            _ => None,
        }
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        if path == "/api/system_volume" {
            // {"percent": 0-100}
            return Some(loads(body).map(|data| {
                let p = data.get("percent").and_then(|v| v.as_f64()).unwrap_or(f64::NAN);
                match crate::set_system_volume(p) {
                    Ok(v) => json_reply(&v),
                    Err(e) => Reply::Json(400, py::dumps(&json!({"error": e})).into_bytes()),
                }
            }));
        }
        if path != "/api/hw" {
            return None;
        }
        // Crosspoint: {"source": "...", "sink": "...", "on": true|false}
        Some(loads(body).map(|data| {
            let g = |k: &str| data.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
            let on = data.get("on").map(py::truthy).unwrap_or(true);
            let out = {
                let _g = state_lock();
                crate::set(&g("source"), &g("sink"), on)
            };
            match out {
                Ok(v) => json_reply(&v),
                Err(e) => Reply::Json(400, py::dumps(&json!({"error": e})).into_bytes()),
            }
        }))
    }
}

impl services::Hardware for Hardware {
    fn set(&self, source: &str, sink: &str, on: bool) -> Result<Value, String> {
        crate::set(source, sink, on)
    }
    fn has_link_from(&self, source: &str) -> bool {
        let mods = wbs_common::pactl::run_cmd(&["pactl", "list", "short", "modules"]).1;
        // an output's M475A listening to the bus counts too (it carries what the link would)
        crate::loopbacks(&mods).iter().any(|(_, src, ..)| src == source)
            || source.strip_suffix(".monitor").is_some_and(|b| services::headphones().feeds_from(b))
    }
    fn loopbacks(&self, mods: &str) -> Vec<(String, String, String, bool)> {
        crate::loopbacks(mods)
    }
}

/// Plug the hardware grid into the host.
pub fn plug() {
    wbs_plugin::register(&Hardware);
    services::provide_hardware(Box::new(Hardware));
}
