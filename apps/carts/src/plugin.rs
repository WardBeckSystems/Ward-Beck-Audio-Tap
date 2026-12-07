// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! The CARTS rack plugs in /api/carts.

use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct CartsPlugin;

impl Plugin for CartsPlugin {
    fn name(&self) -> &'static str {
        "carts"
    }

    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/carts" => Some(Ok(json_reply(&crate::status()))),
            _ => None,
        }
    }

    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/carts" => Some(loads_obj(body).and_then(|d| crate::post(&d)).map(|v| json_reply(&v))),
            _ => None,
        }
    }
}

/// Plug the cart players into the host: they write once the MXL engine is up.
pub fn plug() {
    wbs_plugin::register(&CartsPlugin);
    wbs_plugin::path::provide(hop);
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(3));
        crate::start();
    });
}

/// The signal path of a PL400's flow (wbs_plugin::path): the carts summed into it.
fn hop(flow: &str) -> Option<wbs_plugin::path::Hop> {
    let n: usize = flow.strip_prefix("wbs-carts-pl400-")?.parse().ok()?;
    Some(wbs_plugin::path::Hop::new().step(format!("PL400 #{n} cart player: its four carts summed, files off the cart library, stereo 48 kHz")))
}
