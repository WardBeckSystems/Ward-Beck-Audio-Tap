// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! LOGIC plugs in /api/logic (and so, through the IS-12 module, is an IS-12 device of its own: an outside controller
//! can read the programs and, with IS-12 CONTROL on, arm or fire one).

use wbs_plugin::reply::{json_error, loads_obj, qs_int};
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct Logic;

impl Plugin for Logic {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "logic"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }
    fn start(&self) {
        crate::start();
    }
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        (path == "/api/logic").then(|| {
            let since = qs_int(query, "since", 0)?.max(0) as u64;
            Ok(json_reply(&crate::status(since)))
        })
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/logic").then(|| {
            let o = loads_obj(body)?;
            Ok(match crate::control(&o) {
                Ok(v) => json_reply(&v),
                Err(e) => json_error(400, &e),
            })
        })
    }
}

/// Plug LOGIC into the host.
pub fn plug() {
    wbs_plugin::register(&Logic);
}
