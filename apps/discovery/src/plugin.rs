// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Discovery plugs in /api/discovery (and /api/discovery/export) and starts its listeners; it announces the streams
//! other plugins own (DISTRIBUTION's DA outputs) through its service.

use serde_json::Value;
use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, services, Plugin, RouteResult};

struct Discovery;

impl Plugin for Discovery {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "discovery"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }
    fn start(&self) {
        // the install profile switches announcing live: goodbyes then quiet, or everything announced again
        wbs_common::profile::on_change(crate::profile_changed);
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
        match path {
            "/api/discovery" => Some(loads_obj(body).and_then(|d| crate::control(&d)).map(|v| json_reply(&v))),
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
    fn sources(&self) -> Vec<Value> {
        crate::sources()
    }
    fn put_owned(&self, owner: &str, outs: Vec<Value>) {
        crate::put_owned(owner, &outs)
    }
    fn owned(&self, owner: &str) -> Value {
        crate::owned_status(owner)
    }
}

/// Plug Discovery into the host.
pub fn plug() {
    wbs_plugin::register(&Discovery);
    services::provide_discovery(Box::new(Discovery));
    // The NMOS node is up from start-up: the console's flows and routes are on NMOS without a wrap
    // (once the MXL engine and the router have started).
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(5));
        if !crate::announce_off() {
            crate::nmos::serving();
        }
    });
}
