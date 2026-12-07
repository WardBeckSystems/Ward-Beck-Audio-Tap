// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! ARENA, STADIUM, STUDIO, GATHERING and STUDIO AUDIENCE plug in /api/arena, /api/stadium, /api/studio,
//! /api/gathering, /api/audience.

use crate::{Venue, VENUES};
use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct VenuesPlugin;

fn venue(path: &str) -> Option<Venue> {
    VENUES.into_iter().find(|v| path.strip_prefix("/api/") == Some(v.key()))
}

impl Plugin for VenuesPlugin {
    fn name(&self) -> &'static str {
        "venues"
    }

    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        venue(path).map(|v| Ok(json_reply(&crate::status(v))))
    }

    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        let v = venue(path)?;
        Some(loads_obj(body).and_then(|d| crate::post(v, &d)).map(|r| json_reply(&r)))
    }
}

/// Plug the places into the host: they receive and transmit once the MXL engine is up.
pub fn plug() {
    wbs_plugin::register(&VenuesPlugin);
    wbs_plugin::path::provide(hop);
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(3));
        crate::start();
    });
}

/// The signal path of a place's mix: every live position, where it stands and how loud.
fn hop(flow: &str) -> Option<wbs_plugin::path::Hop> {
    let v = VENUES.into_iter().find(|v| crate::out_id(*v) == flow)?;
    let st = crate::status(v);
    let mut h = wbs_plugin::path::Hop::new();
    let mut on = Vec::new();
    for p in st["positions"].as_array()? {
        let f = p["flow"].as_str().unwrap_or("");
        if f.is_empty() || !p["on"].as_bool().unwrap_or(false) {
            continue;
        }
        h = h.flow(f);
        on.push(format!("POSITION {} at {:+.2}, {:+.2}, {:+.1} dB", p["n"], p["x"].as_f64().unwrap_or(0.0), p["y"].as_f64().unwrap_or(0.0), p["level_db"].as_f64().unwrap_or(0.0)));
    }
    let what = if on.is_empty() { "no position live".to_string() } else { on.join(", ") };
    let m = &st["master"];
    Some(h.step(format!("M456 {}: {what}, mixed to {} at M477 MASTER {:+.1} dB", v.name(), m["format"].as_str().unwrap_or("2.0"), m["master_db"].as_f64().unwrap_or(0.0))))
}
