// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! The ipMXL-67-30-gst streamer plugs in GET /api/ipmxl and offers its pipelines to the
//! transmitters (apps/aes67) and receivers (apps/receivers).

use serde_json::Value;
use wbs_plugin::services::{self, GstPipe, GstRxParams, GstTxParams};
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct Ipmxl;

impl Plugin for Ipmxl {
    fn name(&self) -> &'static str {
        "ipmxl"
    }
    fn start(&self) {
        // Probe once in the background so the first stream does not wait for it.
        std::thread::spawn(|| {
            crate::probe();
        });
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/ipmxl").then(|| Ok(json_reply(&crate::status())))
    }
}

impl services::Ipmxl for Ipmxl {
    fn status(&self) -> Value {
        crate::status()
    }
    fn available(&self) -> bool {
        crate::probe().ok()
    }
    fn tx(&self, p: &GstTxParams) -> Result<GstPipe, String> {
        crate::tx(p)
    }
    fn rx(&self, p: &GstRxParams) -> Result<GstPipe, String> {
        crate::rx(p)
    }
}

/// Plug the streamer into the host.
pub fn plug() {
    wbs_plugin::register(&Ipmxl);
    services::provide_ipmxl(Box::new(Ipmxl));
}
