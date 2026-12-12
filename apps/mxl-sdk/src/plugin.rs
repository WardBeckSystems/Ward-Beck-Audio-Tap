// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MXL reader and writer plug in /api/mxlsdk:
//!   GET  /api/mxlsdk                        which reader and writers are in play, the SDK loaded (version, path)
//!   POST /api/mxlsdk {"reader": "WBS"|"MXL", "writer": true|false, "flows": [ids] | ["*"] | []}
//!   GET  /api/mxlsdk/compare?flow=<id>&count=<n>   the same samples through both readers

use wbs_plugin::reply::{json_error, loads_obj, qs_first, qs_int};
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct MxlSdk;

impl Plugin for MxlSdk {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "mxl-sdk"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }
    fn start(&self) {
        crate::start();
    }
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        match path {
            "/api/mxlsdk" => Some(Ok(json_reply(&crate::status()))),
            "/api/mxlsdk/compare" => Some((|| {
                let Some(flow) = qs_first(query, "flow").filter(|f| !f.is_empty()) else {
                    return Ok(json_error(400, "send ?flow=<id>"));
                };
                let count = qs_int(query, "count", 480)?.clamp(1, 48_000) as usize;
                Ok(json_reply(&crate::compare(&flow, count)))
            })()),
            _ => None,
        }
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/mxlsdk").then(|| {
            let o = loads_obj(body)?;
            if let Some(r) = o.get("reader").and_then(|v| v.as_str()) {
                let mxl = match r.to_ascii_uppercase().as_str() {
                    "MXL" => true,
                    "WBS" => false,
                    _ => return Ok(json_error(400, "reader is \"WBS\" or \"MXL\"")),
                };
                if let Err(e) = crate::set_reader(mxl) {
                    return Ok(json_error(503, &e));
                }
            }
            if let Some(f) = o.get("flows").and_then(|v| v.as_array()) {
                crate::set_writer_flows(f.iter().filter_map(|v| v.as_str().map(str::to_string)).collect());
            }
            if let Some(w) = o.get("writer").and_then(|v| v.as_bool()) {
                if let Err(e) = crate::set_writer(w) {
                    return Ok(json_error(503, &e));
                }
            }
            Ok(json_reply(&crate::status()))
        })
    }
}

/// Plug the MXL reader and writer into the host, and offer the reader to the WBS engine.
pub fn plug() {
    wbs_plugin::register(&MxlSdk);
    wbs_plugin::services::provide_mxl_sdk(Box::new(crate::Service));
}
