// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! The PRE-MIXERS rack plugs in /api/premix.

use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct PremixPlugin;

impl Plugin for PremixPlugin {
    fn name(&self) -> &'static str {
        "premix"
    }

    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/premix" => Some(Ok(json_reply(&crate::status()))),
            _ => None,
        }
    }

    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/premix" => Some(loads_obj(body).and_then(|d| crate::post(&d)).map(|v| json_reply(&v))),
            _ => None,
        }
    }
}

/// Plug the pre-mixers into the host.
pub fn plug() {
    wbs_plugin::register(&PremixPlugin);
    wbs_plugin::path::provide(hop);
    // the rack receives and transmits once the MXL engine is up
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(3));
        crate::start();
    });
}

/// The signal path of the rack's flows (wbs_plugin::path): which inputs each bus sums and at what settings.
fn hop(flow: &str) -> Option<wbs_plugin::path::Hop> {
    use wbs_plugin::path::Hop;
    if !flow.starts_with("wbs-premix-") {
        return None;
    }
    let st = crate::status();
    let db = |v: &serde_json::Value| format!("{:+.1} dB", v.as_f64().unwrap_or(0.0));
    for (id, m) in st["mixers"].as_object()? {
        for bus in ["a", "b"] {
            if crate::out_id(id, bus) != flow {
                continue;
            }
            let mut h = Hop::new();
            let mut on = Vec::new();
            for (k, i) in m["inputs"].as_array()?.iter().enumerate() {
                let f = i["flow"].as_str().unwrap_or("");
                if f.is_empty() || !i[bus].as_bool().unwrap_or(false) {
                    continue;
                }
                h = h.flow(f);
                on.push(format!("INPUT {} SENSITIVITY {} MIXER LEVEL {}", k + 1, db(&i["sens_db"]), db(&i["level_db"])));
            }
            let what = if on.is_empty() { "no input assigned".to_string() } else { on.join(", ") };
            return Some(h.step(format!("{id} 4x2 Pre-Mixer: {what}, summed onto bus {}", bus.to_uppercase())));
        }
    }
    for bus in ["a", "b"] {
        if crate::master_id(bus) != flow {
            continue;
        }
        let c = &st["master"][bus];
        let b = bus.to_uppercase();
        let lvl = db(&c["level_db"]);
        return Some(if c["source"] == "ext" {
            Hop::new().flow(c["ext"].as_str().unwrap_or("")).step(format!("M457A Pre-Mixer Master {b}: EXTERNAL input, MASTER LEVEL {lvl}"))
        } else {
            Hop::new()
                .flow(crate::out_id("M457", bus))
                .flow(crate::out_id("M457.2", bus))
                .step(format!("M457A Pre-Mixer Master {b}: MIX of the two M457 bus {b}s, MASTER LEVEL {lvl}"))
        });
    }
    None
}
