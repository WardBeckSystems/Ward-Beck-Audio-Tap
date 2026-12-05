// Copyright (c) 2026 Ward-Beck Systems (Ward-Beck.com - Ward-Beck.ca). All rights reserved.
//! The inserts plug in /api/inserts and offer the receivers their processing.

use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, services, Plugin, RouteResult};

struct InsertsPlugin;

impl Plugin for InsertsPlugin {
    fn name(&self) -> &'static str {
        "inserts"
    }

    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/inserts" => Some(Ok(json_reply(&crate::status()))),
            "/api/racks" => Some(Ok(json_reply(&crate::racks::status()))),
            "/api/racks/flows" => Some(Ok(json_reply(&crate::racks::flows()))),
            "/api/pods" => Some(Ok(json_reply(&crate::pods::status()))),
            "/api/coms" => Some(Ok(json_reply(&crate::coms::status()))),
            "/api/sprockets" => Some(Ok(json_reply(&crate::sprockets::status()))),
            _ => None,
        }
    }

    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/inserts" => Some(loads_obj(body).and_then(|d| crate::post(&d)).map(|v| json_reply(&v))),
            "/api/racks" => Some(loads_obj(body).and_then(|d| crate::racks::post(&d)).map(|v| json_reply(&v))),
            "/api/pods" => Some(loads_obj(body).and_then(|d| crate::pods::post(&d)).map(|v| json_reply(&v))),
            "/api/coms" => Some(loads_obj(body).and_then(|d| crate::coms::post(&d)).map(|v| json_reply(&v))),
            "/api/sprockets" => Some(loads_obj(body).and_then(|d| crate::sprockets::post(&d)).map(|v| json_reply(&v))),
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
    // the racks' modules receive again once the MXL engine is up
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(3));
        crate::racks::start();
        crate::pods::start();
        crate::coms::start();
        crate::sprockets::start();
    });
}
