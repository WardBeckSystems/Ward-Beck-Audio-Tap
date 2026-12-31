// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects BPM to the Tap host: GET and POST /api/bpm.
//!
//! Why a separate file: the host contract (wbs_plugin) is one job, apart from the watches. The host calls `plug` when
//! it starts.

use serde_json::json;
use wbs_plugin::reply::{json_error, loads_object, query_integer};
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// BPM as a host plugin. Why: the host registers one value for each plugin.
struct Bpm;

impl Plugin for Bpm {
    wbs_plugin::endpoints!();
    /// Gives the plugin name. Why: the host lists and logs the plugin by this name.
    fn name(&self) -> &'static str {
        "bpm"
    }
    /// Gives one tempo detector for each watch. Why: GET /api/plugins lists them.
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }
    /// Answers GET /api/bpm[?since=milliseconds]. Why: the BPM face and Logging poll it.
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        (path == "/api/bpm").then(|| {
            let since = query_integer(query, "since", 0)?.max(0) as u64;
            Ok(json_reply(&crate::snapshot(since)))
        })
    }
    /// Answers POST /api/bpm {"flow"} or {"stop"}. A bad request gives 400. Why: the face starts and stops watches.
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/bpm").then(|| {
            let object = loads_object(body)?;
            let text_field = |key: &str| object.get(key).and_then(|value| value.as_str()).map(str::trim).filter(|value| !value.is_empty());
            let outcome = if let Some(flow) = text_field("stop") {
                if crate::stop(flow) { Ok(flow.to_string()) } else { Err(format!("not watching {flow}")) }
            } else if let Some(flow) = text_field("flow") {
                crate::watch(flow)
            } else {
                Err("send {\"flow\": id} or {\"stop\": id}".into())
            };
            Ok(match outcome {
                Ok(id) => json_reply(&json!({"ok": true, "flow": id})),
                Err(error) => json_error(400, &error),
            })
        })
    }
}

/// Plugs the tempo watcher into the host. Why: the host calls each crate's `plug` when it starts.
pub fn plug() {
    wbs_plugin::register(&Bpm);
}
