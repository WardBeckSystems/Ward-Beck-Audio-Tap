// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MULTIVIEWER bucket of MXL (Media eXchange Layer) VIDEO (XTM.WBSps.ca#197): lay out the monitor wall; the picture stays in the
//! multiviewer (mxl-multiviewer, github.com/LeeO86/mxl-multiviewer, Apache-2.0, its own container). Control only.
//!
//! Three modules, one plugin (`mv`, the multiviewer):
//! - X745 MV LAYOUT: the layout ring (the book's layouts and presets: 1, 2x2, 3x3, 4x4, 2+8, 1+5, 1+7, 2+6, 5x5 …) for
//!   the head picked, and STORE / RECALL 1-8 (memories WBS-1 … WBS-8 in the multiviewer's own book).
//! - X746 MV TILES: the tile ring 1 … 32, the source of the tile (an IS-05 PATCH of the multiviewer's input receiver n
//!   with the MXL transport, as for any receiver: the multiviewer has no source picker of its own), its UMD (Under-Monitor Display) label
//!   (manual text on the layout's tiles of that input; empty: back to the IS-04 label), the AUDIO BARS key.
//! - X747 MV TALLY IN: TSL (Television Systems Limited tally protocol) ON (TSL_ENABLE) and the UDP (User Datagram Protocol) port (TSL_UDP_PORT), which the TALLY bucket feeds (TSL 5.0,
//!   8910/8911). The multiviewer needs a restart for both; the reply says `restart`.
//!
//! The input receivers come from the multiviewer's /api/v1/info; their Connection API (Application Programming Interface) from the IS-04 rack (GET
//! /api/is04 through the plugin API), else the multiviewer's host on its NMOS (Networked Media Open Specifications) port. The flows' domains from the MXL
//! engine (GET /api/mxl). Read only while a face asks (10 s after the last GET), each second.
//!
//! API:
//! - GET  /api/mv: {url, nmos, ok, error, label, max_inputs, outputs, head, tile, layouts, layout, memories,
//!   tiles: [{input, umd, umd_text, umd_source, bars, shown, video, tally, tsl_lh, tsl_rh, tsl_text, alarm, alarms}], tsl,
//!   restart, reading, last}
//! - GET  /api/mv/keys: the keys alone (the parameter registry reads it; it does not wake the reader).
//! - POST /api/mv: {url: "host[:port]", nmos?} | {head: h} | {tile: n} | {layout: name} | {store: n} | {recall: n}
//!   | {route: {source: flow_id, domain?, tile?}} | {umd: {text, tile?}} | {bars: {on, tile?}} | {tsl: boolean}
//!   | {tsl_port: p}
//!
//! Files: multiviewer.rs (the multiviewer's API), store.rs (mv.json), plugin.rs. The PATCH is the shared IS-05 writer
//! (utils/is05-writer, crate wbs-is05-writer, also the VIDEO ROUTER's), re-exported here as `is05`.

/// The shared IS-05 writer (utils/is05-writer). Why: one copy for the MULTIVIEWER and the VIDEO ROUTER (XTM.WBSps.ca#197).
pub use wbs_is05_writer as is05;
pub mod multiviewer;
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
    pub read: Option<multiviewer::Read>,
    pub error: Option<String>,
    /// a setting changed that needs the multiviewer restarted
    pub restart: bool,
    pub last: Value,
    pub asked: Option<Instant>,
    pub read_at: Option<Instant>,
}

/// Locks the one state (loaded from mv.json the first time). Why: a poisoned lock is used as it is.
pub(crate) fn lock() -> MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(store::load())).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Gives a plugin's GET answer as JSON (JavaScript Object Notation) (Null when no plugin answers). Why: /api/is04 and /api/mxl.
fn plugin_get(path: &str, query: &str) -> Value {
    match wbs_plugin::route_get(path, query) {
        Some(Ok(wbs_plugin::Reply::Json(_, body))) => serde_json::from_slice(&body).unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

/// Reads the multiviewer now and keeps what it gave. Why: the worker, and each change (so the reply is fresh).
fn refresh() {
    let url = lock().url.clone();
    let read_result = multiviewer::read(&url);
    let mut state = lock();
    match read_result {
        Ok(read_result) => {
            state.read = Some(read_result);
            state.error = None;
        }
        Err(error) => {
            state.read = None;
            state.error = Some(error);
        }
    }
    state.read_at = Some(Instant::now());
}

/// Starts the reader thread. Why: GET must not wait for the network.
pub fn start() {
    wbs_plugin::spawn_named("mv-read", || {
        while !wbs_common::is_shutting_down() {
            std::thread::sleep(Duration::from_millis(250));
            let due = {
                let state = lock();
                state.asked.is_some_and(|moment| moment.elapsed() < WANTED_FOR) && state.read_at.is_none_or(|moment| moment.elapsed() >= FRESH)
            };
            if due {
                refresh();
            }
        }
    });
}

/// Gives the number of inputs (the multiviewer's, else 16 until it answers), at most 32. Why: the tile ring.
fn maximum_inputs(state: &State) -> u32 {
    state.read.as_ref().and_then(|reading| reading.information["max_inputs"].as_u64()).map_or(16, |count| (count as u32).clamp(1, multiviewer::MAXIMUM_INPUTS))
}

/// Gives the number of heads (1 … 4). Why: the head keys.
fn heads(state: &State) -> usize {
    state.read.as_ref().and_then(|reading| reading.information["outputs"].as_u64()).map_or(1, |count| (count as usize).clamp(1, 4))
}

/// Gives the reply of GET /api/mv from the state. Why: status() and every POST answer it.
pub(crate) fn reply(state: &State) -> Value {
    let empty = multiviewer::Read::default();
    let reading = state.read.as_ref().unwrap_or(&empty);
    let names = multiviewer::layout_names(&reading.book);
    let current_layout = multiviewer::head_layout(reading, state.head.max(1));
    let layout_document = multiviewer::layout(&reading.book, &current_layout).cloned().unwrap_or(Value::Null);
    let tiles: Vec<Value> = (1..=maximum_inputs(state))
        .map(|input_number| {
            let on = multiviewer::tiles_of(&layout_document, input_number);
            let first_tile = on.first().copied().cloned().unwrap_or(Value::Null);
            let input = reading.inputs.iter().find(|candidate| candidate["index"].as_u64() == Some(input_number as u64)).cloned().unwrap_or(Value::Null);
            let video = &input["video"];
            let umd_source = first_tile["umd_source"].as_str().unwrap_or("is04");
            let umd = match umd_source {
                "manual" => first_tile["umd_text"].as_str().unwrap_or("").to_string(),
                "tsl" => input["tsl_text"].as_str().unwrap_or("").to_string(),
                _ => video["label"].as_str().unwrap_or("").to_string(),
            };
            let alarm = input["alarms"].as_object().and_then(|alarms| alarms.iter().find(|(_, raised)| **raised == Value::Bool(true)).map(|(alarm_name, _)| alarm_name.replace('_', " ").to_uppercase()));
            // every raised alarm, by the multiviewer's own names: the X777 VIDEO SIGNAL PROBE reads them
            let alarms: Vec<&str> = input["alarms"].as_object().into_iter().flatten().filter(|(_, raised)| **raised == Value::Bool(true)).map(|(alarm_name, _)| alarm_name.as_str()).collect();
            json!({
                "input": input_number, "umd": umd, "umd_text": first_tile["umd_text"].as_str().unwrap_or(""), "umd_source": umd_source,
                "bars": first_tile["audio_bars"].as_bool().unwrap_or(false), "shown": !on.is_empty(),
                "video": if video.is_null() { Value::Null } else { json!({ "state": video["state"], "label": video["label"], "flow_id": video["flow_id"], "domain_id": video["domain_id"] }) },
                "tally": input["tally"], "tsl_lh": input["tsl_lh"], "tsl_rh": input["tsl_rh"], "tsl_text": input["tsl_text"], "alarm": alarm, "alarms": alarms,
            })
        })
        .collect();
    let memories: Vec<bool> = (1..=MEMORIES).map(|memory_number| names.contains(&multiviewer::memory_name(memory_number))).collect();
    json!({
        "url": state.url, "nmos": multiviewer::nmos_base(&state.url, &state.nmos), "ok": state.read.is_some(), "error": state.error,
        "label": reading.information["label"], "max_inputs": maximum_inputs(state), "outputs": heads(state), "head": state.head.max(1), "tile": state.tile.max(1),
        "layouts": names, "layout": current_layout, "memories": memories, "tiles": tiles, "tsl": multiviewer::tsl(&reading.configuration), "restart": state.restart,
        "reading": state.read_at.is_none(), "last": state.last,
    })
}

/// GET /api/mv. Marks the multiviewer as asked for. Why: the faces poll it.
pub fn status() -> Value {
    let mut state = lock();
    state.asked = Some(Instant::now());
    reply(&state)
}

/// GET /api/mv/keys: the head, the tile, the layout, the memories, TSL. Never wakes the reader. Why: the parameters.
pub fn keys() -> Value {
    let state = lock();
    let reply_value = reply(&state);
    json!({ "head": reply_value["head"], "tile": reply_value["tile"], "layout": reply_value["layout"], "memories": reply_value["memories"], "tsl": reply_value["tsl"]["enable"], "tsl_port": reply_value["tsl"]["udp_port"], "url": state.url })
}

/// Gives a number in 1 ..= maximum from a JSON value. Why: heads, tiles and memories are checked so.
fn number_in_range(value: &Value, maximum: usize, what: &str) -> Result<usize, String> {
    value.as_u64().filter(|number| (1..=maximum as u64).contains(number)).map(|number| number as usize).ok_or_else(|| format!("{what} is 1 … {maximum}"))
}

/// Gives the IS-05 Connection API of a receiver: the IS-04 rack's href, else the multiviewer's NMOS base.
fn connection_api_of(receiver: &str, fallback: &str) -> String {
    let rack_answer = plugin_get("/api/is04", &format!("kind=receivers&rows=1&open=receivers/{receiver}"));
    rack_answer["open"]["conn"].as_str().filter(|connection| !connection.is_empty()).map(str::to_string).unwrap_or_else(|| fallback.to_string())
}

/// Gives the domain of a flow from the MXL engine (GET /api/mxl), or "". Why: a route needs both ids.
fn domain_of(flow: &str) -> String {
    let mxl_answer = plugin_get("/api/mxl", "");
    for (key, domain) in mxl_answer["domains"].as_object().into_iter().flatten() {
        for flow_entry in domain["flows"].as_array().into_iter().flatten() {
            if flow_entry["flow_id"].as_str() == Some(flow) {
                return flow_entry["domain_id"].as_str().filter(|domain_id| !domain_id.is_empty()).or(domain["id"].as_str()).unwrap_or(key).to_string();
            }
        }
    }
    String::new()
}

/// Edits the layout the head shows: `set` on every tile of input `input_number`, then PUT it whole. Why: UMD and BARS.
fn edit_layout(input_number: u32, set: impl Fn(&mut Map<String, Value>)) -> Result<Value, String> {
    let (url, name, layout_document) = {
        let state = lock();
        let reading = state.read.as_ref().ok_or("NO MULTIVIEWER")?;
        let name = multiviewer::head_layout(reading, state.head.max(1));
        (state.url.clone(), name.clone(), multiviewer::layout(&reading.book, &name).cloned().ok_or("NO LAYOUT ON THIS HEAD")?)
    };
    let (layout_document, count) = multiviewer::edit_tiles(&layout_document, input_number, set);
    if count == 0 {
        return Err(format!("INPUT {input_number} IS NOT ON LAYOUT {name}"));
    }
    multiviewer::send(&url, "PUT", &format!("/api/v1/layouts/{}", multiviewer::percent_encode(&name)), &layout_document)?;
    Ok(json!({ "layout": name, "tiles": count }))
}

/// POST /api/mv. Why: the faces, the IS-12 parameters and LOGIC set the bucket through it.
pub fn post(body: &Map<String, Value>) -> Result<Value, String> {
    let mut result = Value::Null;
    {
        let mut state = lock();
        if let Some(value) = body.get("url") {
            state.url = multiviewer::base(value.as_str().unwrap_or(""), multiviewer::WEB_PORT);
            state.read = None;
            state.read_at = None;
            state.restart = false;
        }
        if let Some(value) = body.get("nmos") {
            state.nmos = value.as_str().unwrap_or("").trim().trim_end_matches('/').to_string();
        }
        if let Some(value) = body.get("head") {
            state.head = number_in_range(value, heads(&state), "head")?;
        }
        if let Some(value) = body.get("tile") {
            if !value.is_object() {
                state.tile = number_in_range(value, maximum_inputs(&state) as usize, "tile")? as u32;
            }
        }
        if state.head == 0 { state.head = 1; }
        if state.tile == 0 { state.tile = 1; }
        store::save(&state);
    }
    let (url, head, tile, input_count) = {
        let state = lock();
        (state.url.clone(), state.head, state.tile, maximum_inputs(&state))
    };
    let tile_of = |options: &Value| -> Result<u32, String> { options.get("tile").map_or(Ok(tile), |tile_value| number_in_range(tile_value, input_count as usize, "tile").map(|number| number as u32)) };
    if let Some(value) = body.get("layout") {
        let name = value.as_str().ok_or("layout is a name")?;
        result = multiviewer::send(&url, "PUT", &format!("/api/v1/outputs/{head}"), &json!({ "layout": name }))?;
    }
    if let Some(value) = body.get("store") {
        let number = number_in_range(value, MEMORIES, "memory")?;
        let layout_document = {
            let state = lock();
            let reading = state.read.as_ref().ok_or("NO MULTIVIEWER")?;
            multiviewer::layout(&reading.book, &multiviewer::head_layout(reading, head)).cloned().ok_or("NO LAYOUT ON THIS HEAD")?
        };
        let mut layout_document = layout_document;
        layout_document["name"] = json!(multiviewer::memory_name(number));
        multiviewer::send(&url, "PUT", &format!("/api/v1/layouts/{}", multiviewer::percent_encode(&multiviewer::memory_name(number))), &layout_document)?;
        result = json!({ "stored": number });
    }
    if let Some(value) = body.get("recall") {
        let number = number_in_range(value, MEMORIES, "memory")?;
        let has = lock().read.as_ref().is_some_and(|reading| multiviewer::layout_names(&reading.book).contains(&multiviewer::memory_name(number)));
        if !has {
            return Err(format!("MEMORY {number} IS EMPTY"));
        }
        multiviewer::send(&url, "PUT", &format!("/api/v1/outputs/{head}"), &json!({ "layout": multiviewer::memory_name(number) }))?;
        result = json!({ "recalled": number });
    }
    if let Some(options) = body.get("route") {
        let number = tile_of(options)?;
        let flow = options["source"].as_str().ok_or("route needs a source")?.replace("mxl:", "");
        let domain = options["domain"].as_str().map(str::to_string).filter(|candidate| !candidate.is_empty()).unwrap_or_else(|| domain_of(&flow));
        if domain.is_empty() {
            return Err("NO DOMAIN FOR THAT FLOW".into());
        }
        let (receiver, nmos) = {
            let state = lock();
            let reading = state.read.as_ref().ok_or("NO MULTIVIEWER")?;
            let receiver = reading.information["receivers"].as_array().into_iter().flatten().find(|candidate| candidate["input"].as_u64() == Some(number as u64)).and_then(|candidate| candidate["video"].as_str()).map(str::to_string);
            (receiver.ok_or(format!("NO RECEIVER FOR INPUT {number}"))?, multiviewer::nmos_base(&state.url, &state.nmos))
        };
        let connection = connection_api_of(&receiver, &nmos);
        is05::patch(&is05::agent(), &is05::receiver_url(&connection, &receiver, "staged"), &is05::route_body(&domain, &flow, None)).map_err(|(_, error)| error)?;
        result = json!({ "routed": number, "rx": receiver, "flow_id": flow, "domain_id": domain });
    }
    if let Some(options) = body.get("umd") {
        let number = tile_of(options)?;
        let text: String = options["text"].as_str().unwrap_or("").trim().to_uppercase().chars().take(32).collect();
        result = edit_layout(number, |tile_settings| {
            if text.is_empty() {
                tile_settings.insert("umd_source".into(), json!("is04"));
                tile_settings.insert("umd_text".into(), json!(""));
            } else {
                tile_settings.insert("umd_source".into(), json!("manual"));
                tile_settings.insert("umd_text".into(), json!(text));
            }
        })?;
    }
    if let Some(options) = body.get("bars") {
        let number = tile_of(options)?;
        let on = options["on"].as_bool().ok_or("bars needs on: true or false")?;
        result = edit_layout(number, |tile_settings| {
            tile_settings.insert("audio_bars".into(), json!(on));
        })?;
    }
    let mut settings = Map::new();
    if let Some(value) = body.get("tsl") {
        settings.insert("TSL_ENABLE".into(), json!(if value.as_bool().ok_or("tsl is true or false")? { "true" } else { "false" }));
    }
    if let Some(value) = body.get("tsl_port") {
        let port = value.as_u64().filter(|port| (1024..=65534).contains(port)).ok_or("tsl_port is 1024 … 65534")?;
        settings.insert("TSL_UDP_PORT".into(), json!(port.to_string()));
        settings.insert("TSL_TCP_PORT".into(), json!((port + 1).to_string()));
    }
    if !settings.is_empty() {
        let settings_answer = multiviewer::send(&url, "PUT", "/api/v1/config", &Value::Object(settings))?;
        if settings_answer["restart_required"].as_bool() != Some(false) {
            lock().restart = true;
        }
        result = settings_answer;
    }
    if !result.is_null() {
        lock().last = result.clone();
        refresh();
    }
    let mut reply_value = reply(&lock());
    reply_value["result"] = result;
    Ok(reply_value)
}

/// Gives the three devices of the plugin. Why: NMOS, BCP-008 and the circuit board list them.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let state = lock();
    let ok = state.read.is_some();
    let reads: Vec<String> = state.read.as_ref().map(|reading| reading.inputs.iter().filter_map(|input| input["video"]["flow_id"].as_str().map(str::to_string)).collect()).unwrap_or_default();
    let device = |id: &str, label: &str, kind: &str, reads: Vec<String>| wbs_plugin::Device { id: id.into(), label: label.into(), kind: kind.into(), on: ok, reads, writes: vec![], endpoints: vec!["/api/mv".into()], extra: json!({ "multiviewer": state.url }) };
    vec![device("mv-layout", "X745 MV LAYOUT", "multiviewer-layout", vec![]), device("mv-tiles", "X746 MV TILES", "multiviewer-tiles", reads), device("mv-tally", "X747 MV TALLY IN", "tsl-in", vec![])]
}
