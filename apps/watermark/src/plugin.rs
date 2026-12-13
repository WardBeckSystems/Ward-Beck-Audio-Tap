// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the watermark watcher to the Tap host: GET and POST /api/watermark.
//!
//! Why a separate file: the host contract (wbs_plugin) is one job, apart from the watches. The host calls `plug` when
//! it starts.

use serde_json::json;
use wbs_plugin::reply::{json_error, loads_obj, qs_int};
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The watermark watcher as a host plugin. Why: the host registers one value for each plugin.
struct Watermark;

impl Plugin for Watermark {
    wbs_plugin::endpoints!();
    /// Gives the plugin name. Why: the host lists and logs the plugin by this name.
    fn name(&self) -> &'static str {
        "watermark"
    }
    /// Gives one decoder device for each watch. Why: GET /api/plugins lists them.
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }
    /// Answers GET /api/watermark[?since=ms]. Why: the watermark face polls it.
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        (path == "/api/watermark").then(|| {
            let since = qs_int(query, "since", 0)?.max(0) as u64;
            Ok(json_reply(&crate::snapshot(since)))
        })
    }
    /// Answers POST /api/watermark {"flow"}, {"hls"} or {"stop"}. A bad request gives 400.
    /// Why: the face starts and stops watches.
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/watermark").then(|| {
            let o = loads_obj(body)?;
            let s = |k: &str| o.get(k).and_then(|v| v.as_str()).map(str::trim).filter(|v| !v.is_empty());
            let res = if let Some(id) = s("stop") {
                if crate::stop(id) { Ok(id.to_string()) } else { Err(format!("no watch {id}")) }
            } else if let Some(f) = s("flow") {
                crate::watch_flow(f)
            } else if let Some(u) = s("hls") {
                crate::watch_hls(u)
            } else {
                Err("send {\"flow\": id}, {\"hls\": url} or {\"stop\": watch id}".into())
            };
            Ok(match res {
                Ok(id) => json_reply(&json!({"ok": true, "id": id})),
                Err(e) => json_error(400, &e),
            })
        })
    }
}

/// Plugs the watermark watcher into the host. Why: the host calls each crate's `plug` when it starts.
pub fn plug() {
    wbs_plugin::register(&Watermark);
}
