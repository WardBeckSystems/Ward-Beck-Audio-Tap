// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the NMOS (Networked Media Open Specifications) discovery to the Tap host: /api/nmos, the NMOS service and the discovery loop.
//!
//! Why a separate file: the host contract (wbs_plugin) is one job, apart from the discovery. The host calls `plug` when
//! it starts.

use serde_json::{json, Value};
use wbs_common::state_lock;
use wbs_plugin::{json_reply, services, Plugin, RouteResult};

/// The NMOS discovery as a host plugin. Why: the host registers one value for each plugin.
struct Nmos;

impl Plugin for Nmos {
    wbs_plugin::endpoints!();
    /// Gives the plugin name. Why: the host lists and logs the plugin by this name.
    fn name(&self) -> &'static str {
        "nmos"
    }
    /// Gives the self-check line. Why: the host shows one line for each plugin when it starts.
    fn check(&self) -> Result<String, String> {
        Ok("\u{2714} NMOS IS-04 Announcement & Stream Discovery verified.".into())
    }
    /// Starts the discovery loop. Why: the registries must fill with no page open.
    fn start(&self) {
        wbs_common::spawn_named("nmos-disc", crate::nmos_discovery_loop);
    }
    /// Answers GET /api/nmos: the count and the nodes. Why: the XTM (Ward-Beck XTM console) lists the NMOS nodes.
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/nmos").then(|| {
            let _state_guard = state_lock();
            Ok(json_reply(&json!({"status": "ok", "count": crate::nmos_count(), "nodes": crate::nmos_nodes()})))
        })
    }
}

impl services::Nmos for Nmos {
    /// Gives the NMOS nodes. Why: other plugins read the nodes through this service.
    fn nodes(&self) -> Vec<Value> {
        crate::nmos_nodes()
    }
    /// Gives the AoIP telemetry. Why: other plugins read the AoIP state through this service.
    fn aoip_or_inspect(&self) -> Value {
        crate::aoip_or_inspect()
    }
    /// Gives the Dante IP (Internet Protocol) addresses. Why: the AoIP listener reads them through this service.
    fn dante_addresses(&self) -> Vec<String> {
        crate::dante_ip_addresses()
    }
}

/// Plugs the NMOS discovery into the host and offers the NMOS service. Why: the host calls each crate's `plug` when
/// it starts.
pub fn plug() {
    wbs_plugin::register(&Nmos);
    services::provide_nmos(Box::new(Nmos));
}
