// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! The P160 rack plugs in /api/pods.

use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct PodsPlugin;

impl Plugin for PodsPlugin {
    fn name(&self) -> &'static str {
        "pods"
    }

    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/pods" => Some(Ok(json_reply(&crate::status()))),
            _ => None,
        }
    }

    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/pods" => Some(loads_obj(body).and_then(|d| crate::post(&d)).map(|v| json_reply(&v))),
            _ => None,
        }
    }
}

/// Plug the POD16s into the host.
pub fn plug() {
    wbs_plugin::register(&PodsPlugin);
    wbs_plugin::path::provide(hop);
    // the POD16s receive again once the MXL engine is up
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(3));
        crate::start();
    });
}

/// The signal path of a POD16's output (wbs_plugin::path): its two inputs and the crossfade between them.
fn hop(flow: &str) -> Option<wbs_plugin::path::Hop> {
    use wbs_plugin::path::Hop;
    if !flow.starts_with("wbs-pod-") {
        return None;
    }
    let st = crate::status();
    let (id, p) = st["pods"].as_object()?.iter().find(|(id, _)| crate::out_flow_id(id) == flow)?;
    let mut h = Hop::new().flow(p["in1"].as_str().unwrap_or("")).flow(p["in2"].as_str().unwrap_or(""));
    let key = p["duck_in"].as_str().unwrap_or("");
    if !key.is_empty() {
        h = h.flow(key);
    }
    let g = p["gain_db"].as_array().map(|v| v.iter().map(|x| format!("{:+.1} dB", x.as_f64().unwrap_or(-120.0))).collect::<Vec<_>>()).unwrap_or_default();
    Some(h.step(format!(
        "{id} Stereo Audio Fader: {} fade, {} s, {}, INPUT {} selected{}{}",
        p["mode"].as_str().unwrap_or(""),
        p["time_s"].as_f64().unwrap_or(0.0),
        if p["manual"].as_bool().unwrap_or(false) { "MANUAL" } else { "AUTO" },
        p["select"],
        if p["duck"].as_bool().unwrap_or(false) { ", DUCK on (half-way)" } else { "" },
        if g.len() == 2 { format!(", gains INPUT 1 {} / INPUT 2 {}", g[0], g[1]) } else { String::new() },
    )))
}
