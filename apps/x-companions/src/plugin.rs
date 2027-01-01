// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of COMPANIONS for the Tap host: POST /api/companions.
//!
//! Why: a separate file: the connection to the host is one job. The host calls `plug`.

use wbs_plugin::reply::loads_object;
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The plugin. Why: the host finds its route through the trait.
pub(crate) struct CompanionsPlugin;

impl Plugin for CompanionsPlugin {
    /// Gives the routes that the build step found, without its POST.
    ///
    /// Why not `wbs_plugin::endpoints!()` alone: the control protocols (Ember+, IS-12, ST 2138) offer each POST of the
    /// catalogue as a command. A page or a controller that sends it there would pass by the confirmation on the Tap
    /// (host/src/confirm.rs).
    fn endpoints(&self) -> Vec<wbs_plugin::Endpoint> {
        const ROWS: &[(&str, &str, bool, bool)] = include!(concat!(env!("OUT_DIR"), "/wbs_endpoints.rs"));
        let rows: Vec<(&str, bool, bool)> = ROWS.iter().map(|(_, path, get, post)| (*path, *get, *post && !["/api/companions"].contains(path))).collect();
        wbs_plugin::Endpoint::of(&rows)
    }
    fn name(&self) -> &'static str {
        "xcompanions"
    }
    /// GET says only that this Tap has the relay. Why: the page asks before it says that a newer Tap is needed.
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/companions").then(|| Ok(json_reply(&serde_json::json!({"importer": true}))))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/companions").then(|| match loads_object(body).and_then(|request| crate::post(&request)) {
            // Another request is being done: 503, so the page keeps what it shows and says why.
            Err(error) if error == crate::BUSY => Ok(wbs_plugin::reply::json_error(503, crate::BUSY)),
            answer => answer.map(|reply| json_reply(&reply)),
        })
    }
    /// The host does not log these requests. Why: each one can carry a password of a device, and the page polls.
    fn quiet_post(&self, path: &str, _body: &str) -> bool {
        path == "/api/companions"
    }
}

/// Registers the plugin. Why: the Tap calls it once at the start.
pub fn plug() {
    wbs_plugin::register(&CompanionsPlugin);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A held route is in the catalogue (the supervisor finds its process with it) and is no command of a protocol.
    #[test]
    fn no_protocol_offers_a_held_route() {
        let endpoint = CompanionsPlugin.endpoints().into_iter().find(|endpoint| endpoint.path == "/api/companions").unwrap();
        assert!(endpoint.get && !endpoint.post);
    }
}
