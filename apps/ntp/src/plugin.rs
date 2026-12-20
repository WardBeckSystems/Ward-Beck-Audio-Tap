// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects NTP (Network Time Protocol) to the Tap host: the /api/ntp route, the NTP service and the start of the log threads.
//!
//! Why a separate file: the host contract (wbs_plugin) is one job, apart from the NTP reads. The host calls `plug`
//! when it starts. Other plugins get the NTP status through `services::Ntp`.

use serde_json::Value;
use wbs_plugin::{json_reply, services, Plugin, RouteResult};

/// NTP as a host plugin. Why: the host registers one value for each plugin.
struct Ntp;

impl Plugin for Ntp {
    wbs_plugin::endpoints!();
    /// Gives the plugin name. Why: the host lists and logs the plugin by this name.
    fn name(&self) -> &'static str {
        "ntp"
    }
    /// Starts the receipts thread and the standby probe thread. Why: the NTP log must fill with no page open.
    fn start(&self) {
        wbs_common::spawn_named("ntp-receipts", crate::receipts_loop);
        wbs_common::spawn_named("ntp-probes", crate::probes_loop);
    }
    /// Answers GET /api/ntp. Why: the Timing tab polls it.
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/ntp").then(|| Ok(json_reply(&crate::report())))
    }
}

impl services::Ntp for Ntp {
    /// Gives the NTP status. Why: diagnostics and Sprockets read the NTP state through this service.
    fn status(&self) -> Value {
        crate::status()
    }
}

/// Plugs NTP into the host and offers the NTP service. Why: the host calls each crate's `plug` when it starts.
pub fn plug() {
    wbs_plugin::register(&Ntp);
    services::provide_ntp(Box::new(Ntp));
}
