// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! The FILTERS / DYNAMICS racks plug in /api/racks and /api/racks/flows.

use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct RacksPlugin;

impl Plugin for RacksPlugin {
    fn name(&self) -> &'static str {
        "racks"
    }

    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/racks" => Some(Ok(json_reply(&crate::status()))),
            "/api/racks/flows" => Some(Ok(json_reply(&crate::flows()))),
            _ => None,
        }
    }

    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/racks" => Some(loads_obj(body).and_then(|d| crate::post(&d)).map(|v| json_reply(&v))),
            _ => None,
        }
    }
}

/// Plug the racks' modules into the host.
pub fn plug() {
    wbs_plugin::register(&RacksPlugin);
    wbs_plugin::path::provide(hop);
    // the racks' modules receive again once the MXL engine is up
    std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_secs(3));
        crate::start();
    });
}

/// The signal path of a rack module's output (wbs_plugin::path): its receiver, then the module and its settings.
fn hop(flow: &str) -> Option<wbs_plugin::path::Hop> {
    use wbs_plugin::path::Hop;
    if !flow.starts_with("wbs-rack-") {
        return None;
    }
    let st = crate::status();
    let (id, m) = st["racks"].as_object()?.iter().find(|(id, _)| crate::out_flow_id(id) == flow)?;
    let model = m["module"].as_str().unwrap_or(id.split('.').next().unwrap_or(id));
    let name = st["modules"].as_array().and_then(|v| v.iter().find(|x| x["id"] == model)).and_then(|x| x["name"].as_str()).unwrap_or("");
    let num = |v: &serde_json::Value| match v.as_f64() {
        Some(x) if x.fract().abs() < 1e-9 => format!("{x:.0}"),
        Some(x) => format!("{x:.1}"),
        None => v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string()),
    };
    let set = m["settings"].as_object().map(|o| o.iter().map(|(k, v)| setting(k, &num(v))).collect::<Vec<_>>().join(", ")).unwrap_or_default();
    let on = m["on"].as_bool().unwrap_or(false);
    let mut h = Hop::new().flow(m["source"].as_str().unwrap_or(""));
    let key = m["key"].as_str().unwrap_or("");
    if !key.is_empty() {
        h = h.flow(key);
    }
    let what = format!(
        "{id}{} {}{}{}",
        if name.is_empty() { String::new() } else { format!(" {name}") },
        if on { "IN" } else { "OUT (bypassed)" },
        if set.is_empty() || !on { String::new() } else { format!(": {set}") },
        if key.is_empty() { String::new() } else { " (keyed by the second input)".to_string() }
    );
    Some(h.step(what))
}

/// One setting in words: "lf_gain_db" 3 → "LF GAIN +3 dB", "eq_in" true → "EQ IN on".
fn setting(k: &str, v: &str) -> String {
    let (name, unit) = [("_db", " dB"), ("_hz", " Hz"), ("_ms", " ms"), ("_s", " s")]
        .iter()
        .find_map(|(sfx, u)| k.strip_suffix(sfx).map(|n| (n, *u)))
        .unwrap_or((k, ""));
    let v = match v {
        "true" => "on".to_string(),
        "false" => "off".to_string(),
        v if unit == " dB" && !v.starts_with('-') && v != "0" => format!("+{v}"),
        v => v.to_string(),
    };
    format!("{} {v}{unit}", name.replace('_', " ").to_uppercase())
}
