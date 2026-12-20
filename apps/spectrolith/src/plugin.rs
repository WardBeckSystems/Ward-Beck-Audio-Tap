// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin of the spectrolith for the Tap host: GET /api/spectrolith and /api/spectrolith/ring, the device and the
//! start (the worker, only when installed).
//!
//! Why a separate file: the connection to the host is one job, apart from the worker and the ring (lib.rs).

use wbs_plugin::reply::{json_error, Reply};
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The spectrolith plugin. Why: the host finds the routes, the device and the start through the `Plugin` trait.
struct Spectrolith;

impl Plugin for Spectrolith {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "spectrolith"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }
    fn start(&self) {
        crate::start();
    }
    fn check(&self) -> Result<String, String> {
        if !crate::installed() {
            return Ok(String::new());
        }
        match crate::worker_path() {
            Some(path) => Ok(format!("spectrolith: worker {}", path.display())),
            None => Err("spectrolith is installed but ward-beck-spectrolith is not beside the Tap".into()),
        }
    }
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        match path {
            "/api/spectrolith" => Some(Ok(json_reply(&crate::status(query)))),
            "/api/spectrolith/ring" => Some(Ok(match crate::raw() {
                Some((headers, body)) => Reply::Raw(200, headers, body),
                None => json_error(404, "no spectrolith ring (not installed, or the worker has not written one yet)"),
            })),
            _ => None,
        }
    }
}

/// Registers the plugin with the host. Why: the Tap calls this once at the start.
pub fn plug() {
    wbs_plugin::register(&Spectrolith);
}
