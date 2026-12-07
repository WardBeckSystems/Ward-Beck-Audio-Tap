// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! Bluetooth plugs in /api/bluetooth and starts its BlueZ client.

use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct Bluetooth;

impl Plugin for Bluetooth {
    fn name(&self) -> &'static str {
        "bluetooth"
    }
    fn start(&self) {
        crate::start();
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/bluetooth").then(|| Ok(json_reply(&crate::status())))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/bluetooth").then(|| Ok(json_reply(&crate::control(&loads_obj(body)?)?)))
    }
}

/// Plug Bluetooth into the host.
pub fn plug() {
    wbs_plugin::register(&Bluetooth);
}
