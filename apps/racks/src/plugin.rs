// Copyright (c) 2026 Ward-Beck Systems (Ward-Beck.com - Ward-Beck.ca). All rights reserved.
//! The FILTERS / DYNAMICS racks plug in /api/racks and /api/racks/flows.

use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct RacksPlugin;

impl Plugin for RacksPlugin {
    fn name(&self) -> &'static str {
        "racks"
    }

    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/racks" => Some(Ok(json_reply(&crate::status()))),
            "/api/racks/flows" => Some(Ok(json_reply(&crate::flows()))),
            _ => None,
        }
    }

    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/racks" => Some(loads_obj(body).and_then(|d| crate::post(&d)).map(|v| json_reply(&v))),
            _ => None,
        }
    }
}

/// Plug the racks' modules into the host.
pub fn plug() {
    wbs_plugin::register(&RacksPlugin);
    // the racks' modules receive again once the MXL engine is up
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(3));
        crate::start();
    });
}
