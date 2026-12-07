// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! Headphones on Cue/HP and every hardware output's M475A plug in /api/headphones, start the watcher
//! that follows them, and tell the hardware grid which buses they listen to.

use serde_json::json;
use wbs_common::state_lock;
use wbs_plugin::{json_reply, services, Plugin, Reply, RouteResult};
use wbs_pyshim as py;

struct Headphones;

impl Plugin for Headphones {
    fn name(&self) -> &'static str {
        "headphones"
    }
    /// Headphones on Cue/HP and every hardware output's M475A: the watcher that follows them
    fn start(&self) {
        crate::start();
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            // Headphones on Cue/HP: who is connected, the HP knob, the ceiling
            "/api/headphones" => Some(Ok(json_reply(&crate::status()))),
            _ => None,
        }
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        if path == "/api/headphones" {
            // {"level": 0-1, "ceiling_db": -24…0, "follow": bool}; with "sink": that hardware output's
            // own M475A (it may take over a HW OUT link, so it holds the graph lock like /api/hw)
            return Some(wbs_plugin::reply::loads_obj(body).map(|data| match {
                let _g = data.contains_key("sink").then(state_lock);
                crate::set(&data)
            } {
                Ok(v) => json_reply(&v),
                Err(e) => Reply::Json(400, py::dumps(&json!({"error": e})).into_bytes()),
            }));
        }
        None
    }
}

impl services::Headphones for Headphones {
    fn feeds_from(&self, bus: &str) -> bool {
        crate::feeds_from(bus)
    }
}

/// Plug the headphones and the M475As into the host.
pub fn plug() {
    wbs_plugin::register(&Headphones);
    services::provide_headphones(Box::new(Headphones));
}
