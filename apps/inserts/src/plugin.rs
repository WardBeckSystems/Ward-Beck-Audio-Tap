// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the inserts to the Tap host: /api/inserts and the inserts service for the receivers.
//!
//! Why a separate file: the host contract (wbs_plugin) is one job, apart from the chains. The host calls `plug` when it
//! starts.

use wbs_plugin::reply::loads_object;
use wbs_plugin::{json_reply, services, Plugin, RouteResult};

/// The inserts as a host plugin. Why: the host registers one value for each plugin.
struct InsertsPlugin;

impl Plugin for InsertsPlugin {
    wbs_plugin::endpoints!();
    /// Gives the plugin name. Why: the host lists and logs the plugin by this name.
    fn name(&self) -> &'static str {
        "inserts"
    }
    /// Gives one insert chain for each slot. Why: GET /api/plugins lists them.
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }

    /// Answers GET /api/inserts. Why: the inserts face polls it.
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/inserts" => Some(Ok(json_reply(&crate::status()))),
            _ => None,
        }
    }

    /// Answers POST /api/inserts. Why: the inserts face changes the chains with it.
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/inserts" => Some(loads_object(body).and_then(|body| crate::post(&body)).map(|status| json_reply(&status))),
            _ => None,
        }
    }
}

/// The inserts service. Why: the receivers run the inserts through this service, with no dependency on this crate.
struct Service;

impl services::Inserts for Service {
    /// Tells if a slot has an insert switched in. Why: a receiver skips the call to `process` when it is false.
    fn active(&self, slot: &str) -> bool {
        crate::active(slot)
    }
    /// Runs the inserts of a slot. Why: a receiver calls it for each packet.
    fn process(&self, slot: &str, sample_rate: u32, planar: &mut [Vec<f32>]) {
        crate::process(slot, sample_rate, planar);
    }
}

/// Plugs the inserts into the host and offers the inserts service. Why: the host calls each crate's `plug` when it
/// starts.
pub fn plug() {
    services::provide_inserts(Box::new(Service));
    wbs_plugin::register(&InsertsPlugin);
    crate::declare_parameters();
}
