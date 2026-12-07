// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! SPROCKETS plugs in /api/sprockets.

use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct SprocketsPlugin;

impl Plugin for SprocketsPlugin {
    fn name(&self) -> &'static str {
        "sprockets"
    }

    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/sprockets" => Some(Ok(json_reply(&crate::status()))),
            _ => None,
        }
    }

    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/sprockets" => Some(loads_obj(body).and_then(|d| crate::post(&d)).map(|v| json_reply(&v))),
            _ => None,
        }
    }
}

/// Plug the M411 tracks into the host.
pub fn plug() {
    wbs_plugin::register(&SprocketsPlugin);
    wbs_plugin::path::provide(hop);
    // the M411 tracks receive again once the MXL engine is up
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(3));
        crate::start();
    });
}

/// The signal path of the SPROCKETS' heads (wbs_plugin::path): each M411 track's input and its settings, then the
/// record or the play head.
fn hop(flow: &str) -> Option<wbs_plugin::path::Hop> {
    use wbs_plugin::path::Hop;
    let play = match flow {
        crate::FLOW => false,
        crate::FILM_FLOW => true,
        _ => return None,
    };
    let st = crate::status();
    let mut h = Hop::new();
    let mut tracks = Vec::new();
    for (k, t) in st["tracks"].as_array().into_iter().flatten().enumerate() {
        let f = t["flow"].as_str().unwrap_or("");
        if f.is_empty() {
            continue;
        }
        h = h.flow(f);
        let mut s = format!("M411 track {} (channel {}): gain {:+.1} dB", k + 1, t["ch"].as_u64().unwrap_or(0), t["gain_db"].as_f64().unwrap_or(0.0));
        for (key, name) in [("lo_db", "LF"), ("hi_db", "HF")] {
            let v = t[key].as_f64().unwrap_or(0.0);
            if v != 0.0 {
                s.push_str(&format!(", {name} {v:+.1} dB"));
            }
        }
        if t["scratch"].as_bool().unwrap_or(false) {
            s.push_str(", SCRATCH filter in");
        }
        if t["arm"].as_bool().unwrap_or(false) {
            s.push_str(", armed");
        }
        tracks.push(s);
    }
    if !tracks.is_empty() {
        h = h.step(tracks.join("; "));
    }
    Some(if play {
        h.step("Recorded to the mag film (BWF files, time-stamped with house timecode), played back off the play head")
    } else {
        h.step("SPROCKETS record head: the M411 tracks, one channel each")
    })
}
