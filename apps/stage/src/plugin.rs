// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! The STAGE plugs in /api/stage.

use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct StagePlugin;

impl Plugin for StagePlugin {
    fn name(&self) -> &'static str {
        "stage"
    }

    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/stage" => Some(Ok(json_reply(&crate::status()))),
            _ => None,
        }
    }

    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/stage" => Some(loads_obj(body).and_then(|d| crate::post(&d)).map(|v| json_reply(&v))),
            _ => None,
        }
    }
}

/// Plug the stage into the host.
pub fn plug() {
    wbs_plugin::register(&StagePlugin);
    wbs_plugin::path::provide(hop);
    // the stage receives and transmits once the MXL engine is up
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(3));
        crate::start();
    });
}

/// The signal path of the stage's mixes: every position on it, where it stands and how loud.
fn hop(flow: &str) -> Option<wbs_plugin::path::Hop> {
    use wbs_plugin::path::Hop;
    let m = (0..crate::MASTERS).find(|m| crate::out_id(*m) == flow)?;
    let st = crate::status();
    let mut h = Hop::new();
    let mut on = Vec::new();
    for p in st["positions"].as_array()? {
        let f = p["flow"].as_str().unwrap_or("");
        if f.is_empty() || !p["on"].as_bool().unwrap_or(false) {
            continue;
        }
        h = h.flow(f);
        on.push(format!(
            "POSITION {} across {:+.2} depth {:.2} at {:+.1} dB",
            p["n"],
            p["x"].as_f64().unwrap_or(0.0),
            p["y"].as_f64().unwrap_or(0.0),
            p["level_db"].as_f64().unwrap_or(0.0)
        ));
    }
    let what = if on.is_empty() { "no position live".to_string() } else { on.join(", ") };
    let x = &st["masters"][m];
    Some(h.step(format!(
        "M456 STAGE: {what}, panned to {} at M477 MASTER {} {:+.1} dB",
        x["format"].as_str().unwrap_or("2.0"),
        m + 1,
        x["master_db"].as_f64().unwrap_or(0.0)
    )))
}
