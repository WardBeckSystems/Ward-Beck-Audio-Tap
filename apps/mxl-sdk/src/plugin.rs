// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the MXL (Media eXchange Layer) reader and writer to the Tap host, at /api/mxlsdk.
//!
//! API (Application Programming Interface):
//! - GET  /api/mxlsdk: the reader and the writers in use, and the loaded SDK (Software Development Kit) (version, path).
//! - POST /api/mxlsdk {"reader": "WBS"|"MXL", "writer": true|false, "flows": [ids] | ["*"] | []}
//! - GET  /api/mxlsdk/compare?flow=<id>&count=<n>: the same samples through both readers.
//!
//! Why a separate file: the host connection (routes, start, service) is one job, apart from the SDK calls (sdk.rs)
//! and the state (lib.rs). lib.rs re-exports `plug`; the host calls it.

use wbs_plugin::reply::{json_error, loads_object, query_value, query_integer};
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The plugin. Why: the host calls its routes and its start through the `Plugin` trait.
struct MxlSdk;

impl Plugin for MxlSdk {
    wbs_plugin::endpoints!();
    /// Gives the plugin name, "mxl-sdk". Why: the host lists and logs the plugin by this name.
    fn name(&self) -> &'static str {
        "mxl-sdk"
    }
    /// Gives the MXL reader and writer as devices. Why: GET /api/plugins lists them.
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }
    /// Starts the copy loop of the MXL writer. Why: the host starts each plugin.
    fn start(&self) {
        crate::start();
    }
    /// Answers GET /api/mxlsdk and /api/mxlsdk/compare (count 1 … 48000, default 480). Why: the face polls them.
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        match path {
            "/api/mxlsdk" => Some(Ok(json_reply(&crate::status()))),
            "/api/mxlsdk/compare" => Some((|| {
                let Some(flow) = query_value(query, "flow").filter(|flow_text| !flow_text.is_empty()) else {
                    return Ok(json_error(400, "send ?flow=<id>"));
                };
                let count = query_integer(query, "count", 480)?.clamp(1, 48_000) as usize;
                Ok(json_reply(&crate::compare(&flow, count)))
            })()),
            _ => None,
        }
    }
    /// Applies POST /api/mxlsdk: reader, flows, writer, in this order. Gives 503 when libmxl is not loaded.
    /// Why: the face switches the reader and the writer.
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/mxlsdk").then(|| {
            let object = loads_object(body)?;
            if let Some(reader_name) = object.get("reader").and_then(|value| value.as_str()) {
                let mxl = match reader_name.to_ascii_uppercase().as_str() {
                    "MXL" => true,
                    "WBS" => false,
                    _ => return Ok(json_error(400, "reader is \"WBS\" or \"MXL\"")),
                };
                if let Err(error) = crate::set_reader(mxl) {
                    return Ok(json_error(503, &error));
                }
            }
            if let Some(flows) = object.get("flows").and_then(|value| value.as_array()) {
                crate::set_writer_flows(flows.iter().filter_map(|value| value.as_str().map(str::to_string)).collect());
            }
            if let Some(writer_on) = object.get("writer").and_then(|value| value.as_bool()) {
                if let Err(error) = crate::set_writer(writer_on) {
                    return Ok(json_error(503, &error));
                }
            }
            Ok(json_reply(&crate::status()))
        })
    }
}

/// Registers the MXL reader and writer with the host, and gives the reader to the WBS (Ward-Beck Systems) engine.
///
/// Why: the host calls it at start. The engine reads through the SDK only when this plugin is in the build.
pub fn plug() {
    wbs_plugin::register(&MxlSdk);
    wbs_plugin::services::provide_mxl_sdk(Box::new(crate::Service));
}
