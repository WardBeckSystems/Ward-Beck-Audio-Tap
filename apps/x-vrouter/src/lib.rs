// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The VIDEO ROUTER bucket of MXL (Media eXchange Layer) VIDEO (XTM.WBSps.ca#196): route video flows the way the audio ROUTER routes sound,
//! with NMOS (Networked Media Open Specifications) IS-05 and the MXL transport (AMWA (Advanced Media Workflow Association) BCP-007-03). Control only: no picture; the receivers keep theirs.
//!
//! Three modules, one plugin (`vrouter`):
//! - X740 VIDEO X/Y: a destination (an MXL receiver, by room), a source (a video flow of any MXL domain here), TAKE, and
//!   FOLLOW (video + audio in one take: the audio twins of catalog.rs). SPOG (Like.audio SPOG)'s routing-core `take()`, done as an
//!   IS-05 PATCH of the receiver's `staged` with `activate_immediate`.
//! - X741 SALVOS: eight memories of every MXL route; FIRE stages them all for one TAI (International Atomic Time) time (salvo.rs).
//! - X742 FABRIC MIRRORS: the mxl-fabrics-agent of this host and its peers: LINK, LAG, MIRROR EAGER / LAZY (fabric.rs).
//!
//! The lists come from the other plugins through the plugin API (Application Programming Interface), never their crates: the receivers and their
//! Connection APIs from the IS-04 rack (GET /api/is04: the Tap's own registry or the facility's), the flows from the
//! MXL engine (GET /api/mxl). They are read only while a face asks (lazy: 10 s after the last GET), each 3 s.
//!
//! API:
//! - GET  /api/vrouter: {follow, schedule_s, `dest`, source, `dests`: [{id, label, alias, room, kind, twin, routed}],
//!   sources: [{flow_id, domain_id, label, twin}], salvos: [null | {name, takes, stored_at}] × 8, pending, last, reading}
//! - POST /api/vrouter: {`dest`: id} | {source: flow_id} (the presets) | {follow: boolean} | {schedule_s: 0…60}
//!   | {take: true} (the presets) | {take: {`dest`, source, follow?}} | {store: n, name?} | {fire: n} | {clear: n}
//!   | {alias: {id, name}}
//! - GET  /api/vrouter/fabric: {agent, ok, error, rows: [{host_id, me, up, link_up, link_error, lag_ms, replications,
//!   mode, api}]}
//! - POST /api/vrouter/fabric: {agent: "host[:port]"} | {mode: "eager" | "lazy", host_id}
//!
//! Files: catalog.rs (the lists), salvo.rs, fabric.rs, store.rs (vrouter.json), plugin.rs. The PATCH is the shared
//! IS-05 writer (utils/is05-writer, crate wbs-is05-writer, also the MULTIVIEWER's), re-exported here as `is05`.

pub mod catalog;
pub mod fabric;
/// The shared IS-05 writer (utils/is05-writer). Why: one copy for the VIDEO ROUTER and the MULTIVIEWER (XTM.WBSps.ca#197).
pub use wbs_is05_writer as is05;
mod plugin;
pub mod salvo;
mod store;
#[cfg(test)]
mod tests;

pub use plugin::plug;

use catalog::{Destination, Source};
use is05::Tai;
use salvo::{Salvo, SALVOS};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The longest SCHEDULE, in seconds. Why: the orange knob's range.
pub const SCHEDULE_MAXIMUM_SECONDS: f64 = 60.0;
/// The lists are read again after this time. Why: the face shows a live state.
const FRESH: Duration = Duration::from_secs(3);
/// The fabric is read again after this time. Why: the LAG readout moves.
const FABRIC_FRESH: Duration = Duration::from_secs(1);
/// Nothing is read when no GET asked for this long. Why: no read while the bucket is off screen.
const WANTED_FOR: Duration = Duration::from_secs(10);
/// The most receivers whose active state is read. Why: a big facility must not stall the reader.
const READ_MAXIMUM: usize = 96;

/// The state of the bucket. Why: the API, the worker and the parameters share it through one mutex.
#[derive(Default)]
pub(crate) struct State {
    pub follow: bool,
    pub schedule_seconds: f64,
    /// the fabrics agent of this host ("" none)
    pub agent: String,
    /// receiver id → the user's yellow name
    pub aliases: BTreeMap<String, String>,
    pub salvos: Vec<Option<Salvo>>,
    /// the presets: the destination and the source TAKE routes
    pub destination: String,
    pub source: String,
    pub destinations: Vec<Destination>,
    pub sources: Vec<Source>,
    /// receiver id → the tail of its format, read once
    pub formats: HashMap<String, String>,
    /// receiver id → (domain, flow) it takes now
    pub routed: HashMap<String, (String, String)>,
    pub fabric: Value,
    pub last: Value,
    pub pending: Value,
    pub asked: Option<Instant>,
    pub fabric_asked: Option<Instant>,
    pub read_at: Option<Instant>,
    pub fabric_at: Option<Instant>,
    pub reading: bool,
}

/// Locks the one state (loaded from vrouter.json the first time). Why: a poisoned lock is used as it is.
pub(crate) fn lock() -> MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(store::load())).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Gives Unix seconds now. Why: when a salvo was stored.
fn unix_seconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|since_epoch| since_epoch.as_secs()).unwrap_or(0)
}

/// Gives a plugin's GET answer as JSON (JavaScript Object Notation) (Null when no plugin answers). Why: the lists come from /api/is04 and /api/mxl.
fn plugin_get(path: &str, query: &str) -> Value {
    match wbs_plugin::route_get(path, query) {
        Some(Ok(wbs_plugin::Reply::Json(_, b))) => serde_json::from_slice(&b).unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

/// Gives every row of one IS-04 kind, page by page (200 a page, 10 pages at most). Why: the lists are whole.
fn is04_rows(kind: &str) -> Vec<Value> {
    let mut out = Vec::new();
    let mut page = 0;
    loop {
        let answer = plugin_get("/api/is04", &format!("kind={kind}&rows=200&{kind}={page}"));
        let of_kind = &answer["kinds"][kind];
        out.extend(of_kind["rows"].as_array().cloned().unwrap_or_default());
        page += 1;
        if page >= of_kind["pages"].as_u64().unwrap_or(1) as usize || page >= 10 {
            break;
        }
    }
    out
}

/// Forgets the formats of the receivers that `rows` no longer has. Why: a node with new ids at each start must not fill
/// the memory.
fn keep_listed(formats: &mut HashMap<String, String>, rows: &[Value]) {
    let listed: std::collections::HashSet<&str> = rows.iter().filter_map(|row| row["id"].as_str()).collect();
    formats.retain(|id, _| listed.contains(id.as_str()));
}

/// Reads the lists again: the MXL receivers, their rooms and formats (IS-04), the flows (MXL), and what each receiver
/// takes now (GET active). Why: the worker calls it each 3 s while the face asks.
fn refresh() {
    let rows = is04_rows("receivers");
    let devices: HashMap<String, String> = is04_rows("devices")
        .iter()
        .filter_map(|device| Some((device["id"].as_str()?.to_string(), device["label"].as_str().unwrap_or("").to_string())))
        .collect();
    let mut formats = lock().formats.clone();
    for row in rows.iter().filter(|row| catalog::tail(row["transport"].as_str().unwrap_or("")) == "mxl") {
        let Some(id) = row["id"].as_str() else { continue };
        if !formats.contains_key(id) {
            let answer = plugin_get("/api/is04", &format!("kind=receivers&rows=1&open=receivers/{id}"));
            if let Some(format) = answer["open"]["json"]["format"].as_str() {
                formats.insert(id.to_string(), catalog::tail(format).to_string());
            }
        }
    }
    keep_listed(&mut formats, &rows);
    let destinations = catalog::destinations_from(&rows, &formats, &devices);
    let sources = catalog::sources_from_mxl(&plugin_get("/api/mxl", ""));
    let agent_client = is05::agent();
    let mut routed = HashMap::new();
    for entry in destinations.iter().filter(|entry| entry.kind == "video" || entry.kind == "audio").take(READ_MAXIMUM) {
        if let Ok(active) = is05::get_json(&agent_client, &is05::receiver_url(&entry.connection, &entry.id, "active")) {
            if let Some(route) = is05::routed(&active) {
                routed.insert(entry.id.clone(), route);
            }
        }
    }
    let mut state = lock();
    state.formats = formats;
    state.destinations = destinations;
    state.sources = sources;
    state.routed = routed;
    state.read_at = Some(Instant::now());
    state.reading = false;
}

/// Starts the reader thread. Why: GET must not wait for the network; it gives what the reader last read.
pub fn start() {
    wbs_plugin::spawn_named("vrouter-read", || {
        while !wbs_common::is_shutting_down() {
            std::thread::sleep(Duration::from_millis(300));
            let (lists, fabric_due, agent) = {
                let mut state = lock();
                let wanted = |time: Option<Instant>| time.is_some_and(|time| time.elapsed() < WANTED_FOR);
                let due = |time: Option<Instant>, fresh: Duration| time.is_none_or(|time| time.elapsed() >= fresh);
                if state.pending["at_unix_ms"].as_u64().is_some_and(|at| at + 1000 < unix_seconds() * 1000) {
                    state.pending = Value::Null;
                }
                (wanted(state.asked) && due(state.read_at, FRESH), wanted(state.fabric_asked) && due(state.fabric_at, FABRIC_FRESH), state.agent.clone())
            };
            if lists {
                refresh();
            }
            if fabric_due {
                let fabric_reply = fabric::read(&agent);
                let mut state = lock();
                state.fabric = fabric_reply;
                state.fabric_at = Some(Instant::now());
            }
        }
    });
}

/// Gives the reply of GET /api/vrouter from the state. Why: status() and every POST answer it.
pub(crate) fn reply(state: &State) -> Value {
    let label_of = |flow: &str| state.sources.iter().find(|source| source.flow_id == flow).map(|source| source.label.clone()).unwrap_or_else(|| flow.to_string());
    let destinations: Vec<Value> = state
        .destinations
        .iter()
        .map(|entry| {
            let routed = state.routed.get(&entry.id).map(|(domain, flow_id)| json!({ "flow_id": flow_id, "domain_id": domain, "label": label_of(flow_id) }));
            let twin = (entry.kind == "video").then(|| catalog::audio_twin_receiver(&state.destinations, entry).map(|audio| audio.id.clone())).flatten();
            json!({ "id": entry.id, "label": entry.label, "alias": state.aliases.get(&entry.id), "room": entry.room, "kind": entry.kind, "twin": twin, "routed": routed })
        })
        .collect();
    let sources: Vec<Value> = state
        .sources
        .iter()
        .filter(|source| source.video())
        .map(|source| json!({ "flow_id": source.flow_id, "domain_id": source.domain_id, "label": source.label, "twin": catalog::audio_twin_flow(&state.sources, source).map(|audio| audio.flow_id.clone()) }))
        .collect();
    let salvos: Vec<Value> = (0..SALVOS).map(|index| state.salvos.get(index).cloned().flatten().map_or(Value::Null, |salvo| salvo.json(false))).collect();
    json!({
        "follow": state.follow, "schedule_s": state.schedule_seconds, "dest": state.destination, "source": state.source,
        "dests": destinations, "sources": sources, "salvos": salvos, "pending": state.pending, "last": state.last,
        "reading": state.reading || state.read_at.is_none(),
    })
}

/// GET /api/vrouter. Marks the lists as asked for (the reader reads while they are). Why: the face polls it.
pub fn status() -> Value {
    let mut state = lock();
    if state.asked.is_none() {
        state.reading = true;
    }
    state.asked = Some(Instant::now());
    reply(&state)
}

/// GET /api/vrouter/fabric. Marks the fabric as asked for. Why: the FABRIC MIRRORS face polls it.
pub fn fabric_status() -> Value {
    let mut state = lock();
    state.fabric_asked = Some(Instant::now());
    let mut fabric_reply = if state.fabric.is_null() { json!({ "agent": state.agent, "ok": false, "error": null, "rows": [] }) } else { state.fabric.clone() };
    fabric_reply["agent"] = json!(state.agent);
    fabric_reply
}

/// Routes `flow` to receiver `dest` now; with `follow`, the audio twin of the flow to the audio twin of the receiver
/// in the same take. Gives {video, audio, note}. Why: TAKE.
pub fn take(destination: &str, flow: &str, follow: bool) -> Result<Value, String> {
    // With no page open the lists are not read (FRESH, WANTED_FOR): a take from a machine reads them first.
    let read_first = {
        let state = lock();
        let known = state.destinations.iter().any(|entry| entry.id == destination) && state.sources.iter().any(|entry| entry.flow_id == flow);
        !known && state.read_at.is_none_or(|read_at| read_at.elapsed() >= FRESH)
    };
    if read_first {
        refresh();
    }
    let (receiver_entry, source, twin) = {
        let state = lock();
        let receiver_entry = state.destinations.iter().find(|receiver_entry| receiver_entry.id == destination).cloned().ok_or("NO SUCH DESTINATION")?;
        let source = state.sources.iter().find(|candidate| candidate.flow_id == flow).cloned().ok_or("NO SUCH SOURCE")?;
        if !source.video() {
            return Err("ONLY VIDEO FLOWS".into());
        }
        // An ancillary data flow (video/smpte291) goes to a data receiver, a picture to a video receiver.
        let wanted = if source.ancillary() { "data" } else { "video" };
        if !receiver_entry.kind.is_empty() && receiver_entry.kind != wanted {
            return Err(format!("{} IS NOT A {} RECEIVER", receiver_entry.label, wanted.to_uppercase()));
        }
        let follow = follow && !source.ancillary();
        let twin = if follow {
            catalog::audio_twin_receiver(&state.destinations, &receiver_entry).cloned().zip(catalog::audio_twin_flow(&state.sources, &source).cloned())
        } else {
            None
        };
        (receiver_entry, source, twin)
    };
    let follow = follow && !source.ancillary();
    let agent_client = is05::agent();
    is05::patch(&agent_client, &is05::receiver_url(&receiver_entry.connection, &receiver_entry.id, "staged"), &is05::route_body(&source.domain_id, &source.flow_id, None)).map_err(|(_, error)| error)?;
    let mut out = json!({ "video": { "rx": receiver_entry.id, "label": receiver_entry.label, "flow_id": source.flow_id, "source": source.label } });
    let mut state = lock();
    state.routed.insert(receiver_entry.id.clone(), (source.domain_id.clone(), source.flow_id.clone()));
    drop(state);
    if follow {
        match twin {
            Some((receiver, audio_flow)) => match is05::patch(&agent_client, &is05::receiver_url(&receiver.connection, &receiver.id, "staged"), &is05::route_body(&audio_flow.domain_id, &audio_flow.flow_id, None)) {
                Ok(_) => {
                    out["audio"] = json!({ "rx": receiver.id, "label": receiver.label, "flow_id": audio_flow.flow_id, "source": audio_flow.label });
                    lock().routed.insert(receiver.id, (audio_flow.domain_id, audio_flow.flow_id));
                }
                Err((_, error)) => out["note"] = json!(format!("AUDIO: {error}")),
            },
            None => out["note"] = json!("NO AUDIO TWIN: VIDEO ONLY"),
        }
    }
    Ok(out)
}

/// Gives a salvo number 1 … 8 from a JSON value, as an index. Why: store, fire and clear take one.
fn salvo_index(value: &Value) -> Result<usize, String> {
    value.as_u64().filter(|number| (1..=SALVOS as u64).contains(number)).map(|number| number as usize - 1).ok_or_else(|| format!("a salvo is 1 … {SALVOS}"))
}

/// POST /api/vrouter: sets the presets and the keys, takes, stores, fires. Gives the reply with `result`.
///
/// Why: the face, the IS-12 parameters and LOGIC all set the bucket through it. Everything is checked before a change.
pub fn post(fields: &Map<String, Value>) -> Result<Value, String> {
    let mut result = Value::Null;
    let take_request = fields.get("take").cloned();
    {
        let mut state = lock();
        if let Some(value) = fields.get("follow") {
            state.follow = value.as_bool().ok_or("follow is true or false")?;
        }
        if let Some(value) = fields.get("schedule_s") {
            state.schedule_seconds = value.as_f64().ok_or("schedule_s is a number")?.clamp(0.0, SCHEDULE_MAXIMUM_SECONDS).round();
        }
        if let Some(value) = fields.get("dest") {
            state.destination = value.as_str().unwrap_or("").to_string();
        }
        if let Some(value) = fields.get("source") {
            state.source = value.as_str().unwrap_or("").to_string().replace("mxl:", "");
        }
        if let Some(value) = fields.get("alias") {
            let id = value["id"].as_str().ok_or("alias needs an id")?.to_string();
            let name: String = value["name"].as_str().unwrap_or("").trim().to_uppercase().chars().take(8).collect();
            if name.is_empty() { state.aliases.remove(&id); } else { state.aliases.insert(id, name); }
        }
        if let Some(value) = fields.get("clear") {
            let index = salvo_index(value)?;
            if state.salvos.len() < SALVOS { state.salvos.resize(SALVOS, None); }
            state.salvos[index] = None;
        }
        store::save(&state);
    }
    if let Some(request) = take_request {
        let (destination, source, follow) = {
            let state = lock();
            match &request {
                Value::Bool(true) => (state.destination.clone(), state.source.clone(), state.follow),
                Value::Object(chosen) => (
                    chosen.get("dest").and_then(Value::as_str).unwrap_or(&state.destination).to_string(),
                    chosen.get("source").and_then(Value::as_str).map(|flow| flow.replace("mxl:", "")).unwrap_or_else(|| state.source.clone()),
                    chosen.get("follow").and_then(Value::as_bool).unwrap_or(state.follow),
                ),
                _ => return Err("take is true or {dest, source, follow}".into()),
            }
        };
        if destination.is_empty() || source.is_empty() {
            return Err("PICK A DESTINATION AND A SOURCE".into());
        }
        result = take(&destination, &source, follow)?;
        lock().last = json!({ "take": result.clone() });
    }
    if let Some(value) = fields.get("store") {
        let index = salvo_index(value)?;
        let destinations: Vec<Destination> = lock().destinations.iter().filter(|entry| entry.kind == "video" || entry.kind == "audio").cloned().collect();
        let (takes, failed) = salvo::store(&is05::agent(), &destinations);
        let name = fields.get("name").and_then(Value::as_str).map(|text| text.trim().to_uppercase()).filter(|text| !text.is_empty()).unwrap_or_else(|| format!("SALVO {}", index + 1));
        let mut state = lock();
        if state.salvos.len() < SALVOS { state.salvos.resize(SALVOS, None); }
        result = json!({ "stored": takes.len(), "salvo": index + 1, "failed": failed });
        state.salvos[index] = Some(Salvo { name, takes, stored_at: unix_seconds() });
        state.last = json!({ "store": result.clone() });
        store::save(&state);
    }
    if let Some(value) = fields.get("fire") {
        let index = salvo_index(value)?;
        let (salvo, wait) = {
            let state = lock();
            (state.salvos.get(index).cloned().flatten().ok_or(format!("SALVO {} IS EMPTY", index + 1))?, state.schedule_seconds.max(salvo::LEAD_SECONDS))
        };
        let at = Tai::now().after(wait);
        let mut report = salvo::fire(&is05::agent(), &salvo, at);
        report["salvo"] = json!(index + 1);
        let mut state = lock();
        state.pending = json!({ "salvo": index + 1, "name": salvo.name, "at": report["at"], "at_unix_ms": report["at_unix_ms"] });
        state.last = json!({ "fire": report.clone() });
        result = report;
    }
    let mut out = reply(&lock());
    out["result"] = result;
    Ok(out)
}

/// POST /api/vrouter/fabric: the agent of this host, or a peer's mirror mode. Why: the FABRIC MIRRORS keys.
pub fn fabric_post(fields: &Map<String, Value>) -> Result<Value, String> {
    if let Some(value) = fields.get("agent") {
        let agent_base = fabric::base(value.as_str().unwrap_or(""));
        let mut state = lock();
        state.agent = agent_base;
        state.fabric = Value::Null;
        state.fabric_at = None;
        store::save(&state);
    }
    if let Some(mode) = fields.get("mode") {
        let host = fields.get("host_id").and_then(Value::as_str).unwrap_or("");
        let api = {
            let state = lock();
            state.fabric["rows"].as_array().into_iter().flatten().find(|row| row["host_id"].as_str() == Some(host) || (host.is_empty() && row["me"] == true)).and_then(|row| row["api"].as_str().map(str::to_string))
        };
        fabric::set_mode(&api.ok_or("NO SUCH PEER")?, mode.as_str().unwrap_or(""))?;
        lock().fabric_at = None;
    }
    Ok(fabric_status())
}

/// Gives the three devices of the plugin. Why: NMOS, BCP-008 and the circuit board list them.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let state = lock();
    let routes: Vec<String> = state.routed.values().map(|(_, flow)| flow.clone()).collect();
    vec![
        wbs_plugin::Device { id: "vrouter-xy".into(), label: "X740 VIDEO X/Y".into(), kind: "video-router".into(), on: !state.destinations.is_empty(), reads: routes, writes: vec![], endpoints: vec!["/api/vrouter".into()], extra: json!({ "destinations": state.destinations.len(), "sources": state.sources.iter().filter(|source| source.video()).count() }) },
        wbs_plugin::Device { id: "vrouter-salvos".into(), label: "X741 SALVOS".into(), kind: "salvo".into(), on: state.salvos.iter().any(Option::is_some), reads: vec![], writes: vec![], endpoints: vec!["/api/vrouter".into()], extra: json!({ "stored": state.salvos.iter().filter(|salvo| salvo.is_some()).count() }) },
        wbs_plugin::Device { id: "vrouter-fabric".into(), label: "X742 FABRIC MIRRORS".into(), kind: "fabric-agent".into(), on: state.fabric["ok"] == true, reads: vec![], writes: vec![], endpoints: vec!["/api/vrouter/fabric".into()], extra: json!({ "agent": state.agent }) },
    ]
}
