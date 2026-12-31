// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The Plugin for BLACKMAGIC: /api/blackmagic and the devices.
//!
//! Why a separate file: the connection to the host is one job. The host calls `plug`.

use wbs_plugin::reply::loads_object;
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct BlackmagicPlugin;

impl Plugin for BlackmagicPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "xblackmagic"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::status()["devices"].as_array().into_iter().flatten().map(|device| wbs_plugin::Device {
            id: format!("blackmagic-{}", device["number"]),
            label: format!("X750 {}", device["name"].as_str().unwrap_or("")),
            kind: format!("blackmagic-{}", device["kind"].as_str().unwrap_or("")),
            on: device["connected"] == true,
            endpoints: vec![format!("/api/blackmagic#device{}", device["number"])],
            ..Default::default()
        }).collect()
    }
    fn start(&self) {
        crate::start();
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/blackmagic").then(|| Ok(json_reply(&crate::status_with_numbers())))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/blackmagic").then(|| loads_object(body).and_then(|request| crate::post(&request)).map(|reply| json_reply(&reply)))
    }
}

/// Registers the plugin. Why: the Tap calls it once at the start.
pub fn plug() {
    wbs_plugin::register(&BlackmagicPlugin);
}
