// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The CBC (Canadian Broadcasting Corporation) / Radio-Canada MXL (Media eXchange Layer) test set: the state of the generator, its devices and its poll. This is the port of
//! the test-set proxy in ward-beck-audio-tab.py.
//!
//! The CBC/Radio-Canada MXL hands-on stack runs from docker-compose.mxl-demo.yml. The site can reach only this
//! daemon (:8467, CORS (Cross-Origin Resource Sharing) and Private Network Access). Thus the Tap polls each CBC service
//! and gives its JSON (JavaScript Object Notation) API (Application Programming Interface) through
//! /api/cbc/svc/<name>/<path>.
//!
//! GET /CBC (or /cbc) gives the test set in one page (web/cbc.html, built in). The page shows the run state with
//! START and STOP, the patterns, the output level, the flow IDs, and each service in a tab. GET /api/cbc lists the
//! endpoints.
//!
//! User request: a test set for the CBC MXL stack in the Tap (port of the Python Tap).
//!
//! Files:
//! - lib.rs: the services, the generator state, the devices and the poll (this file).
//! - http.rs: the HTTP (HyperText Transfer Protocol) client and the call to a service API.
//! - stack.rs: POWER of the docker stack.
//! - domain.rs: the MXL domain and the clip that the stack needs.
//! - supervise.rs: the watch of the stack in the lab profile.
//! - plugin.rs: the host plugin and the routes.

// The host plugin: the routes, the services and the start (plugin.rs).
pub mod plugin;
pub mod stack;
mod domain;
mod supervise;
pub use plugin::plug;

mod http;
pub use http::{cbc_request, error_text, get, post_raw};

use serde_json::{json, Map, Value};
use std::sync::{Mutex, MutexGuard, OnceLock};

use wbs_pyshim as py;

/// The CBC services: (name, port, label), in the order of the Python dict.
///
/// Why: the poll, the devices, the API index and `cbc_request` use one list. The order keeps the JSON as the Python
/// Tap gave it.
pub const CBC_SERVICES: [(&str, u16, &str); 4] = [
    ("generator", 9600, "Test Generator"),
    ("player", 9602, "File Player"),
    ("webrtc", 9601, "WebRTC Receiver"),
    ("info", 9699, "MXL Info GUI"),
];

/// The page of the test set (GET /CBC). It uses only the /api/cbc routes.
///
/// Why: the test set must work from the Tap alone, with no external assets.
pub const CBC_HTML: &str = include_str!("../web/cbc.html");

/// Gives GET /api/cbc: the endpoints and the services.
///
/// Why: a user or a tool can find the API from this index.
pub fn api_index() -> Value {
    let endpoint = |method: &str, path: &str, body: Value, what: &str| json!({"method": method, "path": path, "body": body, "what": what});
    json!({
        "page": "/CBC",
        "endpoints": [
            endpoint("GET", "/api/cbc/status", Value::Null, "online, running, patterns, level_db, flows, services (up / down)"),
            endpoint("POST", "/api/cbc/pipeline/start", json!({"service": "generator | player (optional)"}), "start the generator pipeline"),
            endpoint("POST", "/api/cbc/pipeline/stop", json!({"service": "generator | player (optional)"}), "stop it"),
            endpoint("POST", "/api/cbc/pattern", json!({"target": "video | audio", "pattern": "<name from status.patterns>"}), "set a test pattern"),
            endpoint("POST", "/api/cbc/audio_level", json!({"level_db": -20}), "output level, dBFS"),
            endpoint("POST", "/api/cbc/stack", json!({"power": "true | false"}), "start (the MXL domain, then start-mxl-demo.sh) or stop (docker compose down; holds the lab supervision) the four applications; status.stack = {state, log, dir, fix, supervised, stopped_by_user, restarts}"),
            endpoint("GET", "/api/cbc/svc/<service>/<path>", Value::Null, "pass-through GET to a service API"),
            endpoint("POST", "/api/cbc/svc/<service>/<path>", json!({}), "pass-through POST to a service API"),
        ],
        "services": CBC_SERVICES.iter().map(|(name, port, label)| json!({"name": name, "port": port, "label": label})).collect::<Vec<_>>(),
    })
}

/// Locks the generator state. The first call fills the defaults.
///
/// Why: the poll writes the state and the routes read it, from different threads.
fn generator_state() -> MutexGuard<'static, Map<String, Value>> {
    static STATE: OnceLock<Mutex<Map<String, Value>>> = OnceLock::new();
    STATE
        .get_or_init(|| {
            let mut state = Map::new();
            state.insert("online".into(), json!(false)); // The generator API answers.
            state.insert("running".into(), json!(false)); // The generator pipeline runs (it writes the flows).
            state.insert("services".into(), json!({}));
            state.insert("video_pattern".into(), json!("100% bars"));
            state.insert("audio_pattern".into(), json!("1 kHz tone"));
            state.insert("level_db".into(), json!(-20.0));
            state.insert("resolution".into(), json!("1920x1080"));
            state.insert("framerate".into(), json!("30"));
            state.insert("patterns".into(), json!({"video": [], "audio": []}));
            state.insert("flows".into(), json!({}));
            Mutex::new(state)
        })
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Gives a copy of the generator state (CBC_GEN_STATE in the Python Tap).
///
/// Why: GET /api/cbc/status and the CBC service give it.
pub fn state() -> Value {
    Value::Object(generator_state().clone())
}

/// Gives the four services of the CBC test set as devices: the generator (with the MXL flows that it writes), the file
/// player, the WebRTC (Web Real-Time Communication) receiver and the information GUI (Graphical User Interface). Each is up or down, as the last poll found it.
///
/// Why: GET /api/plugins lists the devices. This function makes no HTTP call; it reads only the last poll.
pub fn devices() -> Vec<wbs_plugin::Device> {
    devices_of(&generator_state())
}

/// Makes the devices from a state map. Why: the unit test can give a fixed state.
fn devices_of(state: &Map<String, Value>) -> Vec<wbs_plugin::Device> {
    let service = |name: &str| state.get("services").and_then(|services| services.get(name)).cloned().unwrap_or(Value::Null);
    CBC_SERVICES
        .iter()
        .map(|(name, port, label)| {
            let is_generator = *name == "generator";
            let up = service(name).get("up").and_then(Value::as_bool).unwrap_or(false);
            let flows: Vec<String> = if is_generator {
                state.get("flows").and_then(Value::as_object).map(|flow_map| flow_map.values().filter_map(|flow| flow.as_str().map(String::from)).collect()).unwrap_or_default()
            } else {
                Vec::new()
            };
            wbs_plugin::Device {
                id: name.to_string(),
                label: format!("CBC {}", label.to_uppercase()),
                kind: if is_generator { "test-generator" } else { "service" }.into(),
                on: if is_generator { state.get("running").and_then(Value::as_bool).unwrap_or(false) } else { up },
                writes: flows,
                reads: Vec::new(),
                endpoints: if is_generator {
                    ["/api/cbc/pipeline/start", "/api/cbc/pipeline/stop", "/api/cbc/pattern", "/api/cbc/audio_level"].iter().map(|endpoint| format!("{endpoint}#{name}")).collect()
                } else {
                    vec![format!("/api/cbc/svc/{name}")]
                },
                extra: json!({"port": port, "url": format!("http://localhost:{port}/"), "up": up}),
            }
        })
        .collect()
}

/// Gives the domain path of the CBC generator: the first entry of GET /domains that is not nested.
/// The default is "/mxl-domain".
///
/// Why: the generator needs a domain to start a pipeline, and a POST may not give one.
pub fn cbc_default_domain() -> String {
    let (status, body) = cbc_request("generator", "/domains", None, 1.5);
    if let Ok(answer) = serde_json::from_slice::<Value>(&body) {
        let domains: Vec<Value> = if status == 200 {
            answer.get("domains").and_then(|domain| domain.as_array()).cloned().unwrap_or_default()
        } else {
            Vec::new()
        };
        for domain in &domains {
            let path = domain.get("path").and_then(|path| path.as_str()).unwrap_or("");
            if path.matches('/').count() <= 1 {
                if let Some(path_text) = domain.get("path").and_then(|path| path.as_str()) {
                    return path_text.to_string();
                }
                return "/mxl-domain".into(); // The Python Tap got a KeyError here and used the default.
            }
        }
        if let Some(path_text) = domains.first().and_then(|domain| domain.get("path")).and_then(|path| path.as_str()) {
            return path_text.to_string();
        }
    }
    "/mxl-domain".into()
}

/// Gives `data.get(outer_key, {}).get(inner_key, default)`. A value of `outer_key` that is not an object gives `Err`, as Python's
/// AttributeError. Why: the poll keeps the behaviour of the Python Tap.
fn nested_get(data: &Value, outer_key: &str, inner_key: &str, default: Value) -> Result<Value, ()> {
    match data.get(outer_key) {
        None => Ok(default),
        Some(Value::Object(object)) => Ok(object.get(inner_key).cloned().unwrap_or(default)),
        Some(_) => Err(()),
    }
}

/// Polls the CBC Test Generator on port 9600: the run state, the patterns, the level and the flows. Then it polls
/// each service (up or down) and the list of patterns.
///
/// Why: the status, the devices and the page show the result. The routes call it after each change.
pub fn poll_cbc_generator() {
    let status = get("http://127.0.0.1:9600/pipeline/status", &[("Accept", "application/json")], 1.0)
        .and_then(|body| serde_json::from_slice::<Value>(&body).map_err(|error| error.to_string()));
    let ok = match status {
        Ok(data) => {
            let mut state = generator_state();
            state.insert("online".into(), json!(true));
            (|| -> Result<(), ()> {
                let object = data.as_object().ok_or(())?;
                state.insert("running".into(), json!(py::truthy(object.get("running").unwrap_or(&json!(false)))));
                state.insert("video_pattern".into(), nested_get(&data, "video", "pattern", json!("100% bars"))?);
                state.insert("audio_pattern".into(), nested_get(&data, "audio1", "pattern", json!("1 kHz tone"))?);
                state.insert("level_db".into(), nested_get(&data, "audio1", "level_db", json!(-20.0))?);
                state.insert("resolution".into(), nested_get(&data, "video", "resolution", json!("1920x1080"))?);
                state.insert("framerate".into(), nested_get(&data, "video", "framerate", json!("30"))?);
                state.insert("flows".into(), object.get("flow_uuids").cloned().unwrap_or(json!({})));
                Ok(())
            })()
            .is_ok()
        }
        Err(_) => false,
    };
    if !ok {
        let mut state = generator_state();
        state.insert("online".into(), json!(false));
        state.insert("running".into(), json!(false));
    }

    let mut services = Map::new();
    for (name, port, label) in CBC_SERVICES {
        let up = get(&format!("http://127.0.0.1:{port}/"), &[], 0.5).is_ok();
        services.insert(
            name.into(),
            json!({"label": label, "port": port, "url": format!("http://localhost:{port}/"), "up": up}),
        );
    }
    generator_state().insert("services".into(), Value::Object(services));

    if let Ok(body) = get("http://127.0.0.1:9600/patterns", &[("Accept", "application/json")], 1.0) {
        if let Ok(patterns) = serde_json::from_slice::<Value>(&body) {
            generator_state().insert("patterns".into(), patterns);
        }
    }
}

/// The unit tests of the state, the devices and `cbc_request`.
#[cfg(test)]
mod tests {
    use super::*;

    /// Checks that an unknown service gives 404 and the Python error text.
    #[test]
    fn unknown_service() {
        let (status, body) = cbc_request("nope", "/x", None, 0.1);
        assert_eq!(status, 404);
        assert_eq!(String::from_utf8(body).unwrap(), r#"{"error": "unknown CBC service 'nope'"}"#);
    }

    /// Checks that the devices are the four services, with the generator's flows.
    #[test]
    fn devices_are_the_four_services() {
        let mut state = Map::new();
        state.insert("running".into(), json!(true));
        state.insert("flows".into(), json!({"video": "v-1", "audio1": "a-1"}));
        state.insert("services".into(), json!({"player": {"up": true}}));
        let devices = devices_of(&state);
        assert_eq!(devices.iter().map(|device| device.id.as_str()).collect::<Vec<_>>(), ["generator", "player", "webrtc", "info"]);
        assert!(devices[0].on && devices[1].on && !devices[2].on);
        assert_eq!(devices[0].writes.len(), 2);
        assert_eq!(devices[1].endpoints, ["/api/cbc/svc/player"]);
    }

    /// Checks that the first state has the keys in the order of the Python Tap.
    #[test]
    fn initial_state_order() {
        let keys: Vec<String> = state().as_object().unwrap().keys().cloned().collect();
        assert_eq!(
            keys,
            ["online", "running", "services", "video_pattern", "audio_pattern", "level_db", "resolution", "framerate", "patterns", "flows"]
        );
    }
}
