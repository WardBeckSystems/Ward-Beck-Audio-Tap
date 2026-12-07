// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! Discovery plugs in /api/discovery (and /api/discovery/export), DISTRIBUTION's /api/dist, and starts its listeners.

use serde_json::Value;
use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, services, Plugin, RouteResult};

struct Discovery;

impl Plugin for Discovery {
    fn name(&self) -> &'static str {
        "discovery"
    }
    fn start(&self) {
        crate::start();
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/discovery" => Some(Ok(json_reply(&crate::status()))),
            "/api/discovery/export" => Some(Ok(json_reply(&serde_json::json!({"r2s": crate::export()})))),
            "/api/dist" => Some(Ok(json_reply(&crate::dist::status()))),
            _ => None,
        }
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/discovery" => Some(loads_obj(body).and_then(|d| crate::control(&d)).map(|v| json_reply(&v))),
            "/api/dist" => Some(loads_obj(body).and_then(|d| crate::dist::control(&d)).map(|v| json_reply(&v))),
            _ => None,
        }
    }
}

impl services::Discovery for Discovery {
    fn status(&self) -> Value {
        crate::status()
    }
    fn stop_all(&self) -> Vec<String> {
        crate::stop_all()
    }
}

/// Plug Discovery into the host.
pub fn plug() {
    wbs_plugin::register(&Discovery);
    services::provide_discovery(Box::new(Discovery));
}
