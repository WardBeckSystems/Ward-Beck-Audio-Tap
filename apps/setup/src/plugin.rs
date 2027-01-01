// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects setup to the Tap host: /api/profile and /api/settings.
//!
//! - /api/profile: the install profile (`wbs_common::profile`). GET, and POST {profile?, test_mode?} from this machine
//!   only. The host refuses any other address.
//! - /api/settings: the saved state of the whole Tap (each app's <name>.json beside the log: router, faders, coms,
//!   carts, stage, racks …). GET reads it in one request for the .WBS console file of the XTM (Ward-Beck XTM console); POST writes it back
//!   from one. The user, 2026-12-07: the .WBS "needs rack settings... ins and outs... the routes".
//!
//! Why a separate file: the host contract (wbs_plugin) is one job. The host calls `plug` when it starts.

use wbs_common::profile;
use wbs_plugin::reply::loads_object;
use wbs_plugin::{json_reply, Plugin, RouteResult};

use crate::profile::set_profile;
use crate::settings::{restore, settings};

/// Setup as a host plugin. Why: the host registers one value for each plugin.
struct Setup;

impl Plugin for Setup {
    /// Gives the routes that the build step found, without a POST of the settings or the profile.
    ///
    /// Why not `wbs_plugin::endpoints!()` alone: the control protocols (Ember+, IS-12, ST 2138) offer each POST of the
    /// catalogue as a command. A page or a controller that sends it there would pass by the confirmation on the Tap
    /// (host/src/confirm.rs).
    fn endpoints(&self) -> Vec<wbs_plugin::Endpoint> {
        const ROWS: &[(&str, &str, bool, bool)] = include!(concat!(env!("OUT_DIR"), "/wbs_endpoints.rs"));
        let rows: Vec<(&str, bool, bool)> = ROWS.iter().map(|(_, path, get, post)| (*path, *get, *post && !["/api/settings", "/api/profile"].contains(path))).collect();
        wbs_plugin::Endpoint::of(&rows)
    }
    /// Gives the plugin name. Why: the host lists and logs the plugin by this name.
    fn name(&self) -> &'static str {
        "setup"
    }
    /// Answers GET /api/settings and GET /api/profile. Why: the XTM saves a .WBS file; a local tool reads the profile
    /// (docs/INSTALL-PROFILES.md).
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/settings" => Some(Ok(json_reply(&settings()))),
            "/api/profile" => Some(Ok(json_reply(&profile::json()))),
            "/api/consoles" => Some(crate::consoles::get(_query).map(|answer| json_reply(&answer))),
            _ => None,
        }
    }
    /// Answers POST /api/settings and POST /api/profile. Why: the XTM restores a .WBS file; a local tool switches the
    /// profile (docs/INSTALL-PROFILES.md).
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/settings" => Some(loads_object(body).and_then(|body| restore(&body)).map(|answer| json_reply(&answer))),
            "/api/profile" => Some(loads_object(body).and_then(|fields| set_profile(&fields))),
            // the CONSOLES database: whole consoles saved under a name (consoles.rs)
            "/api/consoles" => Some(loads_object(body).and_then(|fields| crate::consoles::post(&fields))),
            _ => None,
        }
    }
}

/// Plugs /api/settings and /api/profile into the host. Why: the host calls each crate's `plug` when it starts.
///
/// The /setup guide page is gone. Each check module in the Tap's rack has its part of the guide behind a SETUP key
/// (apps/cbc/web/cbc.html).
pub fn plug() {
    wbs_plugin::register(&Setup);
    // A console that an older version saved can hold passwords: they are taken out now (consoles.rs).
    crate::consoles::clean_saved_secrets_at_start();
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A held route is in the catalogue (the supervisor finds its process with it) and is no command of a protocol.
    #[test]
    fn no_protocol_offers_a_held_route() {
        for path in ["/api/settings", "/api/profile"] {
            let endpoint = Setup.endpoints().into_iter().find(|endpoint| endpoint.path == path).expect(path);
            assert!(endpoint.get && !endpoint.post, "{path}");
        }
    }
}
