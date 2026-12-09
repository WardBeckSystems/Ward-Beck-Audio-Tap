// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! STATEBASE plugs in /api/statebase: GET what is (?since=rev: the pipe after it), POST a want.

use wbs_plugin::reply::{loads_obj, qs_int};
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct Statebase;

impl Plugin for Statebase {
    fn name(&self) -> &'static str {
        "statebase"
    }
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        (path == "/api/statebase").then(|| {
            let since = qs_int(query, "since", 0)?.max(0) as u64;
            Ok(json_reply(&crate::get(since)))
        })
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/statebase").then(|| loads_obj(body).map(|d| json_reply(&crate::want(&d))))
    }
}

/// Plug the statebase into the host.
pub fn plug() {
    wbs_plugin::register(&Statebase);
}
