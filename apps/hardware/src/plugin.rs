// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the hardware grid to the Tap host: /api/hw, /api/system_volume and the hardware service
//! (the links, for the patchbay).
//!
//! Why a separate file: the host contract (wbs_plugin) is one job, apart from the grid. The host calls `plug` when it
//! starts.

use serde_json::{json, Value};
use wbs_common::state_lock;
use wbs_plugin::reply::loads;
use wbs_plugin::{json_reply, services, Plugin, Reply, RouteResult};
use wbs_pyshim as py;

/// The hardware grid as a host plugin. Why: the host registers one value for each plugin.
struct Hardware;

impl Plugin for Hardware {
    wbs_plugin::endpoints!();
    /// Gives the plugin name. Why: the host lists and logs the plugin by this name.
    fn name(&self) -> &'static str {
        "hardware"
    }
    /// Gives the Tap rows and the sound cards. Why: GET /api/plugins lists them.
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }
    /// Answers GET /api/hw and GET /api/system_volume. Why: the grid and the MONITOR knob read them.
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/hw" => Some(Ok(json_reply(&crate::status()))),
            // The system volume (the volume keys of the keyboard): the MONITOR knob of the XTM-4.
            "/api/system_volume" => Some(Ok(json_reply(&crate::system_volume()))),
            _ => None,
        }
    }
    /// Answers POST /api/system_volume and POST /api/hw (a crosspoint). A bad request gives 400.
    /// Why: the MONITOR knob and the grid set them.
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        if path == "/api/system_volume" {
            // {"percent": 0-100}
            return Some(loads(body).map(|data| {
                let percent = data.get("percent").and_then(|value| value.as_f64()).unwrap_or(f64::NAN);
                match crate::set_system_volume(percent) {
                    Ok(value) => json_reply(&value),
                    Err(error) => Reply::Json(400, py::dumps(&json!({"error": error})).into_bytes()),
                }
            }));
        }
        if path != "/api/hw" {
            return None;
        }
        // A crosspoint: {"source": "...", "sink": "...", "on": true|false}.
        Some(loads(body).map(|data| {
            let text_field = |key: &str| data.get(key).and_then(|value| value.as_str()).unwrap_or("").to_string();
            let on = data.get("on").map(py::truthy).unwrap_or(true);
            let outcome = {
                let _state_guard = state_lock();
                crate::set(&text_field("source"), &text_field("sink"), on)
            };
            match outcome {
                Ok(value) => json_reply(&value),
                Err(error) => Reply::Json(400, py::dumps(&json!({"error": error})).into_bytes()),
            }
        }))
    }
}

impl services::Hardware for Hardware {
    /// Makes or breaks a crosspoint. Why: at start, the patchbay links hardware 1 (wbs_hw1) to the speakers through this service.
    fn set(&self, source: &str, sink: &str, on: bool) -> Result<Value, String> {
        crate::set(source, sink, on)
    }
    /// Tells if a source has a link to hardware. Why: the patchbay links hardware 1 to the speakers only when hardware 1 has no link.
    fn has_link_from(&self, source: &str) -> bool {
        let module_list = wbs_common::pactl::run_cmd(&["pactl", "list", "short", "modules"]).1;
        // An M475A of an output that listens to the bus also counts (it carries the same audio as the link).
        crate::loopbacks(&module_list).iter().any(|(_, loopback_source, ..)| loopback_source == source)
            || source.strip_suffix(".monitor").is_some_and(|bus| services::headphones().feeds_from(bus))
    }
    /// Parses the loopbacks. Why: the headphones module (M475A) reads the links with the same parse.
    fn loopbacks(&self, module_list: &str) -> Vec<(String, String, String, bool)> {
        crate::loopbacks(module_list)
    }
}

/// Plugs the hardware grid into the host and offers the hardware service. Why: the host calls each crate's `plug`
/// when it starts.
pub fn plug() {
    wbs_plugin::register(&Hardware);
    services::provide_hardware(Box::new(Hardware));
}
