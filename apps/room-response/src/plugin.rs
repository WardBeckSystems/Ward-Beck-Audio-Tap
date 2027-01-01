// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of the room response for the Tap host: /api/room-response, the device and the path step.
//!
//! Why a separate file: the connection to the host is one job. The host calls `plug`.

use wbs_plugin::reply::loads_object;
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct RoomResponsePlugin;

impl Plugin for RoomResponsePlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "room-response"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        let state = crate::lock();
        let chosen = !state.input.is_empty();
        vec![wbs_plugin::Device {
            id: "room-response".into(),
            label: "ROOM RESPONSE".into(),
            kind: "analyzer".into(),
            on: state.stage == crate::Stage::Running,
            writes: vec![crate::SWEEP_FLOW.to_string()],
            reads: chosen.then(|| state.input.clone()).into_iter().collect(),
            endpoints: vec!["/api/room-response".into()],
            extra: serde_json::json!({}),
        }]
    }
    fn start(&self) {
        crate::start();
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/room-response").then(|| Ok(json_reply(&crate::status())))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/room-response").then(|| loads_object(body).and_then(|request| crate::post(&request)).map(|reply| json_reply(&reply)))
    }
}

/// The path of the sweep's flow, for its SDP (Session Description Protocol) text and the signal map: it is made in the Tap,
/// with this length and level, and it carries nothing by design until it is started.
fn hop(flow: &str) -> Option<wbs_plugin::path::Hop> {
    (flow == crate::SWEEP_FLOW).then(|| {
        let state = crate::lock();
        let step = format!("ROOM RESPONSE: logarithmic sine sweep of {} seconds, peak {} dBFS, silence until it is started", state.seconds, state.level_decibels);
        let hop = wbs_plugin::path::Hop::new().origin("room measurement sweep").step(step).control("/api/room-response");
        if state.stage == crate::Stage::Running { hop } else { hop.idle() }
    })
}

/// The application, as it declares itself (wbs_plugin::shape): with the analyzers.
static APP: wbs_plugin::shape::App = wbs_plugin::shape::App { name: "ROOM RESPONSE", model: "CM-6", domain: wbs_plugin::shape::Domain::Analyzers, flows: &["wbs-room-sweep"] };

/// Registers the plugin and its path step. Why: the Tap calls it once at the start.
pub fn plug() {
    wbs_plugin::register(&RoomResponsePlugin);
    wbs_plugin::path::provide(hop);
    wbs_plugin::shape::declare(&APP);
}

#[cfg(test)]
mod tests {
    use super::hop;

    /// Why: the SDP of the sweep's transmitter must say what is sent now (the contract of host/tests/sdp_paths.rs).
    #[test]
    fn the_path_follows_the_settings_and_the_start() {
        let _alone = crate::alone();
        *crate::lock() = crate::State::default();
        assert!(hop("wbs-other").is_none());
        let before = hop(crate::SWEEP_FLOW).unwrap();
        assert!(before.idle && before.steps[0].contains("of 5 seconds, peak -30 dBFS"), "{before:?}");
        crate::post(serde_json::json!({"input": "microphone", "seconds": 3, "level_decibels": -40, "start": true}).as_object().unwrap()).unwrap();
        let after = hop(crate::SWEEP_FLOW).unwrap();
        assert!(!after.idle && after.steps[0].contains("of 3 seconds, peak -40 dBFS"), "{after:?}");
        crate::post(serde_json::json!({"stop": true}).as_object().unwrap()).unwrap();
        assert!(hop(crate::SWEEP_FLOW).unwrap().idle);
    }
}
