// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The AES67 transmitters plug in /api/aes67, offer their status, and start any that
//! WBS_AES67 asks for.

use serde_json::Value;
use wbs_plugin::reply::{json_error, loads_obj};
use wbs_plugin::{json_reply, services, Plugin, RouteResult};

struct Aes67;

impl Plugin for Aes67 {
    fn name(&self) -> &'static str {
        "aes67"
    }
    fn start(&self) {
        wbs_common::demand::provide("an AES67 transmitter", crate::holds_awake);
        crate::autostart();
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/aes67" => Some(Ok(json_reply(&crate::status()))),
            // The Bit Spitter batch: its synths and transmitters together.
            "/api/batch" => Some(Ok(json_reply(&crate::batch_status()))),
            _ => None,
        }
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/aes67" => Some((|| Ok(json_reply(&crate::control(&loads_obj(body)?)?)))()),
            "/api/batch" => Some(loads_obj(body).map(|m| match crate::batch_control(&m) {
                Ok(v) => json_reply(&v),
                Err(e) => json_error(400, &e),
            })),
            _ => None,
        }
    }
}

impl services::Aes67 for Aes67 {
    fn song(&self) -> String {
        crate::current_song()
    }
    fn status(&self) -> Value {
        crate::status()
    }
    fn stop_all(&self) -> Vec<String> {
        crate::stop_all()
    }
    fn groups(&self) -> Vec<String> {
        crate::groups().iter().map(|g| g.to_string()).collect()
    }
    fn control(&self, body: &serde_json::Map<String, serde_json::Value>) -> Result<serde_json::Value, String> {
        crate::control(body)
    }
}

/// Plug the AES67 transmitters into the host.
pub fn plug() {
    wbs_plugin::register(&Aes67);
    services::provide_aes67(Box::new(Aes67));
}
