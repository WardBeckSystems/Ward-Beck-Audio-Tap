// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The CBC / Radio-Canada MXL test set: the state of the generator, its devices and its poll. This is the port of
//! the test-set proxy in ward-beck-audio-tab.py.
//!
//! The CBC/Radio-Canada MXL hands-on stack runs from docker-compose.mxl-demo.yml. The site can reach only this
//! daemon (:8467, CORS and Private Network Access). Thus the Tap polls each CBC service and gives its JSON API through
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
//! - http.rs: the HTTP client and the call to a service API.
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
pub use http::{cbc_request, error_str, get, post_raw};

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
    let ep = |method: &str, path: &str, body: Value, what: &str| json!({"method": method, "path": path, "body": body, "what": what});
    json!({
        "page": "/CBC",
        "endpoints": [
            ep("GET", "/api/cbc/status", Value::Null, "online, running, patterns, level_db, flows, services (up / down)"),
            ep("POST", "/api/cbc/pipeline/start", json!({"service": "generator | player (optional)"}), "start the generator pipeline"),
            ep("POST", "/api/cbc/pipeline/stop", json!({"service": "generator | player (optional)"}), "stop it"),
            ep("POST", "/api/cbc/pattern", json!({"target": "video | audio", "pattern": "<name from status.patterns>"}), "set a test pattern"),
            ep("POST", "/api/cbc/audio_level", json!({"level_db": -20}), "output level, dBFS"),
            ep("POST", "/api/cbc/stack", json!({"power": "true | false"}), "start (the MXL domain, then start-mxl-demo.sh) or stop (docker compose down; holds the lab supervision) the four applications; status.stack = {state, log, dir, fix, supervised, stopped_by_user, restarts}"),
            ep("GET", "/api/cbc/svc/<service>/<path>", Value::Null, "pass-through GET to a service API"),
            ep("POST", "/api/cbc/svc/<service>/<path>", json!({}), "pass-through POST to a service API"),
        ],
        "services": CBC_SERVICES.iter().map(|(name, port, label)| json!({"name": name, "port": port, "label": label})).collect::<Vec<_>>(),
    })
}

/// Locks the generator state. The first call fills the defaults.
///
/// Why: the poll writes the state and the routes read it, from different threads.
fn st() -> MutexGuard<'static, Map<String, Value>> {
    static STATE: OnceLock<Mutex<Map<String, Value>>> = OnceLock::new();
    STATE
        .get_or_init(|| {
            let mut m = Map::new();
            m.insert("online".into(), json!(false)); // The generator API answers.
            m.insert("running".into(), json!(false)); // The generator pipeline runs (it writes the flows).
            m.insert("services".into(), json!({}));
            m.insert("video_pattern".into(), json!("100% bars"));
            m.insert("audio_pattern".into(), json!("1 kHz tone"));
            m.insert("level_db".into(), json!(-20.0));
            m.insert("resolution".into(), json!("1920x1080"));
            m.insert("framerate".into(), json!("30"));
            m.insert("patterns".into(), json!({"video": [], "audio": []}));
            m.insert("flows".into(), json!({}));
            Mutex::new(m)
        })
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

/// Gives a copy of the generator state (CBC_GEN_STATE in the Python Tap).
///
/// Why: GET /api/cbc/status and the CBC service give it.
pub fn state() -> Value {
    Value::Object(st().clone())
}

/// Gives the four services of the CBC test set as devices: the generator (with the MXL flows that it writes), the file
/// player, the WebRTC receiver and the info GUI. Each is up or down, as the last poll found it.
///
/// Why: GET /api/plugins lists the devices. This function makes no HTTP call; it reads only the last poll.
pub fn devices() -> Vec<wbs_plugin::Device> {
    devices_of(&st())
}

/// Makes the devices from a state map. Why: the unit test can give a fixed state.
fn devices_of(s: &Map<String, Value>) -> Vec<wbs_plugin::Device> {
    let svc = |name: &str| s.get("services").and_then(|v| v.get(name)).cloned().unwrap_or(Value::Null);
    CBC_SERVICES
        .iter()
        .map(|(name, port, label)| {
            let gen = *name == "generator";
            let up = svc(name).get("up").and_then(Value::as_bool).unwrap_or(false);
            let flows: Vec<String> = if gen {
                s.get("flows").and_then(Value::as_object).map(|m| m.values().filter_map(|v| v.as_str().map(String::from)).collect()).unwrap_or_default()
            } else {
                Vec::new()
            };
            wbs_plugin::Device {
                id: name.to_string(),
                label: format!("CBC {}", label.to_uppercase()),
                kind: if gen { "test-generator" } else { "service" }.into(),
                on: if gen { s.get("running").and_then(Value::as_bool).unwrap_or(false) } else { up },
                writes: flows,
                reads: Vec::new(),
                endpoints: if gen {
                    ["/api/cbc/pipeline/start", "/api/cbc/pipeline/stop", "/api/cbc/pattern", "/api/cbc/audio_level"].iter().map(|e| format!("{e}#{name}")).collect()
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
    if let Ok(v) = serde_json::from_slice::<Value>(&body) {
        let doms: Vec<Value> = if status == 200 {
            v.get("domains").and_then(|d| d.as_array()).cloned().unwrap_or_default()
        } else {
            Vec::new()
        };
        for d in &doms {
            let p = d.get("path").and_then(|p| p.as_str()).unwrap_or("");
            if p.matches('/').count() <= 1 {
                if let Some(s) = d.get("path").and_then(|p| p.as_str()) {
                    return s.to_string();
                }
                return "/mxl-domain".into(); // The Python Tap got a KeyError here and used the default.
            }
        }
        if let Some(s) = doms.first().and_then(|d| d.get("path")).and_then(|p| p.as_str()) {
            return s.to_string();
        }
    }
    "/mxl-domain".into()
}

/// Gives `data.get(k, {}).get(k2, default)`. A value of `k` that is not an object gives `Err`, as Python's
/// AttributeError. Why: the poll keeps the behaviour of the Python Tap.
fn get2(data: &Value, k: &str, k2: &str, default: Value) -> Result<Value, ()> {
    match data.get(k) {
        None => Ok(default),
        Some(Value::Object(o)) => Ok(o.get(k2).cloned().unwrap_or(default)),
        Some(_) => Err(()),
    }
}

/// Polls the CBC Test Generator on port 9600: the run state, the patterns, the level and the flows. Then it polls
/// each service (up or down) and the list of patterns.
///
/// Why: the status, the devices and the page show the result. The routes call it after each change.
pub fn poll_cbc_generator() {
    let status = get("http://127.0.0.1:9600/pipeline/status", &[("Accept", "application/json")], 1.0)
        .and_then(|b| serde_json::from_slice::<Value>(&b).map_err(|e| e.to_string()));
    let ok = match status {
        Ok(data) => {
            let mut s = st();
            s.insert("online".into(), json!(true));
            (|| -> Result<(), ()> {
                let o = data.as_object().ok_or(())?;
                s.insert("running".into(), json!(py::truthy(o.get("running").unwrap_or(&json!(false)))));
                s.insert("video_pattern".into(), get2(&data, "video", "pattern", json!("100% bars"))?);
                s.insert("audio_pattern".into(), get2(&data, "audio1", "pattern", json!("1 kHz tone"))?);
                s.insert("level_db".into(), get2(&data, "audio1", "level_db", json!(-20.0))?);
                s.insert("resolution".into(), get2(&data, "video", "resolution", json!("1920x1080"))?);
                s.insert("framerate".into(), get2(&data, "video", "framerate", json!("30"))?);
                s.insert("flows".into(), o.get("flow_uuids").cloned().unwrap_or(json!({})));
                Ok(())
            })()
            .is_ok()
        }
        Err(_) => false,
    };
    if !ok {
        let mut s = st();
        s.insert("online".into(), json!(false));
        s.insert("running".into(), json!(false));
    }

    let mut services = Map::new();
    for (name, port, label) in CBC_SERVICES {
        let up = get(&format!("http://127.0.0.1:{port}/"), &[], 0.5).is_ok();
        services.insert(
            name.into(),
            json!({"label": label, "port": port, "url": format!("http://localhost:{port}/"), "up": up}),
        );
    }
    st().insert("services".into(), Value::Object(services));

    if let Ok(b) = get("http://127.0.0.1:9600/patterns", &[("Accept", "application/json")], 1.0) {
        if let Ok(p) = serde_json::from_slice::<Value>(&b) {
            st().insert("patterns".into(), p);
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
        let (s, b) = cbc_request("nope", "/x", None, 0.1);
        assert_eq!(s, 404);
        assert_eq!(String::from_utf8(b).unwrap(), r#"{"error": "unknown CBC service 'nope'"}"#);
    }

    /// Checks that the devices are the four services, with the generator's flows.
    #[test]
    fn devices_are_the_four_services() {
        let mut s = Map::new();
        s.insert("running".into(), json!(true));
        s.insert("flows".into(), json!({"video": "v-1", "audio1": "a-1"}));
        s.insert("services".into(), json!({"player": {"up": true}}));
        let d = devices_of(&s);
        assert_eq!(d.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["generator", "player", "webrtc", "info"]);
        assert!(d[0].on && d[1].on && !d[2].on);
        assert_eq!(d[0].writes.len(), 2);
        assert_eq!(d[1].endpoints, ["/api/cbc/svc/player"]);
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
