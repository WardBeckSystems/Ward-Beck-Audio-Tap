// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The VIDEO MEASURE bucket of MXL VIDEO (XTM.WBSps.ca#205, under the umbrella #185): numbers, not pictures.
//!
//! Two modules, each driving its own mxl-scopes (github.com/LeeO86/mxl-scopes, MIT, its own container; the Tap never
//! links its code, it calls its REST API, its Prometheus metrics and its NMOS IS-05 receiver):
//!
//!   X775 VIDEO INPUT METER   SOURCE pick; AVG LUMA (with LOW / HIGH), EDITS, EDIT TEMPO and the legal shares on dot
//!                            matrix; SENS and RESET. Read from the scope's `/metrics` five times a second.
//!   X776 SCOPE SETUP         MODE ring (luma, parades, overlays, vectorscope), SPLIT, SOURCE pick. The scope's own
//!                            picture stays in the scope (its output flow goes to the MULTIVIEWER).
//!
//! The SOURCE list is the video flows of this machine's MXL domains (the Tap's MXL service).
//!
//! API:
//! - GET  /api/vmeasure   {sources: [{flow_id, domain_id, label}], meter: {…}, scope: {…}}
//! - POST /api/vmeasure   `{"meter": {base, source, domain, sens, reset}}`, `{"scope": {base, source, domain, mode,
//!   layout}}` (source "" = unrouted)
//!
//! Other files: scopes.rs (the scope's API), prom.rs (the metrics format), edits.rs (the cut detector), remote.rs
//! (HTTP), plugin.rs (the host, the IS-12 parameters).

mod edits;
mod plugin;
mod prom;
mod remote;
mod scopes;
#[cfg(test)]
mod tests;
pub use plugin::plug;

use edits::Edits;
use scopes::{Input, Reading, LAYOUTS, MODES};
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// The model numbers (reserved X775–X776). Why: the faces and the devices list.
pub const MODELS: [&str; 2] = ["X775", "X776"];
/// The SENS range of the edit detector, % of luma. Why: SPOG's SENS pills, as a knob.
pub const SENS: (f64, f64) = (2.0, 50.0);

/// One video flow the scopes can be routed to. Why: the SOURCE ring of both modules.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    pub flow_id: String,
    pub domain_id: String,
    pub label: String,
}

/// X775 VIDEO INPUT METER.
#[derive(Clone, Debug)]
pub struct Meter {
    /// the mxl-scopes that measures (its WEB_PORT)
    pub base: String,
    /// the jump of the average luma, %, that counts as an edit
    pub sens: f64,
    pub online: bool,
    pub error: String,
    pub reading: Reading,
    pub input: Input,
    pub edits: Edits,
}

/// X776 SCOPE SETUP.
#[derive(Clone, Debug)]
pub struct Scope {
    /// the mxl-scopes whose picture the operator watches
    pub base: String,
    pub online: bool,
    pub error: String,
    pub mode: String,
    pub layout: String,
    pub input: Input,
}

/// The whole bucket. Why: one lock for both modules.
#[derive(Clone, Debug)]
pub struct Vm {
    pub meter: Meter,
    pub scope: Scope,
    pub sources: Vec<Source>,
}

impl Default for Vm {
    fn default() -> Vm {
        Vm {
            meter: Meter { base: "http://127.0.0.1:8171".into(), sens: 8.0, online: false, error: String::new(), reading: Reading::default(), input: Input::default(), edits: Edits::default() },
            scope: Scope { base: "http://127.0.0.1:8170".into(), online: false, error: String::new(), mode: String::new(), layout: "single".into(), input: Input::default() },
            sources: Vec::new(),
        }
    }
}

/// Gives the one shared state; it loads vmeasure.json on the first call.
fn state() -> &'static Mutex<Vm> {
    static S: OnceLock<Mutex<Vm>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(load()))
}
/// Locks the state; a poisoned lock still gives it.
fn lock() -> MutexGuard<'static, Vm> {
    state().lock().unwrap_or_else(|e| e.into_inner())
}

/// The path of vmeasure.json, beside the Tap log. Why: each Tap setting file is there.
fn save_path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("vmeasure.json")
}
/// Reads the two bases and SENS. Why: what the scope measures and shows is the scope's own (it keeps its route).
fn load() -> Vm {
    let mut v = Vm::default();
    if let Some(d) = std::fs::read_to_string(save_path()).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()) {
        if let Some(b) = d["meter"]["base"].as_str() {
            v.meter.base = b.into();
        }
        if let Some(s) = d["meter"]["sens"].as_f64() {
            v.meter.sens = s.clamp(SENS.0, SENS.1);
        }
        if let Some(b) = d["scope"]["base"].as_str() {
            v.scope.base = b.into();
        }
    }
    v
}
/// Writes vmeasure.json; an error is ignored.
fn save(v: &Vm) {
    let _ = std::fs::write(save_path(), json!({"meter": {"base": v.meter.base, "sens": v.meter.sens}, "scope": {"base": v.scope.base}}).to_string());
}

/// Rounds to one decimal for the readouts. Why: a dot-matrix screen shows "47.3".
fn r1(x: Option<f64>) -> Value {
    x.map_or(Value::Null, |v| json!((v * 10.0).round() / 10.0))
}

/// Gives the label of flow `id` from the sources, else the scope's own label of its input, else the id.
fn label_of(v: &Vm, input: &Input) -> String {
    if input.flow_id.is_empty() {
        return String::new();
    }
    v.sources.iter().find(|s| s.flow_id == input.flow_id).map(|s| s.label.clone())
        .or_else(|| (!input.label.is_empty()).then(|| input.label.clone()))
        .unwrap_or_else(|| input.flow_id.clone())
}

/// Gives GET /api/vmeasure. Why: the face polls it; the parameters read their values here.
pub fn status() -> Value {
    status_of(&lock())
}

/// Gives the reply of state `v`. Why: `status` and the tests share it.
fn status_of(v: &Vm) -> Value {
    let m = &v.meter;
    let s = &v.scope;
    json!({
        "sources": v.sources.iter().map(|s| json!({"flow_id": s.flow_id, "domain_id": s.domain_id, "label": s.label})).collect::<Vec<_>>(),
        "meter": {
            "model": MODELS[0], "base": m.base, "online": m.online, "error": m.error,
            "state": if m.input.state.is_empty() { &m.reading.state } else { &m.input.state },
            "source": m.input.flow_id, "source_label": label_of(v, &m.input), "format": m.input.format,
            "avg_luma": r1(m.reading.mean), "luma_min": r1(m.reading.min), "luma_max": r1(m.reading.max),
            "low": r1(m.edits.low), "high": r1(m.edits.high),
            "below_pct": r1(m.reading.below), "above_pct": r1(m.reading.above),
            "edits": m.edits.count, "edit_tempo": (m.edits.tempo() * 10.0).round() / 10.0,
            "sens": m.sens, "sens_min": SENS.0, "sens_max": SENS.1, "rate_hz": r1(m.reading.rate_hz),
        },
        "scope": {
            "model": MODELS[1], "base": s.base, "online": s.online, "error": s.error,
            "state": s.input.state, "source": s.input.flow_id, "source_label": label_of(v, &s.input), "format": s.input.format,
            "mode": s.mode, "modes": MODES, "layout": s.layout, "layouts": LAYOUTS,
        },
    })
}

/// Reads a switch as the Python Tap does. Why: LOGIC and the protocols send true, 1, "on" ….
fn truthy(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
        Value::String(s) => !s.is_empty() && !matches!(s.to_lowercase().as_str(), "0" | "false" | "off" | "no"),
        _ => false,
    }
}

/// Checks a base address. Why: a typo must not become a URL the refresher calls five times a second.
fn base_ok(s: &str) -> Result<String, String> {
    let t = s.trim();
    if !(t.starts_with("http://") || t.starts_with("https://")) || t.len() < 10 || t.contains(char::is_whitespace) {
        return Err(format!("{t}: not http://host:port"));
    }
    Ok(t.trim_end_matches('/').to_string())
}

/// What a POST asks of the far scopes, made without the lock.
#[derive(Debug, Default, PartialEq)]
struct Acts {
    /// route the meter's scope: Some(None) = unrouted, Some(Some((domain, flow)))
    meter_route: Option<Option<(String, String)>>,
    scope_route: Option<Option<(String, String)>>,
    /// the PATCH body of the X776's scope settings
    scope_set: Option<Value>,
}

/// Reads a SOURCE pick of `o`: "" → unrouted, a flow id → its domain (from `domain`, else the sources list).
fn source_of(o: &Map<String, Value>, sources: &[Source]) -> Result<Option<Option<(String, String)>>, String> {
    let Some(s) = o.get("source") else { return Ok(None) };
    let id = s.as_str().ok_or("source must be text")?.trim();
    if id.is_empty() {
        return Ok(Some(None));
    }
    let domain = o.get("domain").and_then(Value::as_str).map(String::from)
        .or_else(|| sources.iter().find(|x| x.flow_id == id).map(|x| x.domain_id.clone()))
        .ok_or_else(|| format!("{id}: not a video flow of this machine (give its domain)"))?;
    Ok(Some(Some((domain, id.to_string()))))
}

/// Applies the settings of a POST to `v`, checked before anything changes, and gives the acts that follow.
fn apply(v: &mut Vm, d: &Map<String, Value>) -> Result<Acts, String> {
    let mut n = v.clone();
    let mut acts = Acts::default();
    let obj = |k: &str| -> Result<Option<&Map<String, Value>>, String> {
        match d.get(k) {
            None => Ok(None),
            Some(Value::Object(o)) => Ok(Some(o)),
            Some(_) => Err(format!("{k} must be an object")),
        }
    };
    if let Some(m) = obj("meter")? {
        if let Some(b) = m.get("base") {
            n.meter.base = base_ok(b.as_str().ok_or("base must be text")?)?;
        }
        if let Some(s) = m.get("sens") {
            n.meter.sens = s.as_f64().ok_or("sens must be a number")?.clamp(SENS.0, SENS.1);
        }
        acts.meter_route = source_of(m, &n.sources)?;
        if m.get("reset").is_some_and(truthy) || acts.meter_route.is_some() {
            n.meter.edits.reset();
        }
    }
    if let Some(s) = obj("scope")? {
        if let Some(b) = s.get("base") {
            n.scope.base = base_ok(b.as_str().ok_or("base must be text")?)?;
        }
        acts.scope_route = source_of(s, &n.sources)?;
        let mut set = Map::new();
        for (k, list) in [("mode", MODES), ("layout", LAYOUTS)] {
            if let Some(x) = s.get(k) {
                let x = x.as_str().filter(|x| list.contains(x)).ok_or_else(|| format!("{k} is one of {}", list.join(", ")))?;
                set.insert(k.into(), json!(x));
            }
        }
        if !set.is_empty() {
            acts.scope_set = Some(Value::Object(set));
        }
    }
    *v = n;
    Ok(acts)
}

/// Applies POST /api/vmeasure: the settings, then the calls to the scopes. Gives the new GET reply, with `error` (the
/// first call that failed). Why: the face draws the result at once; a refusal shows as a dot alarm.
pub fn post(d: &Map<String, Value>) -> Result<Value, String> {
    let (acts, v) = {
        let mut v = lock();
        let a = apply(&mut v, d)?;
        save(&v);
        (a, v.clone())
    };
    let mut errs = Vec::new();
    fn pair(r: &Option<(String, String)>) -> Option<(&str, &str)> {
        r.as_ref().map(|(d, f)| (d.as_str(), f.as_str()))
    }
    if let Some(r) = &acts.meter_route {
        if let Err(e) = scopes::route(&v.meter.base, pair(r)) {
            errs.push(format!("METER SOURCE: {e}"));
        }
    }
    if let Some(r) = &acts.scope_route {
        if let Err(e) = scopes::route(&v.scope.base, pair(r)) {
            errs.push(format!("SCOPE SOURCE: {e}"));
        }
    }
    if let Some(b) = &acts.scope_set {
        if let Err(e) = scopes::set_scope(&v.scope.base, b) {
            errs.push(format!("SCOPE: {e}"));
        }
    }
    if acts != Acts::default() {
        refresh_slow(&v);
    }
    let mut out = status();
    out["error"] = errs.first().map_or(Value::Null, |e| json!(e));
    Ok(out)
}

/// Gives the video flows of this machine's MXL domains (the Tap's MXL service; none when the engine is not in the
/// build). Why: the SOURCE ring.
fn scan_sources() -> Vec<Source> {
    sources_from(&wbs_plugin::services::mxl().scan_all_domains())
}

/// Gives the video flows of a domain scan (`{<label>: {id, flows: [{flow_id, label, format | media_type}]}}`).
/// Why: `scan_sources` and the tests share it.
fn sources_from(scan: &Value) -> Vec<Source> {
    let mut out = Vec::new();
    for d in scan.as_object().into_iter().flat_map(|o| o.values()) {
        for f in d["flows"].as_array().into_iter().flatten() {
            let video = f["format"].as_str().is_some_and(|x| x.ends_with(":video")) || f["media_type"].as_str().is_some_and(|x| x.starts_with("video/"));
            let Some(id) = f["flow_id"].as_str().filter(|_| video) else { continue };
            if out.iter().any(|s: &Source| s.flow_id == id) {
                continue;
            }
            out.push(Source {
                flow_id: id.into(),
                domain_id: f["_def_domain_id"].as_str().or(d["id"].as_str()).unwrap_or("").into(),
                label: f["label"].as_str().filter(|l| !l.is_empty()).unwrap_or(id).into(),
            });
        }
    }
    out
}

/// The seconds since the first call. Why: the edit detector's clock.
fn secs() -> f64 {
    static T0: OnceLock<Instant> = OnceLock::new();
    T0.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// Reads the meter's metrics once and feeds the edit detector. Why: five times a second, for the readouts.
fn refresh_meter(base: &str) {
    let r = scopes::reading(base);
    let t = secs();
    let mut v = lock();
    if v.meter.base != base {
        return;
    }
    match r {
        Ok(r) => {
            let luma = r.mean.filter(|_| r.state == "running" || r.state.is_empty());
            let sens = v.meter.sens;
            v.meter.edits.feed(t, luma, sens);
            v.meter.online = true;
            v.meter.error.clear();
            v.meter.reading = r;
        }
        Err(e) => {
            v.meter.online = false;
            v.meter.error = e;
            v.meter.reading = Reading::default();
        }
    }
}

/// Reads the inputs of both scopes, the X776's settings and the source list once. Why: each second, and after a POST.
fn refresh_slow(g: &Vm) {
    let mi = scopes::input(&g.meter.base);
    let si = scopes::input(&g.scope.base);
    let ss = si.as_ref().ok().map(|_| scopes::scope(&g.scope.base));
    let sources = scan_sources();
    let mut v = lock();
    v.sources = sources;
    if v.meter.base == g.meter.base {
        if let Ok(i) = mi {
            v.meter.input = i;
        } else {
            v.meter.input = Input::default();
        }
    }
    if v.scope.base == g.scope.base {
        match (si, ss) {
            (Ok(i), Some(Ok((mode, layout)))) => {
                v.scope.online = true;
                v.scope.error.clear();
                v.scope.input = i;
                v.scope.mode = mode;
                v.scope.layout = layout;
            }
            (Err(e), _) | (_, Some(Err(e))) => {
                v.scope.online = false;
                v.scope.error = e;
                v.scope.input = Input::default();
            }
            _ => {}
        }
    }
}

/// True after the first `start`.
static STARTED: AtomicBool = AtomicBool::new(false);

/// Starts the refresher: the meter's metrics each 200 ms (each 2 s while it does not answer), the inputs, the
/// scope's settings and the sources each second. Why: the readouts and lamps without a page open (BCP-008, IS-07).
pub fn start() {
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    wbs_plugin::spawn_named("vmeasure-refresh", || {
        let mut tick = 0u64;
        loop {
            let g = lock().clone();
            if g.meter.online || tick.is_multiple_of(10) {
                refresh_meter(&g.meter.base);
            }
            if tick.is_multiple_of(5) {
                refresh_slow(&g);
            }
            tick += 1;
            std::thread::sleep(Duration::from_millis(200));
        }
    });
}

/// Gives the two modules as devices. Why: the devices list, NMOS and BCP-008 show each and the flow its scope reads.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let v = lock();
    let dev = |id: &str, model: &str, label: &str, on: bool, input: &Input, base: &str| wbs_plugin::Device {
        id: id.into(),
        label: format!("{model} {label}"),
        kind: "video-measure".into(),
        on,
        reads: if input.flow_id.is_empty() { vec![] } else { vec![input.flow_id.clone()] },
        endpoints: vec![format!("/api/vmeasure#{id}")],
        extra: json!({"scope": base}),
        ..Default::default()
    };
    vec![
        dev("meter", MODELS[0], "VIDEO INPUT METER", v.meter.online, &v.meter.input, &v.meter.base),
        dev("scope", MODELS[1], "SCOPE SETUP", v.scope.online, &v.scope.input, &v.scope.base),
    ]
}
