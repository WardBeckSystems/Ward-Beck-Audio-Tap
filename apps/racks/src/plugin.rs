// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The FILTERS / DYNAMICS racks plug in /api/racks and /api/racks/flows.

use wbs_plugin::reply::{loads_obj, unquote_plus};
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct RacksPlugin;

impl Plugin for RacksPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "racks"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }

    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        match path {
            "/api/racks" => Some(Ok(json_reply(&crate::status()))),
            "/api/racks/flows" => Some(Ok(json_reply(&crate::flows()))),
            // one module by URL (the SDP's a=x-wbs-control): GET /api/racks/M462B.2?on=true&lf_gain_db=3 sets what the
            // query names (on, source, key, key_db; anything else a setting) and answers the module
            p if p.starts_with("/api/racks/") && p.len() > "/api/racks/".len() => Some(by_url(&p["/api/racks/".len()..], query)),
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

/// GET /api/racks/<id>?<settings>: the query as POST /api/racks would take it.
fn by_url(id: &str, query: &str) -> RouteResult {
    use serde_json::{Map, Value};
    let id = unquote_plus(id);
    let mut d = Map::new();
    let mut set = Map::new();
    for part in query.split('&').filter(|p| !p.is_empty()) {
        let (k, v) = part.split_once('=').unwrap_or((part, ""));
        let (k, v) = (unquote_plus(k), unquote_plus(v));
        let val = match v.as_str() {
            "true" | "on" => Value::Bool(true),
            "false" | "off" => Value::Bool(false),
            _ => v.parse::<f64>().ok().and_then(|x| serde_json::Number::from_f64(x).map(Value::Number)).unwrap_or(Value::String(v.clone())),
        };
        match k.as_str() {
            "source" | "key" => { d.insert(k, Value::String(v)); }
            "on" | "key_db" => { d.insert(k, val); }
            _ => { set.insert(k, val); }
        }
    }
    if !set.is_empty() {
        d.insert("settings".into(), Value::Object(set));
    }
    d.insert("id".into(), Value::String(id));
    crate::post(&d).map(|v| json_reply(&v))
}

/// "/api/racks/M462B.2?on=true&lf_gain_db=3": the URL that sets module `id` to what it is now.
fn control_url(id: &str, on: bool, settings: Option<&serde_json::Map<String, serde_json::Value>>) -> String {
    let q = |t: &str| t.bytes().map(|b| match b {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
        b => format!("%{b:02X}"),
    }).collect::<String>();
    let mut url = format!("/api/racks/{}?on={on}", q(id));
    for (k, v) in settings.into_iter().flatten() {
        let v = match v {
            serde_json::Value::String(s) => s.clone(),
            v => v.to_string(),
        };
        url.push_str(&format!("&{}={}", q(k), q(&v)));
    }
    url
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
    Some(h.step(what).control(control_url(id, on, m["settings"].as_object())))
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
