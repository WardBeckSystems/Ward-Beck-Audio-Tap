// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the DAW (Digital Audio Workstation) check-ins to the Tap host: GET and POST /api/daw.
//!
//! Why a separate file: the host contract (wbs_plugin) is one job, apart from the list. The host calls `plug` when it
//! starts. The cross-origin headers come from the host's guard for every route (wbs_common::guard), so the XTM (Ward-Beck XTM console) page
//! reads GET /api/daw from its own origin as it reads every other GET.

use serde_json::json;
use wbs_plugin::reply::{json_error, loads_object};
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The check-ins as a host plugin. Why: the host registers one value for each plugin.
struct Daw;

impl Plugin for Daw {
    wbs_plugin::endpoints!();
    /// Gives the plugin name. Why: the host lists and logs the plugin by this name.
    fn name(&self) -> &'static str {
        "daw"
    }
    /// Keeps the check-ins out of the host's log. Why: each plug-in instance checks in every 30 seconds; a heartbeat is
    /// not a change.
    fn quiet_post(&self, path: &str, _body: &str) -> bool {
        path == "/api/daw"
    }
    /// Answers GET /api/daw. Why: the XTM's M5212 DOWNLOADS module lists the plug-ins running in a DAW on this computer
    /// (user, 2026-12-19).
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/daw").then(|| Ok(json_reply(&crate::snapshot())))
    }
    /// Answers POST /api/daw {"id", "model", "name", "host", "format", "version"}. A body without an id or a model
    /// gives 400. Why: each Ward-Beck plug-in instance checks in with the local Audio Tap (user, 2026-12-19).
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/daw").then(|| {
            let object = loads_object(body)?;
            Ok(match crate::Instance::from_body(&object) {
                Ok(instance) => {
                    crate::check_in(instance);
                    json_reply(&json!({"ok": true}))
                }
                Err(reason) => json_error(400, &reason),
            })
        })
    }
}

/// Plugs the DAW check-ins into the host. Why: the host calls each crate's `plug` when it starts.
pub fn plug() {
    wbs_plugin::register(&Daw);
}
