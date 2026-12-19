// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The client of mxl-multiviewer's HTTP API (github.com/LeeO86/mxl-multiviewer, Apache-2.0; its own container, web
//! port 8110). Control only: the multiviewer keeps its picture; this reads its state and sets its layouts and settings.
//!
//! What is used (its README "API" and SPECIFICATION §6–§8):
//! - GET /api/v1/info (label, max_inputs, outputs, receivers: [{input, video, audio}]), /api/v1/outputs (each head's
//!   layout), /api/v1/layouts (the book: {active, layouts: [...], heads}), /api/v1/inputs (each input's legs, TSL
//!   state, alarms), /api/v1/config ({settings: [{key, value, restart}]}).
//! - PUT /api/v1/outputs/{h} {"layout": name}: a head shows a layout of the book.
//! - PUT /api/v1/layouts/{name} (a whole layout document): STORE, and a tile's UMD text and audio bars.
//! - PUT /api/v1/config {"TSL_ENABLE": "true", "TSL_UDP_PORT": "8910"}: values are strings; TSL keys need a restart.
//!
//! Why a file of its own: the multiviewer's API is one job; lib.rs keeps the state and the bucket's rules.

use crate::is05;
use serde_json::{json, Map, Value};
use std::time::Duration;

/// The multiviewer's default web port. Why: "10.0.0.20" means :8110.
pub const WEB_PORT: u16 = 8110;
/// The multiviewer's default NMOS port (Node and Connection API). Why: the IS-05 base when the IS-04 rack has none.
pub const NMOS_PORT: u16 = 3262;
/// The most inputs a multiviewer has. Why: the tile ring is 1 … 32.
pub const MAX_INPUTS: u32 = 32;
/// The name of memory n (1 … 8) in the multiviewer's book. Why: STORE writes it, RECALL shows it.
pub fn memory_name(n: usize) -> String {
    format!("WBS-{n}")
}

/// Gives the base URL from what was typed (a host, host:port or a URL; lower case, no slash at the end).
/// Why: the dot keyboard types capitals and no scheme.
pub fn base(typed: &str, port: u16) -> String {
    let t = typed.trim().trim_end_matches('/').to_lowercase();
    if t.is_empty() {
        return String::new();
    }
    let s = if t.starts_with("http://") || t.starts_with("https://") { t } else { format!("http://{t}") };
    let host = s.split("://").nth(1).unwrap_or("").split('/').next().unwrap_or("");
    if host.contains(':') { s } else { format!("{s}:{port}") }
}

/// Gives the IS-05 Connection API to use: the one set, else the multiviewer's host on its NMOS port.
/// Why: the IS-04 rack's href wins (lib.rs); this is the fallback for a multiviewer with no registry.
pub fn nmos_base(url: &str, set: &str) -> String {
    if !set.is_empty() {
        return set.trim_end_matches('/').to_string();
    }
    let host = url.split("://").nth(1).unwrap_or("").split('/').next().unwrap_or("").split(':').next().unwrap_or("");
    if host.is_empty() { String::new() } else { format!("http://{host}:{NMOS_PORT}/x-nmos/connection/v1.1") }
}

/// %-encodes a layout name for a path ("2+8" → "2%2B8"). Why: the multiviewer's paths are percent-decoded.
pub fn enc(name: &str) -> String {
    name.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// What one read of the multiviewer gives. Why: lib.rs keeps it and makes the reply from it.
#[derive(Clone, Debug, Default)]
pub struct Read {
    pub info: Value,
    pub outputs: Vec<Value>,
    pub book: Value,
    pub inputs: Vec<Value>,
    /// setting key → value (strings)
    pub config: Map<String, Value>,
}

/// An agent with short timeouts. Why: a multiviewer that is down must not hold the reader for long.
fn quick() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout_connect(Duration::from_millis(800)).timeout(Duration::from_secs(2)).build()
}

/// Reads the multiviewer at `url`: info, outputs, the layout book, inputs, settings. Why: the worker, each second.
pub fn read(url: &str) -> Result<Read, String> {
    if url.is_empty() {
        return Err("NO MULTIVIEWER SET".into());
    }
    let a = quick();
    let api = format!("{url}/api/v1");
    let info = is05::get_json(&a, &format!("{api}/info"))?;
    let list = |v: Value, k: &str| v[k].as_array().cloned().or_else(|| v.as_array().cloned()).unwrap_or_default();
    let outputs = list(is05::get_json(&a, &format!("{api}/outputs")).unwrap_or(Value::Null), "outputs");
    let book = is05::get_json(&a, &format!("{api}/layouts")).unwrap_or(Value::Null);
    let inputs = list(is05::get_json(&a, &format!("{api}/inputs")).unwrap_or(Value::Null), "inputs");
    let mut config = Map::new();
    for s in is05::get_json(&a, &format!("{api}/config")).unwrap_or(Value::Null)["settings"].as_array().into_iter().flatten() {
        if let Some(k) = s["key"].as_str() {
            config.insert(k.to_string(), s["value"].clone());
        }
    }
    Ok(Read { info, outputs, book, inputs, config })
}

/// Sends `method` `path` with a JSON body to the multiviewer. Gives its answer, or "HTTP <code>: <error>".
/// Why: every change of this bucket is one PUT or POST.
pub fn send(url: &str, method: &str, path: &str, body: &Value) -> Result<Value, String> {
    let a = is05::agent();
    match a.request(method, &format!("{url}{path}")).set("Content-Type", "application/json").send_string(&body.to_string()) {
        Ok(r) => Ok(r.into_string().ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null)),
        Err(ureq::Error::Status(c, r)) => {
            let t = r.into_string().unwrap_or_default();
            let why = serde_json::from_str::<Value>(&t).ok().and_then(|v| v["error"].as_str().map(str::to_string)).unwrap_or(t);
            Err(format!("HTTP {c}: {}", why.chars().take(160).collect::<String>()))
        }
        Err(e) => Err(e.to_string()),
    }
}

/// Gives the names of the book's layouts, in its order. Why: the layout ring.
pub fn layout_names(book: &Value) -> Vec<String> {
    book["layouts"].as_array().into_iter().flatten().filter_map(|l| l["name"].as_str().map(str::to_string)).collect()
}

/// Gives the layout document named `name` from the book. Why: STORE copies it; UMD and BARS edit it.
pub fn layout<'a>(book: &'a Value, name: &str) -> Option<&'a Value> {
    book["layouts"].as_array()?.iter().find(|l| l["name"].as_str() == Some(name))
}

/// Gives the layout head `h` (1 …) shows: its output's `layout`, else the book's saved head, else the book's active.
pub fn head_layout(r: &Read, h: usize) -> String {
    r.outputs
        .iter()
        .find(|o| o["head"].as_u64() == Some(h as u64))
        .or_else(|| r.outputs.get(h.saturating_sub(1)))
        .and_then(|o| o["layout"].as_str())
        .or_else(|| r.book["heads"][h.to_string()].as_str())
        .or_else(|| r.book["active"].as_str())
        .unwrap_or("")
        .to_string()
}

/// Gives the layout's input tiles of input `n`. Why: a tile's UMD and bars live on the layout's tiles.
pub fn tiles_of(layout: &Value, n: u32) -> Vec<&Value> {
    layout["tiles"].as_array().into_iter().flatten().filter(|t| t["content"].as_str().unwrap_or("input") == "input" && t["input"].as_u64() == Some(n as u64)).collect()
}

/// Gives a copy of `layout` with `set` applied to every input tile of input `n`, and how many it changed.
/// Why: the UMD label and the audio bars key edit the head's layout, then PUT it whole.
pub fn edit_tiles(layout: &Value, n: u32, set: impl Fn(&mut Map<String, Value>)) -> (Value, usize) {
    let mut l = layout.clone();
    let mut count = 0;
    for t in l["tiles"].as_array_mut().into_iter().flatten() {
        if t["content"].as_str().unwrap_or("input") == "input" && t["input"].as_u64() == Some(n as u64) {
            if let Some(o) = t.as_object_mut() {
                set(o);
                count += 1;
            }
        }
    }
    (l, count)
}

/// Gives the TSL settings: {enable, udp_port, tcp_port}. Why: the TALLY IN module shows them.
pub fn tsl(config: &Map<String, Value>) -> Value {
    let s = |k: &str| config.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    json!({
        "enable": s("TSL_ENABLE") != "false" && !s("TSL_ENABLE").is_empty(),
        "udp_port": s("TSL_UDP_PORT").parse::<u32>().ok(),
        "tcp_port": s("TSL_TCP_PORT").parse::<u32>().ok(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bases_names_and_tiles() {
        assert_eq!(base("10.0.0.20", WEB_PORT), "http://10.0.0.20:8110");
        assert_eq!(base("MV1:9000/", WEB_PORT), "http://mv1:9000");
        assert_eq!(nmos_base("http://10.0.0.20:8110", ""), "http://10.0.0.20:3262/x-nmos/connection/v1.1");
        assert_eq!(nmos_base("http://x:1", "http://y:2/x-nmos/connection/v1.1/"), "http://y:2/x-nmos/connection/v1.1");
        assert_eq!(enc("2+8"), "2%2B8");
        assert_eq!(enc("WBS-1"), "WBS-1");
        let l = json!({"name": "2x2", "tiles": [
            {"id": "t1", "content": "input", "input": 1}, {"id": "t2", "content": "input", "input": 2},
            {"id": "c", "content": "clock"}, {"id": "t1b", "content": "input", "input": 1}]});
        assert_eq!(tiles_of(&l, 1).len(), 2);
        let (e, n) = edit_tiles(&l, 1, |t| { t.insert("umd_text".into(), json!("CAM 1")); });
        assert_eq!(n, 2);
        assert_eq!(e["tiles"][0]["umd_text"], "CAM 1");
        assert!(e["tiles"][1]["umd_text"].is_null());
        let mut c = Map::new();
        c.insert("TSL_ENABLE".into(), json!("true"));
        c.insert("TSL_UDP_PORT".into(), json!("8910"));
        assert_eq!(tsl(&c), json!({"enable": true, "udp_port": 8910, "tcp_port": null}));
    }
}
