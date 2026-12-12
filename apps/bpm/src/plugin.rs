// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! BPM plugs in /api/bpm.

use serde_json::json;
use wbs_plugin::reply::{json_error, loads_obj, qs_int};
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct Bpm;

impl Plugin for Bpm {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "bpm"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        (path == "/api/bpm").then(|| {
            let since = qs_int(query, "since", 0)?.max(0) as u64;
            Ok(json_reply(&crate::snapshot(since)))
        })
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/bpm").then(|| {
            let o = loads_obj(body)?;
            let s = |k: &str| o.get(k).and_then(|v| v.as_str()).map(str::trim).filter(|v| !v.is_empty());
            let res = if let Some(f) = s("stop") {
                if crate::stop(f) { Ok(f.to_string()) } else { Err(format!("not watching {f}")) }
            } else if let Some(f) = s("flow") {
                crate::watch(f)
            } else {
                Err("send {\"flow\": id} or {\"stop\": id}".into())
            };
            Ok(match res {
                Ok(id) => json_reply(&json!({"ok": true, "flow": id})),
                Err(e) => json_error(400, &e),
            })
        })
    }
}

/// Plug the tempo watcher into the host.
pub fn plug() {
    wbs_plugin::register(&Bpm);
}
