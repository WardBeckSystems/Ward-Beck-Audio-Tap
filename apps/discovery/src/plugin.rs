// Copyright (c) 2026 Ward-Beck Systems (Ward-Beck.com - Ward-Beck.ca). All rights reserved.
//! Discovery plugs in /api/discovery (and /api/discovery/export) and starts its listeners.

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
            _ => None,
        }
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/discovery").then(|| Ok(json_reply(&crate::control(&loads_obj(body)?)?)))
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
