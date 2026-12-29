// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of the room response for the Tap host: /api/room-response, the device and the path step.
//!
//! Why a separate file: the connection to the host is one job. The host calls `plug`.

use wbs_plugin::reply::loads_obj;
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
            writes: chosen.then(|| crate::SWEEP_FLOW.to_string()).into_iter().collect(),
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
        (path == "/api/room-response").then(|| loads_obj(body).and_then(|request| crate::post(&request)).map(|reply| json_reply(&reply)))
    }
}

/// The path step of the sweep flow: it is made in the Tap.
fn hop(flow: &str) -> Option<wbs_plugin::path::Hop> {
    (flow == crate::SWEEP_FLOW).then(|| wbs_plugin::path::Hop::new().origin("room measurement sweep").step("ROOM RESPONSE: logarithmic sine sweep, only when started").control("/api/room-response"))
}

/// The application, as it declares itself (wbs_plugin::shape): with the analyzers.
static APP: wbs_plugin::shape::App = wbs_plugin::shape::App { name: "ROOM RESPONSE", model: "CM-6", domain: wbs_plugin::shape::Domain::Analyzers, flows: &["wbs-room-sweep"] };

/// Registers the plugin and its path step. Why: the Tap calls it once at the start.
pub fn plug() {
    wbs_plugin::register(&RoomResponsePlugin);
    wbs_plugin::path::provide(hop);
    wbs_plugin::shape::declare(&APP);
}
