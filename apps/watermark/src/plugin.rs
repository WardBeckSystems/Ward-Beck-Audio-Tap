// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the watermark watcher to the Tap host: GET and POST /api/watermark.
//!
//! Why a separate file: the host contract (wbs_plugin) is one job, apart from the watches. The host calls `plug` when
//! it starts.

use serde_json::json;
use wbs_plugin::reply::{json_error, loads_object, query_integer};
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
            let since = query_integer(query, "since", 0)?.max(0) as u64;
            Ok(json_reply(&crate::snapshot(since)))
        })
    }
    /// Answers POST /api/watermark {"flow"}, {"hls"} or {"stop"}. A bad request gives 400.
    /// Why: the face starts and stops watches.
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/watermark").then(|| {
            let fields = loads_object(body)?;
            let field = |key: &str| fields.get(key).and_then(|value| value.as_str()).map(str::trim).filter(|text| !text.is_empty());
            let result = if let Some(id) = field("stop") {
                if crate::stop(id) { Ok(id.to_string()) } else { Err(format!("no watch {id}")) }
            } else if let Some(flow) = field("flow") {
                crate::watch_flow(flow)
            } else if let Some(url) = field("hls") {
                crate::watch_hls(url)
            } else {
                Err("send {\"flow\": id}, {\"hls\": url} or {\"stop\": watch id}".into())
            };
            Ok(match result {
                Ok(id) => json_reply(&json!({"ok": true, "id": id})),
                Err(error) => json_error(400, &error),
            })
        })
    }
}

/// Plugs the watermark watcher into the host. Why: the host calls each crate's `plug` when it starts.
pub fn plug() {
    wbs_plugin::register(&Watermark);
}
