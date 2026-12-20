// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the listen picker to the Tap host: GET and POST /api/listen.
//!
//! Why a separate file: the host contract (wbs_plugin) is one job, apart from the picker. The host calls `plug` when
//! it starts.

use serde_json::json;
use wbs_common::state_lock;
use wbs_plugin::reply::loads;
use wbs_plugin::{json_reply, Plugin, Reply, RouteResult};
use wbs_pyshim as py;

/// The listen picker as a host plugin. Why: the host registers one value for each plugin.
struct Listen;

impl Plugin for Listen {
    wbs_plugin::endpoints!();
    /// Gives the plugin name. Why: the host lists and logs the plugin by this name.
    fn name(&self) -> &'static str {
        "listen"
    }
    /// Gives the picker device. Why: GET /api/plugins lists it.
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }
    /// Answers GET /api/listen. It moves the streams first, under the state lock. Why: the XTM (Ward-Beck XTM console) picker polls it.
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/listen").then(|| {
            let _state_guard = state_lock();
            crate::enforce();
            Ok(json_reply(&crate::state()))
        })
    }
    /// Answers POST /api/listen. An unknown input gives 400. Why: the XTM picker sets the pick with it.
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/listen").then(|| {
            let data = loads(body)?;
            let ok = {
                let _state_guard = state_lock();
                crate::listen(&data)
            };
            Ok(Reply::Json(if ok { 200 } else { 400 }, py::dumps(&json!({"ok": ok})).into_bytes()))
        })
    }
}

/// Plugs the listen picker into the host. Why: the host calls each crate's `plug` when it starts.
pub fn plug() {
    wbs_plugin::register(&Listen);
}
