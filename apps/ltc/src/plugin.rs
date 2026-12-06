// Copyright (c) 2026 Ward-Beck Systems (Ward-Beck.com - Ward-Beck.ca). All rights reserved.
//! The LTC generators plug in /api/ltc.

use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct LtcPlugin;

impl Plugin for LtcPlugin {
    fn name(&self) -> &'static str {
        "ltc"
    }

    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/ltc" => Some(Ok(json_reply(&crate::status()))),
            _ => None,
        }
    }

    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/ltc" => Some(loads_obj(body).and_then(|d| crate::post(&d)).map(|v| json_reply(&v))),
            _ => None,
        }
    }
}

/// Plug the LTC generators into the host: they write once the MXL engine is up.
pub fn plug() {
    wbs_plugin::register(&LtcPlugin);
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(3));
        crate::start();
    });
}
