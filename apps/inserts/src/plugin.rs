// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The inserts plug in /api/inserts and offer the receivers their processing.

use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, services, Plugin, RouteResult};

struct InsertsPlugin;

impl Plugin for InsertsPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "inserts"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }

    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/inserts" => Some(Ok(json_reply(&crate::status()))),
            _ => None,
        }
    }

    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/inserts" => Some(loads_obj(body).and_then(|d| crate::post(&d)).map(|v| json_reply(&v))),
            _ => None,
        }
    }
}

struct Service;

impl services::Inserts for Service {
    fn active(&self, slot: &str) -> bool {
        crate::active(slot)
    }
    fn process(&self, slot: &str, sample_rate: u32, planar: &mut [Vec<f32>]) {
        crate::process(slot, sample_rate, planar);
    }
}

/// Plug the inserts into the host.
pub fn plug() {
    services::provide_inserts(Box::new(Service));
    wbs_plugin::register(&InsertsPlugin);
}
