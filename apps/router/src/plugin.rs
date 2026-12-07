// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! The router's outputs plug in /api/router.

use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct RouterPlugin;

impl Plugin for RouterPlugin {
    fn name(&self) -> &'static str {
        "router"
    }

    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/router" => Some(Ok(json_reply(&crate::status()))),
            _ => None,
        }
    }

    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/router" => Some(loads_obj(body).and_then(|d| crate::post(&d)).map(|v| json_reply(&v))),
            _ => None,
        }
    }
}

/// Plug the router into the host.
pub fn plug() {
    wbs_plugin::register(&RouterPlugin);
    wbs_plugin::path::provide(hop);
    // the outputs are written once the MXL engine is up
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(3));
        crate::start();
    });
}

/// The signal path of a router output (wbs_plugin::path): the inputs it sums.
fn hop(flow: &str) -> Option<wbs_plugin::path::Hop> {
    use wbs_plugin::path::Hop;
    let n: usize = flow.strip_prefix("wbs-router-out-")?.parse().ok().filter(|n| (1..=crate::OUTS).contains(n))?;
    let st = crate::status();
    let o = &st["outputs"][n - 1];
    let mut h = Hop::new();
    let ins: Vec<&str> = o["inputs"].as_array()?.iter().filter_map(|v| v.as_str()).collect();
    for f in &ins {
        h = h.flow(*f);
    }
    let what = if ins.is_empty() { "nothing routed (silence)".to_string() } else { format!("{} summed at unity, at their own sample index (0 samples late)", ins.join(" + ")) };
    Some(h.step(format!("ROUTER OUT {n}: {what}")))
}
