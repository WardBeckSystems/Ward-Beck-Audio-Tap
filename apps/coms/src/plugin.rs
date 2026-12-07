// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! The COMS rack plugs in /api/coms.

use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct ComsPlugin;

impl Plugin for ComsPlugin {
    fn name(&self) -> &'static str {
        "coms"
    }

    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/coms" => Some(Ok(json_reply(&crate::status()))),
            _ => None,
        }
    }

    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/coms" => Some(loads_obj(body).and_then(|d| crate::post(&d)).map(|v| json_reply(&v))),
            _ => None,
        }
    }
}

/// Plug the COMS engine into the host.
pub fn plug() {
    wbs_plugin::register(&ComsPlugin);
    wbs_plugin::path::provide(hop);
    // the COMS engine receives again once the MXL engine is up
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(3));
        crate::start();
    });
}

/// The signal path of an intercom output (wbs_plugin::path): the matrix crosspoints onto it, or the IFB's program and
/// its interrupt.
fn hop(flow: &str) -> Option<wbs_plugin::path::Hop> {
    use wbs_plugin::path::Hop;
    let dst = flow.strip_prefix("wbs-coms-")?.to_ascii_uppercase();
    let st = crate::status();
    let rx = |k: &str| st["rx"][k]["flow"].as_str().unwrap_or("").to_string();
    // a matrix source: what feeds it
    let source = |h: Hop, s: &str| -> Hop {
        match s {
            "TALK" => h.flow(rx("op")).flow(rx("prod")),
            "PROGRAM" => h.flow(rx("program")),
            s if s.starts_with("LINE") => h.flow(rx(&s.to_ascii_lowercase())),
            s => h.flow(crate::ROUTER.iter().find(|(k, _)| *k == s).map(|(_, f)| *f).unwrap_or("")),
        }
    };
    if let Some(n) = dst.strip_prefix("IFB").and_then(|n| n.parse::<usize>().ok()) {
        let f = &st["ifb"][n - 1];
        let order: Vec<&str> = f["order"].as_array()?.iter().filter_map(|v| v.as_str()).filter(|s| !s.is_empty()).collect();
        let mut h = Hop::new().flow(rx(&format!("ifb{n}")));
        for b in &order {
            if crate::SOURCES.contains(b) {
                h = source(h, b);
            }
        }
        return Some(h.step(format!(
            "IFB {n}: program, interrupted by {} in that order, program ducked {:.0} dB while talk is heard",
            order.join(" then "),
            f["depth_db"].as_f64().unwrap_or(0.0).abs()
        )));
    }
    if !crate::DESTS.contains(&dst.as_str()) {
        return None;
    }
    let mut h = Hop::new();
    let mut on = Vec::new();
    for s in crate::SOURCES {
        let x = &st["xp"][format!("{s}>{dst}")];
        if x["on"].as_bool().unwrap_or(false) {
            h = source(h, s);
            on.push(format!("{s} {:+.1} dB", x["db"].as_f64().unwrap_or(0.0)));
        }
    }
    let talk = on.iter().any(|s| s.starts_with("TALK"));
    if talk {
        h = h.step(format!(
            "M451 talk: OPERATOR {}, PRODUCER {}, mic compressor threshold {:.0} dB, level {:+.1} dB",
            if st["op_talk"].as_bool().unwrap_or(false) { "keyed" } else { "off" },
            if st["prod_talk"].as_bool().unwrap_or(false) { "keyed" } else { "off" },
            st["threshold_db"].as_f64().unwrap_or(0.0),
            st["level_db"].as_f64().unwrap_or(0.0)
        ));
    }
    let what = if on.is_empty() { "no crosspoint made".to_string() } else { on.join(", ") };
    Some(h.step(format!("Intercom matrix onto {dst}: {what}, summed")))
}
