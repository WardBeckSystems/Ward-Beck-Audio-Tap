// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MULTIVIEWER bucket of MXL VIDEO (XTM.WBSps.ca#197): lay out the monitor wall; the picture stays in the
//! multiviewer (mxl-multiviewer, github.com/LeeO86/mxl-multiviewer, Apache-2.0, its own container). Control only.
//!
//! Three modules, one plugin (`mv`):
//! - X745 MV LAYOUT: the layout ring (the book's layouts and presets: 1, 2x2, 3x3, 4x4, 2+8, 1+5, 1+7, 2+6, 5x5 …) for
//!   the head picked, and STORE / RECALL 1-8 (memories WBS-1 … WBS-8 in the multiviewer's own book).
//! - X746 MV TILES: the tile ring 1 … 32, the source of the tile (an IS-05 PATCH of the multiviewer's input receiver n
//!   with the MXL transport, as for any receiver: the multiviewer has no source picker of its own), its UMD label
//!   (manual text on the layout's tiles of that input; empty: back to the IS-04 label), the AUDIO BARS key.
//! - X747 MV TALLY IN: TSL ON (TSL_ENABLE) and the UDP port (TSL_UDP_PORT), which the TALLY bucket feeds (TSL 5.0,
//!   8910/8911). The multiviewer needs a restart for both; the reply says `restart`.
//!
//! The input receivers come from the multiviewer's /api/v1/info; their Connection API from the IS-04 rack (GET
//! /api/is04 through the plugin API), else the multiviewer's host on its NMOS port. The flows' domains from the MXL
//! engine (GET /api/mxl). Read only while a face asks (10 s after the last GET), each second.
//!
//! API:
//! - GET  /api/mv: {url, nmos, ok, error, label, max_inputs, outputs, head, tile, layouts, layout, memories,
//!   tiles: [{input, umd, umd_text, umd_source, bars, shown, video, tally, tsl_lh, tsl_rh, tsl_text, alarm}], tsl,
//!   restart, reading, last}
//! - GET  /api/mv/keys: the keys alone (the parameter registry reads it; it does not wake the reader).
//! - POST /api/mv: {url: "host[:port]", nmos?} | {head: h} | {tile: n} | {layout: name} | {store: n} | {recall: n}
//!   | {route: {source: flow_id, domain?, tile?}} | {umd: {text, tile?}} | {bars: {on, tile?}} | {tsl: bool}
//!   | {tsl_port: p}
//!
//! Files: mv.rs (the multiviewer's API), store.rs (mv.json), plugin.rs. The PATCH is the shared IS-05 writer
//! (utils/is05-writer, crate wbs-is05-writer, also the VIDEO ROUTER's), re-exported here as `is05`.

/// The shared IS-05 writer (utils/is05-writer). Why: one copy for the MULTIVIEWER and the VIDEO ROUTER (XTM.WBSps.ca#197).
pub use wbs_is05_writer as is05;
pub mod mv;
mod plugin;
mod store;
#[cfg(test)]
mod tests;

pub use plugin::plug;

use serde_json::{json, Map, Value};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// The memories. Why: STORE / RECALL 1-8.
pub const MEMORIES: usize = 8;
/// The multiviewer is read again after this time. Why: the tiles' state and tallies move.
const FRESH: Duration = Duration::from_secs(1);
/// Nothing is read when no GET asked for this long. Why: no read while the bucket is off screen.
const WANTED_FOR: Duration = Duration::from_secs(10);

/// The state of the bucket. Why: the API, the worker and the parameters share it through one mutex.
#[derive(Default)]
pub(crate) struct State {
    /// the multiviewer's web base ("" none)
    pub url: String,
    /// the IS-05 base set by hand ("" = IS-04, else the multiviewer's host :3262)
    pub nmos: String,
    pub head: usize,
    pub tile: u32,
    pub read: Option<mv::Read>,
    pub error: Option<String>,
    /// a setting changed that needs the multiviewer restarted
    pub restart: bool,
    pub last: Value,
    pub asked: Option<Instant>,
    pub read_at: Option<Instant>,
}

/// Locks the one state (loaded from mv.json the first time). Why: a poisoned lock is used as it is.
pub(crate) fn lock() -> MutexGuard<'static, State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(store::load())).lock().unwrap_or_else(|e| e.into_inner())
}

/// Gives a plugin's GET answer as JSON (Null when no plugin answers). Why: /api/is04 and /api/mxl.
fn plugin_get(path: &str, query: &str) -> Value {
    match wbs_plugin::route_get(path, query) {
        Some(Ok(wbs_plugin::Reply::Json(_, b))) => serde_json::from_slice(&b).unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

/// Reads the multiviewer now and keeps what it gave. Why: the worker, and each change (so the reply is fresh).
fn refresh() {
    let url = lock().url.clone();
    let r = mv::read(&url);
    let mut s = lock();
    match r {
        Ok(r) => {
            s.read = Some(r);
            s.error = None;
        }
        Err(e) => {
            s.read = None;
            s.error = Some(e);
        }
    }
    s.read_at = Some(Instant::now());
}

/// Starts the reader thread. Why: GET must not wait for the network.
pub fn start() {
    wbs_plugin::spawn_named("mv-read", || {
        while !wbs_common::is_shutting_down() {
            std::thread::sleep(Duration::from_millis(250));
            let due = {
                let s = lock();
                s.asked.is_some_and(|t| t.elapsed() < WANTED_FOR) && s.read_at.is_none_or(|t| t.elapsed() >= FRESH)
            };
            if due {
                refresh();
            }
        }
    });
}

/// Gives the number of inputs (the multiviewer's, else 16 until it answers), at most 32. Why: the tile ring.
fn max_inputs(s: &State) -> u32 {
    s.read.as_ref().and_then(|r| r.info["max_inputs"].as_u64()).map_or(16, |n| (n as u32).clamp(1, mv::MAX_INPUTS))
}

/// Gives the number of heads (1 … 4). Why: the head keys.
fn heads(s: &State) -> usize {
    s.read.as_ref().and_then(|r| r.info["outputs"].as_u64()).map_or(1, |n| (n as usize).clamp(1, 4))
}

/// Gives the reply of GET /api/mv from the state. Why: status() and every POST answer it.
pub(crate) fn reply(s: &State) -> Value {
    let empty = mv::Read::default();
    let r = s.read.as_ref().unwrap_or(&empty);
    let names = mv::layout_names(&r.book);
    let cur = mv::head_layout(r, s.head.max(1));
    let doc = mv::layout(&r.book, &cur).cloned().unwrap_or(Value::Null);
    let tiles: Vec<Value> = (1..=max_inputs(s))
        .map(|n| {
            let on = mv::tiles_of(&doc, n);
            let t = on.first().copied().cloned().unwrap_or(Value::Null);
            let input = r.inputs.iter().find(|i| i["index"].as_u64() == Some(n as u64)).cloned().unwrap_or(Value::Null);
            let v = &input["video"];
            let src = t["umd_source"].as_str().unwrap_or("is04");
            let umd = match src {
                "manual" => t["umd_text"].as_str().unwrap_or("").to_string(),
                "tsl" => input["tsl_text"].as_str().unwrap_or("").to_string(),
                _ => v["label"].as_str().unwrap_or("").to_string(),
            };
            let alarm = input["alarms"].as_object().and_then(|a| a.iter().find(|(_, x)| **x == Value::Bool(true)).map(|(k, _)| k.replace('_', " ").to_uppercase()));
            json!({
                "input": n, "umd": umd, "umd_text": t["umd_text"].as_str().unwrap_or(""), "umd_source": src,
                "bars": t["audio_bars"].as_bool().unwrap_or(false), "shown": !on.is_empty(),
                "video": if v.is_null() { Value::Null } else { json!({ "state": v["state"], "label": v["label"], "flow_id": v["flow_id"], "domain_id": v["domain_id"] }) },
                "tally": input["tally"], "tsl_lh": input["tsl_lh"], "tsl_rh": input["tsl_rh"], "tsl_text": input["tsl_text"], "alarm": alarm,
            })
        })
        .collect();
    let memories: Vec<bool> = (1..=MEMORIES).map(|n| names.contains(&mv::memory_name(n))).collect();
    json!({
        "url": s.url, "nmos": mv::nmos_base(&s.url, &s.nmos), "ok": s.read.is_some(), "error": s.error,
        "label": r.info["label"], "max_inputs": max_inputs(s), "outputs": heads(s), "head": s.head.max(1), "tile": s.tile.max(1),
        "layouts": names, "layout": cur, "memories": memories, "tiles": tiles, "tsl": mv::tsl(&r.config), "restart": s.restart,
        "reading": s.read_at.is_none(), "last": s.last,
    })
}

/// GET /api/mv. Marks the multiviewer as asked for. Why: the faces poll it.
pub fn status() -> Value {
    let mut s = lock();
    s.asked = Some(Instant::now());
    reply(&s)
}

/// GET /api/mv/keys: the head, the tile, the layout, the memories, TSL. Never wakes the reader. Why: the parameters.
pub fn keys() -> Value {
    let s = lock();
    let r = reply(&s);
    json!({ "head": r["head"], "tile": r["tile"], "layout": r["layout"], "memories": r["memories"], "tsl": r["tsl"]["enable"], "tsl_port": r["tsl"]["udp_port"], "url": s.url })
}

/// Gives a number in 1 ..= max from a JSON value. Why: heads, tiles and memories are checked so.
fn num(v: &Value, max: usize, what: &str) -> Result<usize, String> {
    v.as_u64().filter(|n| (1..=max as u64).contains(n)).map(|n| n as usize).ok_or_else(|| format!("{what} is 1 … {max}"))
}

/// Gives the IS-05 Connection API of a receiver: the IS-04 rack's href, else the multiviewer's NMOS base.
fn conn_of(rx: &str, fallback: &str) -> String {
    let d = plugin_get("/api/is04", &format!("kind=receivers&rows=1&open=receivers/{rx}"));
    d["open"]["conn"].as_str().filter(|c| !c.is_empty()).map(str::to_string).unwrap_or_else(|| fallback.to_string())
}

/// Gives the domain of a flow from the MXL engine (GET /api/mxl), or "". Why: a route needs both ids.
fn domain_of(flow: &str) -> String {
    let mx = plugin_get("/api/mxl", "");
    for (key, d) in mx["domains"].as_object().into_iter().flatten() {
        for f in d["flows"].as_array().into_iter().flatten() {
            if f["flow_id"].as_str() == Some(flow) {
                return f["domain_id"].as_str().filter(|s| !s.is_empty()).or(d["id"].as_str()).unwrap_or(key).to_string();
            }
        }
    }
    String::new()
}

/// Edits the layout the head shows: `set` on every tile of input `n`, then PUT it whole. Why: UMD and BARS.
fn edit_layout(n: u32, set: impl Fn(&mut Map<String, Value>)) -> Result<Value, String> {
    let (url, name, doc) = {
        let s = lock();
        let r = s.read.as_ref().ok_or("NO MULTIVIEWER")?;
        let name = mv::head_layout(r, s.head.max(1));
        (s.url.clone(), name.clone(), mv::layout(&r.book, &name).cloned().ok_or("NO LAYOUT ON THIS HEAD")?)
    };
    let (doc, count) = mv::edit_tiles(&doc, n, set);
    if count == 0 {
        return Err(format!("INPUT {n} IS NOT ON LAYOUT {name}"));
    }
    mv::send(&url, "PUT", &format!("/api/v1/layouts/{}", mv::enc(&name)), &doc)?;
    Ok(json!({ "layout": name, "tiles": count }))
}

/// POST /api/mv. Why: the faces, the IS-12 parameters and LOGIC set the bucket through it.
pub fn post(d: &Map<String, Value>) -> Result<Value, String> {
    let mut result = Value::Null;
    {
        let mut s = lock();
        if let Some(v) = d.get("url") {
            s.url = mv::base(v.as_str().unwrap_or(""), mv::WEB_PORT);
            s.read = None;
            s.read_at = None;
            s.restart = false;
        }
        if let Some(v) = d.get("nmos") {
            s.nmos = v.as_str().unwrap_or("").trim().trim_end_matches('/').to_string();
        }
        if let Some(v) = d.get("head") {
            s.head = num(v, heads(&s), "head")?;
        }
        if let Some(v) = d.get("tile") {
            if !v.is_object() {
                s.tile = num(v, max_inputs(&s) as usize, "tile")? as u32;
            }
        }
        if s.head == 0 { s.head = 1; }
        if s.tile == 0 { s.tile = 1; }
        store::save(&s);
    }
    let (url, head, tile, max) = {
        let s = lock();
        (s.url.clone(), s.head, s.tile, max_inputs(&s))
    };
    let tile_of = |o: &Value| -> Result<u32, String> { o.get("tile").map_or(Ok(tile), |t| num(t, max as usize, "tile").map(|n| n as u32)) };
    if let Some(v) = d.get("layout") {
        let name = v.as_str().ok_or("layout is a name")?;
        result = mv::send(&url, "PUT", &format!("/api/v1/outputs/{head}"), &json!({ "layout": name }))?;
    }
    if let Some(v) = d.get("store") {
        let n = num(v, MEMORIES, "memory")?;
        let doc = {
            let s = lock();
            let r = s.read.as_ref().ok_or("NO MULTIVIEWER")?;
            mv::layout(&r.book, &mv::head_layout(r, head)).cloned().ok_or("NO LAYOUT ON THIS HEAD")?
        };
        let mut doc = doc;
        doc["name"] = json!(mv::memory_name(n));
        mv::send(&url, "PUT", &format!("/api/v1/layouts/{}", mv::enc(&mv::memory_name(n))), &doc)?;
        result = json!({ "stored": n });
    }
    if let Some(v) = d.get("recall") {
        let n = num(v, MEMORIES, "memory")?;
        let has = lock().read.as_ref().is_some_and(|r| mv::layout_names(&r.book).contains(&mv::memory_name(n)));
        if !has {
            return Err(format!("MEMORY {n} IS EMPTY"));
        }
        mv::send(&url, "PUT", &format!("/api/v1/outputs/{head}"), &json!({ "layout": mv::memory_name(n) }))?;
        result = json!({ "recalled": n });
    }
    if let Some(o) = d.get("route") {
        let n = tile_of(o)?;
        let flow = o["source"].as_str().ok_or("route needs a source")?.replace("mxl:", "");
        let domain = o["domain"].as_str().map(str::to_string).filter(|x| !x.is_empty()).unwrap_or_else(|| domain_of(&flow));
        if domain.is_empty() {
            return Err("NO DOMAIN FOR THAT FLOW".into());
        }
        let (rx, nmos) = {
            let s = lock();
            let r = s.read.as_ref().ok_or("NO MULTIVIEWER")?;
            let rx = r.info["receivers"].as_array().into_iter().flatten().find(|x| x["input"].as_u64() == Some(n as u64)).and_then(|x| x["video"].as_str()).map(str::to_string);
            (rx.ok_or(format!("NO RECEIVER FOR INPUT {n}"))?, mv::nmos_base(&s.url, &s.nmos))
        };
        let conn = conn_of(&rx, &nmos);
        is05::patch(&is05::agent(), &is05::receiver_url(&conn, &rx, "staged"), &is05::route_body(&domain, &flow, None)).map_err(|(_, e)| e)?;
        result = json!({ "routed": n, "rx": rx, "flow_id": flow, "domain_id": domain });
    }
    if let Some(o) = d.get("umd") {
        let n = tile_of(o)?;
        let text: String = o["text"].as_str().unwrap_or("").trim().to_uppercase().chars().take(32).collect();
        result = edit_layout(n, |t| {
            if text.is_empty() {
                t.insert("umd_source".into(), json!("is04"));
                t.insert("umd_text".into(), json!(""));
            } else {
                t.insert("umd_source".into(), json!("manual"));
                t.insert("umd_text".into(), json!(text));
            }
        })?;
    }
    if let Some(o) = d.get("bars") {
        let n = tile_of(o)?;
        let on = o["on"].as_bool().ok_or("bars needs on: true or false")?;
        result = edit_layout(n, |t| {
            t.insert("audio_bars".into(), json!(on));
        })?;
    }
    let mut cfg = Map::new();
    if let Some(v) = d.get("tsl") {
        cfg.insert("TSL_ENABLE".into(), json!(if v.as_bool().ok_or("tsl is true or false")? { "true" } else { "false" }));
    }
    if let Some(v) = d.get("tsl_port") {
        let p = v.as_u64().filter(|p| (1024..=65534).contains(p)).ok_or("tsl_port is 1024 … 65534")?;
        cfg.insert("TSL_UDP_PORT".into(), json!(p.to_string()));
        cfg.insert("TSL_TCP_PORT".into(), json!((p + 1).to_string()));
    }
    if !cfg.is_empty() {
        let r = mv::send(&url, "PUT", "/api/v1/config", &Value::Object(cfg))?;
        if r["restart_required"].as_bool() != Some(false) {
            lock().restart = true;
        }
        result = r;
    }
    if !result.is_null() {
        lock().last = result.clone();
        refresh();
    }
    let mut out = reply(&lock());
    out["result"] = result;
    Ok(out)
}

/// Gives the three devices of the plugin. Why: NMOS, BCP-008 and the circuit board list them.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let s = lock();
    let ok = s.read.is_some();
    let reads: Vec<String> = s.read.as_ref().map(|r| r.inputs.iter().filter_map(|i| i["video"]["flow_id"].as_str().map(str::to_string)).collect()).unwrap_or_default();
    let dev = |id: &str, label: &str, kind: &str, reads: Vec<String>| wbs_plugin::Device { id: id.into(), label: label.into(), kind: kind.into(), on: ok, reads, writes: vec![], endpoints: vec!["/api/mv".into()], extra: json!({ "multiviewer": s.url }) };
    vec![dev("mv-layout", "X745 MV LAYOUT", "multiviewer-layout", vec![]), dev("mv-tiles", "X746 MV TILES", "multiviewer-tiles", reads), dev("mv-tally", "X747 MV TALLY IN", "tsl-in", vec![])]
}
