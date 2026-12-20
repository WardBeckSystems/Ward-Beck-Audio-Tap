// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the ipMXL-67-30-gst streamer to the Tap host: GET /api/ipmxl, and the pipelines that
//! it gives to the transmitters (apps/aes67) and the receivers (apps/receivers).
//!
//! Why a separate file: the host connection is one job, apart from the GStreamer pipelines (lib.rs). lib.rs
//! re-exports `plug`; the host calls it.

use serde_json::Value;
use wbs_plugin::services::{self, GstreamerPipe, GstreamerReceiveParameters, GstreamerTransmitParameters};
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The plugin and the `services::Ipmxl` service. Why: the host and the transmitters and receivers call it.
struct Ipmxl;

impl Plugin for Ipmxl {
    wbs_plugin::endpoints!();
    /// Gives the plugin name, "ipmxl". Why: the host lists and logs the plugin by this name.
    fn name(&self) -> &'static str {
        "ipmxl"
    }
    /// Runs the first probe in the background. Why: the host starts each plugin.
    fn start(&self) {
        // Probe one time in the background, so that the first stream does not wait for the probe.
        wbs_common::spawn_named("ipmxl-probe", || {
            crate::probe();
        });
    }
    /// Answers GET /api/ipmxl. Why: the face shows whether GStreamer is ready.
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/ipmxl").then(|| Ok(json_reply(&crate::status())))
    }
}

impl services::Ipmxl for Ipmxl {
    /// Gives the status of the streamer. Why: the transmitters and receivers show it.
    fn status(&self) -> Value {
        crate::status()
    }
    /// Gives true when GStreamer and all elements are there. Why: the callers offer GStreamer only then.
    fn available(&self) -> bool {
        crate::probe().ok()
    }
    /// Starts a GStreamer transmitter. Why: the AES67 transmitters call it.
    fn transmit(&self, parameters: &GstreamerTransmitParameters) -> Result<GstreamerPipe, String> {
        crate::transmit(parameters)
    }
    /// Starts a GStreamer receiver. Why: the receivers call it.
    fn receive(&self, parameters: &GstreamerReceiveParameters) -> Result<GstreamerPipe, String> {
        crate::receive(parameters)
    }
}

/// Registers the streamer with the host and gives its service.
///
/// Why: the host calls it at start. The transmitters and receivers find the pipelines through the service.
pub fn plug() {
    wbs_plugin::register(&Ipmxl);
    services::provide_ipmxl(Box::new(Ipmxl));
}
