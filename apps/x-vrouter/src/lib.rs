// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The VIDEO ROUTER bucket of MXL VIDEO (XTM.WBSps.ca#196): route video flows the way the audio ROUTER routes sound,
//! with NMOS IS-05 and the MXL transport (AMWA BCP-007-03). Control only: no picture; the receivers keep theirs.
//!
//! Three modules, one plugin (`vrouter`):
//! - X740 VIDEO X/Y: a destination (an MXL receiver, by room), a source (a video flow of any MXL domain here), TAKE, and
//!   FOLLOW (video + audio in one take: the audio twins of catalog.rs). SPOG's routing-core `take()`, done as an
//!   IS-05 PATCH of the receiver's `staged` with `activate_immediate`.
//! - X741 SALVOS: eight memories of every MXL route; FIRE stages them all for one TAI time (salvo.rs).
//! - X742 FABRIC MIRRORS: the mxl-fabrics-agent of this host and its peers: LINK, LAG, MIRROR EAGER / LAZY (fabric.rs).
//!
//! The lists come from the other plugins through the plugin API, never their crates: the receivers and their
//! Connection APIs from the IS-04 rack (GET /api/is04: the Tap's own registry or the facility's), the flows from the
//! MXL engine (GET /api/mxl). They are read only while a face asks (lazy: 10 s after the last GET), each 3 s.
//!
//! API:
//! - GET  /api/vrouter: {follow, schedule_s, dest, source, dests: [{id, label, alias, room, kind, twin, routed}],
//!   sources: [{flow_id, domain_id, label, twin}], salvos: [null | {name, takes, stored_at}] × 8, pending, last, reading}
//! - POST /api/vrouter: {dest: id} | {source: flow_id} (the presets) | {follow: bool} | {schedule_s: 0…60}
//!   | {take: true} (the presets) | {take: {dest, source, follow?}} | {store: n, name?} | {fire: n} | {clear: n}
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

use catalog::{Dest, Source};
use is05::Tai;
use salvo::{Salvo, SALVOS};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The longest SCHEDULE, in seconds. Why: the orange knob's range.
pub const SCHEDULE_MAX_S: f64 = 60.0;
/// The lists are read again after this time. Why: the face shows a live state.
const FRESH: Duration = Duration::from_secs(3);
/// The fabric is read again after this time. Why: the LAG readout moves.
const FABRIC_FRESH: Duration = Duration::from_secs(1);
/// Nothing is read when no GET asked for this long. Why: no read while the bucket is off screen.
const WANTED_FOR: Duration = Duration::from_secs(10);
/// The most receivers whose active state is read. Why: a big facility must not stall the reader.
const READ_MAX: usize = 96;

/// The state of the bucket. Why: the API, the worker and the parameters share it through one mutex.
#[derive(Default)]
pub(crate) struct State {
    pub follow: bool,
    pub schedule_s: f64,
    /// the fabrics agent of this host ("" none)
    pub agent: String,
    /// receiver id → the user's yellow name
    pub aliases: BTreeMap<String, String>,
    pub salvos: Vec<Option<Salvo>>,
    /// the presets: the destination and the source TAKE routes
    pub dest: String,
    pub source: String,
    pub dests: Vec<Dest>,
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
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(store::load())).lock().unwrap_or_else(|e| e.into_inner())
}

/// Gives Unix seconds now. Why: when a salvo was stored.
fn unix_s() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Gives a plugin's GET answer as JSON (Null when no plugin answers). Why: the lists come from /api/is04 and /api/mxl.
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
        let d = plugin_get("/api/is04", &format!("kind={kind}&rows=200&{kind}={page}"));
        let k = &d["kinds"][kind];
        out.extend(k["rows"].as_array().cloned().unwrap_or_default());
        page += 1;
        if page >= k["pages"].as_u64().unwrap_or(1) as usize || page >= 10 {
            break;
        }
    }
    out
}

/// Reads the lists again: the MXL receivers, their rooms and formats (IS-04), the flows (MXL), and what each receiver
/// takes now (GET active). Why: the worker calls it each 3 s while the face asks.
fn refresh() {
    let rows = is04_rows("receivers");
    let devices: HashMap<String, String> = is04_rows("devices")
        .iter()
        .filter_map(|d| Some((d["id"].as_str()?.to_string(), d["label"].as_str().unwrap_or("").to_string())))
        .collect();
    let mut formats = lock().formats.clone();
    for r in rows.iter().filter(|r| catalog::tail(r["transport"].as_str().unwrap_or("")) == "mxl") {
        let Some(id) = r["id"].as_str() else { continue };
        if !formats.contains_key(id) {
            let d = plugin_get("/api/is04", &format!("kind=receivers&rows=1&open=receivers/{id}"));
            if let Some(f) = d["open"]["json"]["format"].as_str() {
                formats.insert(id.to_string(), catalog::tail(f).to_string());
            }
        }
    }
    let dests = catalog::dests_from(&rows, &formats, &devices);
    let sources = catalog::sources_from_mxl(&plugin_get("/api/mxl", ""));
    let a = is05::agent();
    let mut routed = HashMap::new();
    for d in dests.iter().filter(|d| d.kind == "video" || d.kind == "audio").take(READ_MAX) {
        if let Ok(v) = is05::get_json(&a, &is05::receiver_url(&d.conn, &d.id, "active")) {
            if let Some(r) = is05::routed(&v) {
                routed.insert(d.id.clone(), r);
            }
        }
    }
    let mut s = lock();
    s.formats = formats;
    s.dests = dests;
    s.sources = sources;
    s.routed = routed;
    s.read_at = Some(Instant::now());
    s.reading = false;
}

/// Starts the reader thread. Why: GET must not wait for the network; it gives what the reader last read.
pub fn start() {
    wbs_plugin::spawn_named("vrouter-read", || {
        while !wbs_common::is_shutting_down() {
            std::thread::sleep(Duration::from_millis(300));
            let (lists, fab, agent) = {
                let mut s = lock();
                let wanted = |t: Option<Instant>| t.is_some_and(|t| t.elapsed() < WANTED_FOR);
                let due = |t: Option<Instant>, f: Duration| t.is_none_or(|t| t.elapsed() >= f);
                if s.pending["at_unix_ms"].as_u64().is_some_and(|t| t + 1000 < unix_s() * 1000) {
                    s.pending = Value::Null;
                }
                (wanted(s.asked) && due(s.read_at, FRESH), wanted(s.fabric_asked) && due(s.fabric_at, FABRIC_FRESH), s.agent.clone())
            };
            if lists {
                refresh();
            }
            if fab {
                let f = fabric::read(&agent);
                let mut s = lock();
                s.fabric = f;
                s.fabric_at = Some(Instant::now());
            }
        }
    });
}

/// Gives the reply of GET /api/vrouter from the state. Why: status() and every POST answer it.
pub(crate) fn reply(s: &State) -> Value {
    let label_of = |flow: &str| s.sources.iter().find(|x| x.flow_id == flow).map(|x| x.label.clone()).unwrap_or_else(|| flow.to_string());
    let dests: Vec<Value> = s
        .dests
        .iter()
        .map(|d| {
            let routed = s.routed.get(&d.id).map(|(dom, f)| json!({ "flow_id": f, "domain_id": dom, "label": label_of(f) }));
            let twin = (d.kind == "video").then(|| catalog::audio_twin_rx(&s.dests, d).map(|t| t.id.clone())).flatten();
            json!({ "id": d.id, "label": d.label, "alias": s.aliases.get(&d.id), "room": d.room, "kind": d.kind, "twin": twin, "routed": routed })
        })
        .collect();
    let sources: Vec<Value> = s
        .sources
        .iter()
        .filter(|x| x.video())
        .map(|x| json!({ "flow_id": x.flow_id, "domain_id": x.domain_id, "label": x.label, "twin": catalog::audio_twin_flow(&s.sources, x).map(|t| t.flow_id.clone()) }))
        .collect();
    let salvos: Vec<Value> = (0..SALVOS).map(|i| s.salvos.get(i).cloned().flatten().map_or(Value::Null, |x| x.json(false))).collect();
    json!({
        "follow": s.follow, "schedule_s": s.schedule_s, "dest": s.dest, "source": s.source,
        "dests": dests, "sources": sources, "salvos": salvos, "pending": s.pending, "last": s.last,
        "reading": s.reading || s.read_at.is_none(),
    })
}

/// GET /api/vrouter. Marks the lists as asked for (the reader reads while they are). Why: the face polls it.
pub fn status() -> Value {
    let mut s = lock();
    if s.asked.is_none() {
        s.reading = true;
    }
    s.asked = Some(Instant::now());
    reply(&s)
}

/// GET /api/vrouter/fabric. Marks the fabric as asked for. Why: the FABRIC MIRRORS face polls it.
pub fn fabric_status() -> Value {
    let mut s = lock();
    s.fabric_asked = Some(Instant::now());
    let mut f = if s.fabric.is_null() { json!({ "agent": s.agent, "ok": false, "error": null, "rows": [] }) } else { s.fabric.clone() };
    f["agent"] = json!(s.agent);
    f
}

/// Routes `flow` to receiver `dest` now; with `follow`, the audio twin of the flow to the audio twin of the receiver
/// in the same take. Gives {video, audio, note}. Why: TAKE.
pub fn take(dest: &str, flow: &str, follow: bool) -> Result<Value, String> {
    let (d, src, twin) = {
        let s = lock();
        let d = s.dests.iter().find(|d| d.id == dest).cloned().ok_or("NO SUCH DESTINATION")?;
        if !d.kind.is_empty() && d.kind != "video" {
            return Err(format!("{} IS NOT A VIDEO RECEIVER", d.label));
        }
        let src = s.sources.iter().find(|x| x.flow_id == flow).cloned().ok_or("NO SUCH SOURCE")?;
        if !src.video() {
            return Err("ONLY VIDEO FLOWS".into());
        }
        let twin = if follow {
            catalog::audio_twin_rx(&s.dests, &d).cloned().zip(catalog::audio_twin_flow(&s.sources, &src).cloned())
        } else {
            None
        };
        (d, src, twin)
    };
    let a = is05::agent();
    is05::patch(&a, &is05::receiver_url(&d.conn, &d.id, "staged"), &is05::route_body(&src.domain_id, &src.flow_id, None)).map_err(|(_, e)| e)?;
    let mut out = json!({ "video": { "rx": d.id, "label": d.label, "flow_id": src.flow_id, "source": src.label } });
    let mut s = lock();
    s.routed.insert(d.id.clone(), (src.domain_id.clone(), src.flow_id.clone()));
    drop(s);
    if follow {
        match twin {
            Some((rx, af)) => match is05::patch(&a, &is05::receiver_url(&rx.conn, &rx.id, "staged"), &is05::route_body(&af.domain_id, &af.flow_id, None)) {
                Ok(_) => {
                    out["audio"] = json!({ "rx": rx.id, "label": rx.label, "flow_id": af.flow_id, "source": af.label });
                    lock().routed.insert(rx.id, (af.domain_id, af.flow_id));
                }
                Err((_, e)) => out["note"] = json!(format!("AUDIO: {e}")),
            },
            None => out["note"] = json!("NO AUDIO TWIN: VIDEO ONLY"),
        }
    }
    Ok(out)
}

/// Gives a salvo number 1 … 8 from a JSON value, as an index. Why: store, fire and clear take one.
fn salvo_n(v: &Value) -> Result<usize, String> {
    v.as_u64().filter(|n| (1..=SALVOS as u64).contains(n)).map(|n| n as usize - 1).ok_or_else(|| format!("a salvo is 1 … {SALVOS}"))
}

/// POST /api/vrouter: sets the presets and the keys, takes, stores, fires. Gives the reply with `result`.
///
/// Why: the face, the IS-12 parameters and LOGIC all set the bucket through it. Everything is checked before a change.
pub fn post(d: &Map<String, Value>) -> Result<Value, String> {
    let mut result = Value::Null;
    let take_req = d.get("take").cloned();
    {
        let mut s = lock();
        if let Some(v) = d.get("follow") {
            s.follow = v.as_bool().ok_or("follow is true or false")?;
        }
        if let Some(v) = d.get("schedule_s") {
            s.schedule_s = v.as_f64().ok_or("schedule_s is a number")?.clamp(0.0, SCHEDULE_MAX_S).round();
        }
        if let Some(v) = d.get("dest") {
            s.dest = v.as_str().unwrap_or("").to_string();
        }
        if let Some(v) = d.get("source") {
            s.source = v.as_str().unwrap_or("").to_string().replace("mxl:", "");
        }
        if let Some(v) = d.get("alias") {
            let id = v["id"].as_str().ok_or("alias needs an id")?.to_string();
            let name: String = v["name"].as_str().unwrap_or("").trim().to_uppercase().chars().take(8).collect();
            if name.is_empty() { s.aliases.remove(&id); } else { s.aliases.insert(id, name); }
        }
        if let Some(v) = d.get("clear") {
            let i = salvo_n(v)?;
            if s.salvos.len() < SALVOS { s.salvos.resize(SALVOS, None); }
            s.salvos[i] = None;
        }
        store::save(&s);
    }
    if let Some(t) = take_req {
        let (dest, src, follow) = {
            let s = lock();
            match &t {
                Value::Bool(true) => (s.dest.clone(), s.source.clone(), s.follow),
                Value::Object(o) => (
                    o.get("dest").and_then(Value::as_str).unwrap_or(&s.dest).to_string(),
                    o.get("source").and_then(Value::as_str).map(|x| x.replace("mxl:", "")).unwrap_or_else(|| s.source.clone()),
                    o.get("follow").and_then(Value::as_bool).unwrap_or(s.follow),
                ),
                _ => return Err("take is true or {dest, source, follow}".into()),
            }
        };
        if dest.is_empty() || src.is_empty() {
            return Err("PICK A DESTINATION AND A SOURCE".into());
        }
        result = take(&dest, &src, follow)?;
        lock().last = json!({ "take": result.clone() });
    }
    if let Some(v) = d.get("store") {
        let i = salvo_n(v)?;
        let dests: Vec<Dest> = lock().dests.iter().filter(|d| d.kind == "video" || d.kind == "audio").cloned().collect();
        let (takes, failed) = salvo::store(&is05::agent(), &dests);
        let name = d.get("name").and_then(Value::as_str).map(|n| n.trim().to_uppercase()).filter(|n| !n.is_empty()).unwrap_or_else(|| format!("SALVO {}", i + 1));
        let mut s = lock();
        if s.salvos.len() < SALVOS { s.salvos.resize(SALVOS, None); }
        result = json!({ "stored": takes.len(), "salvo": i + 1, "failed": failed });
        s.salvos[i] = Some(Salvo { name, takes, stored_at: unix_s() });
        s.last = json!({ "store": result.clone() });
        store::save(&s);
    }
    if let Some(v) = d.get("fire") {
        let i = salvo_n(v)?;
        let (salvo, wait) = {
            let s = lock();
            (s.salvos.get(i).cloned().flatten().ok_or(format!("SALVO {} IS EMPTY", i + 1))?, s.schedule_s.max(salvo::LEAD_S))
        };
        let at = Tai::now().after(wait);
        let mut r = salvo::fire(&is05::agent(), &salvo, at);
        r["salvo"] = json!(i + 1);
        let mut s = lock();
        s.pending = json!({ "salvo": i + 1, "name": salvo.name, "at": r["at"], "at_unix_ms": r["at_unix_ms"] });
        s.last = json!({ "fire": r.clone() });
        result = r;
    }
    let mut out = reply(&lock());
    out["result"] = result;
    Ok(out)
}

/// POST /api/vrouter/fabric: the agent of this host, or a peer's mirror mode. Why: the FABRIC MIRRORS keys.
pub fn fabric_post(d: &Map<String, Value>) -> Result<Value, String> {
    if let Some(v) = d.get("agent") {
        let b = fabric::base(v.as_str().unwrap_or(""));
        let mut s = lock();
        s.agent = b;
        s.fabric = Value::Null;
        s.fabric_at = None;
        store::save(&s);
    }
    if let Some(m) = d.get("mode") {
        let host = d.get("host_id").and_then(Value::as_str).unwrap_or("");
        let api = {
            let s = lock();
            s.fabric["rows"].as_array().into_iter().flatten().find(|r| r["host_id"].as_str() == Some(host) || (host.is_empty() && r["me"] == true)).and_then(|r| r["api"].as_str().map(str::to_string))
        };
        fabric::set_mode(&api.ok_or("NO SUCH PEER")?, m.as_str().unwrap_or(""))?;
        lock().fabric_at = None;
    }
    Ok(fabric_status())
}

/// Gives the three devices of the plugin. Why: NMOS, BCP-008 and the circuit board list them.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let s = lock();
    let routes: Vec<String> = s.routed.values().map(|(_, f)| f.clone()).collect();
    vec![
        wbs_plugin::Device { id: "vrouter-xy".into(), label: "X740 VIDEO X/Y".into(), kind: "video-router".into(), on: !s.dests.is_empty(), reads: routes, writes: vec![], endpoints: vec!["/api/vrouter".into()], extra: json!({ "destinations": s.dests.len(), "sources": s.sources.iter().filter(|x| x.video()).count() }) },
        wbs_plugin::Device { id: "vrouter-salvos".into(), label: "X741 SALVOS".into(), kind: "salvo".into(), on: s.salvos.iter().any(Option::is_some), reads: vec![], writes: vec![], endpoints: vec!["/api/vrouter".into()], extra: json!({ "stored": s.salvos.iter().filter(|x| x.is_some()).count() }) },
        wbs_plugin::Device { id: "vrouter-fabric".into(), label: "X742 FABRIC MIRRORS".into(), kind: "fabric-agent".into(), on: s.fabric["ok"] == true, reads: vec![], writes: vec![], endpoints: vec!["/api/vrouter/fabric".into()], extra: json!({ "agent": s.agent }) },
    ]
}
