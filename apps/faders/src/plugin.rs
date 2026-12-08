// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! The FADERS rack plugs in /api/faders.

use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct FadersPlugin;

impl Plugin for FadersPlugin {
    fn name(&self) -> &'static str {
        "faders"
    }

    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/faders" => Some(Ok(json_reply(&crate::status()))),
            _ => None,
        }
    }

    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/faders" => Some(loads_obj(body).and_then(|d| crate::post(&d)).map(|v| json_reply(&v))),
            _ => None,
        }
    }
}

/// Plug the faders into the host.
pub fn plug() {
    wbs_plugin::register(&FadersPlugin);
    wbs_plugin::path::provide(hop);
    // the rack receives and transmits once the MXL engine is up
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(3));
        crate::start();
    });
}

/// The signal path of the rack's three flows (wbs_plugin::path): every M470F that reaches the bus, with its settings.
fn hop(flow: &str) -> Option<wbs_plugin::path::Hop> {
    use wbs_plugin::path::Hop;
    let st = crate::status();
    // an insert's send: the strip's input (or the FILTER's output, into the COMPRESSOR), after SENSITIVITY
    if let Some(rest) = flow.strip_prefix("wbs-faders-") {
        for (w, kind) in crate::INSERTS.iter().enumerate() {
            if let Some(n) = rest.strip_prefix(&format!("{kind}-")).and_then(|n| n.parse::<usize>().ok()).filter(|n| (1..=crate::STRIPS).contains(n)) {
                let c = &st["channels"][n - 1];
                let ins = [c["filt"].as_bool().unwrap_or(false), c["comp"].as_bool().unwrap_or(false)];
                let feed = crate::insert_feed(n - 1, c["flow"].as_str().unwrap_or(""), ins, w);
                let sens = c["sens_db"].as_f64().unwrap_or(0.0);
                let what = if w == 0 { "FILTER" } else { "COMPRESSOR" };
                return Some(Hop::new().flow(feed).step(format!(
                    "M470F {} {n}: SENSITIVITY {sens:+.1} dB, {what} INSERT send to {}",
                    if c["stereo"].as_bool().unwrap_or(false) { "ST" } else { "CH" },
                    crate::insert_module(n - 1, w)
                )));
            }
        }
    }
    let bus = match flow {
        "wbs-faders-master" => "master",
        "wbs-faders-sub" => "sub",
        "wbs-faders-aux" => "aux",
        _ => return None,
    };
    let mut h = Hop::new();
    let mut strips = Vec::new();
    // SOLO in place: MASTER and SUB carry only the soloed strips (AUX untouched)
    let solo = bus != "aux" && st["channels"].as_array()?.iter().any(|c| c["solo"].as_bool().unwrap_or(false));
    for c in st["channels"].as_array()? {
        let f = c["flow"].as_str().unwrap_or("");
        if f.is_empty() || !c["on"].as_bool().unwrap_or(false) || (solo && !c["solo"].as_bool().unwrap_or(false)) {
            continue;
        }
        let n = c["ch"].as_u64().unwrap_or(0);
        let name = format!("M470F {} {n}", if c["stereo"].as_bool().unwrap_or(false) { "ST" } else { "CH" });
        let lvl = c["level_db"].as_f64().unwrap_or(0.0);
        let fader = if lvl <= crate::FADER_RANGE[0] { "fader OFF".to_string() } else { format!("fader {lvl:+.1} dB") };
        let pan = c["pan"].as_f64().unwrap_or(0.0);
        let pan = if pan.abs() < 0.01 { "pan centre".to_string() } else { format!("pan {}{:.0}%", if pan < 0.0 { "L" } else { "R" }, pan.abs() * 100.0) };
        let what = match bus {
            "master" => {
                let m: Vec<&str> = [("m1", "MASTER 1 (L)"), ("m2", "MASTER 2 (R)")].iter().filter(|(k, _)| c[*k].as_bool().unwrap_or(false)).map(|(_, t)| *t).collect();
                (!m.is_empty()).then(|| format!("{name}: {fader}, {pan}, CH ON, to {}", m.join(" and ")))
            }
            "sub" => {
                let s: Vec<String> = c["subs"].as_array()?.iter().enumerate().filter(|(_, v)| v.as_bool().unwrap_or(false)).map(|(k, _)| (k + 1).to_string()).collect();
                (!s.is_empty()).then(|| format!("{name}: {fader}, {pan}, CH ON, to SUB {}", s.join(", ")))
            }
            _ => {
                let a: Vec<String> = c["aux"].as_array()?.iter().enumerate()
                    .filter(|(_, a)| a["level_db"].as_f64().unwrap_or(-60.0) > -60.0)
                    .map(|(k, a)| format!("AUX {} {:+.1} dB {}", k + 1, a["level_db"].as_f64().unwrap_or(0.0), if a["pre"].as_bool().unwrap_or(false) { "pre fader" } else { "post fader" }))
                    .collect();
                (!a.is_empty()).then(|| format!("{name}: {fader}, CH ON, {}", a.join(", ")))
            }
        };
        if let Some(w) = what {
            // after its inserts: the signal comes back from the COMPRESSOR or FILTER module (their hops say the rest)
            let k = n as usize - 1;
            let ins = [c["filt"].as_bool().unwrap_or(false), c["comp"].as_bool().unwrap_or(false)];
            h = h.flow(crate::after_inserts(k, f, ins));
            strips.push(w);
        }
    }
    let out = match bus {
        "master" => "FADERS MASTER (MASTER 1 L, MASTER 2 R)",
        "sub" => "FADERS SUB 1-8 (pairs 1/2, 3/4, 5/6, 7/8, the pan between them)",
        _ => "FADERS AUX 1-4",
    };
    if strips.is_empty() {
        return Some(h.step(format!("{out}: nothing assigned")));
    }
    Some(h.step(strips.join("; ")).step(format!("Summed onto {out}{}", if solo { " (SOLO: the soloed strips only)" } else { "" })))
}
