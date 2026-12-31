// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects LOGIC to the Tap host: the /api/logic routes, the devices and the start.
//!
//! Why a separate file: the host contract (wbs_plugin) is one job, apart from LOGIC itself. Through the IS-12 module,
//! LOGIC is also an IS-12 device of its own: an outside controller can read the programs. With IS-12 CONTROL on, the
//! controller can arm or fire a program. The host calls `plug` when it starts.

use wbs_plugin::reply::{json_error, loads_object, query_integer};
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// LOGIC as a host plugin. Why: the host registers one value for each plugin.
struct Logic;

impl Plugin for Logic {
    wbs_plugin::endpoints!();
    /// Gives the plugin name. Why: the host lists and logs the plugin by this name.
    fn name(&self) -> &'static str {
        "logic"
    }
    /// Gives the programs and the MIDI (Musical Instrument Digital Interface) client. Why: GET /api/plugins lists them.
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }
    /// Starts LOGIC. Why: the programs must run with no page open.
    fn start(&self) {
        crate::start();
    }
    /// Answers GET /api/logic[?since=rev]. Why: the XTM (Ward-Beck XTM console)'s LOGIC canvas polls it.
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        (path == "/api/logic").then(|| {
            let since = query_integer(query, "since", 0)?.max(0) as u64;
            Ok(json_reply(&crate::status(since)))
        })
    }
    /// Answers POST /api/logic. A bad request gives status 400. Why: the canvas saves and arms programs with it.
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/logic").then(|| {
            let object = loads_object(body)?;
            Ok(match crate::control(&object) {
                Ok(value) => json_reply(&value),
                Err(error) => json_error(400, &error),
            })
        })
    }
}

/// Plugs LOGIC into the host. Why: the host calls each crate's `plug` when it starts.
pub fn plug() {
    wbs_plugin::register(&Logic);
}
