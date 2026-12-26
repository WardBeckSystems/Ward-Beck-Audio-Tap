// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The VIDEO MEASURE bucket of MXL (Media eXchange Layer) VIDEO (XTM.WBSps.ca#205, under the umbrella #185): numbers, not pictures.
//!
//! Three modules. The first two each drive their own mxl-scopes (github.com/LeeO86/mxl-scopes, MIT, its own container; the Tap never
//! links its code, it calls its REST API (Application Programming Interface), its Prometheus metrics and its NMOS (Networked Media Open Specifications) IS-05 receiver):
//!
//!   X775 VIDEO INPUT METER   SOURCE pick; `AVG LUMA` (with LOW / HIGH), EDITS, EDIT TEMPO and the legal shares on dot
//!                            matrix; SENS and RESET. Read from the scope's `/metrics` five times a second.
//!   X776 SCOPE SETUP         MODE ring (luma, parades, overlays, vectorscope), SPLIT, SOURCE pick. The scope's own
//!                            picture stays in the scope (its output flow goes to the MULTIVIEWER).
//!
//!   X777 VIDEO SIGNAL PROBE  BLACK, FREEZE and LOSS of the X775's picture, each an alarm and a tally after its hold
//!                            time, in one list with the audio alarms (probe.rs).
//!
//! The SOURCE list is the video flows of this machine's MXL domains (the Tap's MXL service).
//!
//! API:
//! - GET  /api/vmeasure   {sources: [{flow_id, domain_id, label}], meter: {…}, scope: {…}, probe: {…}}
//! - POST /api/vmeasure   `{"meter": {base, source, domain, sens, reset}}`, `{"scope": {base, source, domain, mode,
//!   layout}}`, `{"probe": {black_percent, black_hold_seconds, freeze_hold_seconds, loss_hold_seconds,
//!   return_seconds}}` (source "" = unrouted)
//!
//! Other files: scopes.rs (the scope's API), prom.rs (the metrics format), edits.rs (the cut detector), remote.rs
//! (HTTP (HyperText Transfer Protocol)), probe.rs (the alarm rules of the X777), plugin.rs (the host, the IS-12 parameters).

mod edits;
mod plugin;
mod probe;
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

/// The model numbers (X775 to X777). Why: the faces and the devices list.
pub const MODELS: [&str; 3] = ["X775", "X776", "X777"];
/// The SENS range of the edit detector, % of luma. Why: SPOG (Like.audio SPOG)'s SENS pills, as a knob.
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

/// The whole bucket. Why: one lock for the three modules.
#[derive(Clone, Debug)]
pub struct VideoMeasure {
    pub meter: Meter,
    pub scope: Scope,
    pub probe: probe::Probe,
    pub sources: Vec<Source>,
}

impl Default for VideoMeasure {
    fn default() -> VideoMeasure {
        VideoMeasure {
            meter: Meter { base: "http://127.0.0.1:8171".into(), sens: 8.0, online: false, error: String::new(), reading: Reading::default(), input: Input::default(), edits: Edits::default() },
            scope: Scope { base: "http://127.0.0.1:8170".into(), online: false, error: String::new(), mode: String::new(), layout: "single".into(), input: Input::default() },
            probe: probe::Probe::default(),
            sources: Vec::new(),
        }
    }
}

/// Gives the one shared state; it loads vmeasure.json on the first call.
fn state() -> &'static Mutex<VideoMeasure> {
    static STATE: OnceLock<Mutex<VideoMeasure>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(load()))
}
/// Locks the state; a poisoned lock still gives it.
fn lock() -> MutexGuard<'static, VideoMeasure> {
    state().lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The path of vmeasure.json, beside the Tap log. Why: each Tap setting file is there.
fn save_path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("vmeasure.json")
}
/// The names of the probe's knobs, the same in a POST and in vmeasure.json.
const HOLD_KEYS: [&str; 3] = ["black_hold_seconds", "freeze_hold_seconds", "loss_hold_seconds"];

/// Takes the probe's knobs that `fields` holds, each kept in its range. Why: a POST and vmeasure.json share it.
fn probe_settings(settings: &mut probe::Settings, fields: &Map<String, Value>) -> Result<(), String> {
    let number = |key: &str, range: (f64, f64)| -> Result<Option<f64>, String> {
        fields.get(key).map(|value| value.as_f64().map(|float| float.clamp(range.0, range.1)).ok_or_else(|| format!("{key} must be a number"))).transpose()
    };
    if let Some(level) = number("black_percent", probe::BLACK_PERCENT)? {
        settings.black_percent = level;
    }
    if let Some(seconds) = number("return_seconds", probe::SECONDS)? {
        settings.return_seconds = seconds;
    }
    for (key, hold_seconds) in HOLD_KEYS.iter().zip(settings.hold_seconds.iter_mut()) {
        if let Some(seconds) = number(key, probe::SECONDS)? {
            *hold_seconds = seconds;
        }
    }
    Ok(())
}

/// Gives the probe's knobs as vmeasure.json holds them.
fn probe_json(settings: &probe::Settings) -> Value {
    let mut saved = json!({"black_percent": settings.black_percent, "return_seconds": settings.return_seconds});
    for (key, seconds) in HOLD_KEYS.iter().zip(settings.hold_seconds) {
        saved[*key] = json!(seconds);
    }
    saved
}

/// Reads the two bases, SENS and the probe's knobs. Why: what the scope measures and shows is the scope's own (it keeps its route).
fn load() -> VideoMeasure {
    let mut loaded = VideoMeasure::default();
    if let Some(saved) = std::fs::read_to_string(save_path()).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()) {
        if let Some(base_address) = saved["meter"]["base"].as_str() {
            loaded.meter.base = base_address.into();
        }
        if let Some(sensitivity) = saved["meter"]["sens"].as_f64() {
            loaded.meter.sens = sensitivity.clamp(SENS.0, SENS.1);
        }
        if let Some(base_address) = saved["scope"]["base"].as_str() {
            loaded.scope.base = base_address.into();
        }
        if let Some(fields) = saved["probe"].as_object() {
            // a damaged number keeps the default
            let _ = probe_settings(&mut loaded.probe.settings, fields);
        }
    }
    loaded
}
/// Writes vmeasure.json; an error is ignored.
fn save(measure: &VideoMeasure) {
    let _ = std::fs::write(save_path(), json!({"meter": {"base": measure.meter.base, "sens": measure.meter.sens}, "scope": {"base": measure.scope.base}, "probe": probe_json(&measure.probe.settings)}).to_string());
}

/// Rounds to one decimal for the readouts. Why: a dot-matrix screen shows "47.3".
fn one_decimal(number: Option<f64>) -> Value {
    number.map_or(Value::Null, |value| json!((value * 10.0).round() / 10.0))
}

/// Gives the label of flow `id` from the sources, else the scope's own label of its input, else the id.
fn label_of(measure: &VideoMeasure, input: &Input) -> String {
    if input.flow_id.is_empty() {
        return String::new();
    }
    measure.sources.iter().find(|source| source.flow_id == input.flow_id).map(|source| source.label.clone())
        .or_else(|| (!input.label.is_empty()).then(|| input.label.clone()))
        .unwrap_or_else(|| input.flow_id.clone())
}

/// Gives the name of the flow that the probe guards: its label as a source, else the scope's, else the id.
fn probed_label(measure: &VideoMeasure) -> String {
    let flow_id = measure.probe.flow_id.clone();
    let label = if flow_id == measure.meter.input.flow_id { measure.meter.input.label.clone() } else { String::new() };
    label_of(measure, &Input { flow_id, label, ..Input::default() })
}

/// Gives GET /api/vmeasure. Why: the face polls it; the parameters read their values here.
pub fn status() -> Value {
    status_of(&lock())
}

/// Gives the reply of state `v`. Why: `status` and the tests share it.
fn status_of(measure: &VideoMeasure) -> Value {
    let meter = &measure.meter;
    let scope = &measure.scope;
    json!({
        "sources": measure.sources.iter().map(|source| json!({"flow_id": source.flow_id, "domain_id": source.domain_id, "label": source.label})).collect::<Vec<_>>(),
        "meter": {
            "model": MODELS[0], "base": meter.base, "online": meter.online, "error": meter.error,
            "state": if meter.input.state.is_empty() { &meter.reading.state } else { &meter.input.state },
            "source": meter.input.flow_id, "source_label": label_of(measure, &meter.input), "format": meter.input.format,
            "avg_luma": one_decimal(meter.reading.mean), "luma_min": one_decimal(meter.reading.minimum), "luma_max": one_decimal(meter.reading.maximum),
            "low": one_decimal(meter.edits.low), "high": one_decimal(meter.edits.high),
            "below_pct": one_decimal(meter.reading.below), "above_pct": one_decimal(meter.reading.above),
            "edits": meter.edits.count, "edit_tempo": (meter.edits.tempo() * 10.0).round() / 10.0,
            "sens": meter.sens, "sens_min": SENS.0, "sens_max": SENS.1, "rate_hz": one_decimal(meter.reading.rate_hertz),
        },
        "scope": {
            "model": MODELS[1], "base": scope.base, "online": scope.online, "error": scope.error,
            "state": scope.input.state, "source": scope.input.flow_id, "source_label": label_of(measure, &scope.input), "format": scope.input.format,
            "mode": scope.mode, "modes": MODES, "layout": scope.layout, "layouts": LAYOUTS,
        },
        "probe": measure.probe.status(MODELS[2], &probed_label(measure)),
    })
}

/// Reads a switch as the Python Tap does. Why: LOGIC and the protocols send true, 1, "on" ….
fn truthy(value: &Value) -> bool {
    match value {
        Value::Bool(b) => *b,
        Value::Number(number) => number.as_f64().is_some_and(|float| float != 0.0),
        Value::String(s) => !s.is_empty() && !matches!(s.to_lowercase().as_str(), "0" | "false" | "off" | "no"),
        _ => false,
    }
}

/// Checks a base address. Why: a typo must not become a URL (Uniform Resource Locator) the refresher calls five times a second.
fn base_ok(typed: &str) -> Result<String, String> {
    let trimmed = typed.trim();
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) || trimmed.len() < 10 || trimmed.contains(char::is_whitespace) {
        return Err(format!("{trimmed}: not http://host:port"));
    }
    Ok(trimmed.trim_end_matches('/').to_string())
}

/// What a POST asks of the far scopes, made without the lock.
#[derive(Debug, Default, PartialEq)]
struct Actions {
    /// route the meter's scope: Some(None) = unrouted, Some(Some((domain, flow)))
    meter_route: Option<Option<(String, String)>>,
    scope_route: Option<Option<(String, String)>>,
    /// the PATCH body of the X776's scope settings
    scope_set: Option<Value>,
}

/// Reads a SOURCE pick of `o`: "" → unrouted, a flow id → its domain (from `domain`, else the sources list).
fn source_of(object: &Map<String, Value>, sources: &[Source]) -> Result<Option<Option<(String, String)>>, String> {
    let Some(picked) = object.get("source") else { return Ok(None) };
    let id = picked.as_str().ok_or("source must be text")?.trim();
    if id.is_empty() {
        return Ok(Some(None));
    }
    let domain = object.get("domain").and_then(Value::as_str).map(String::from)
        .or_else(|| sources.iter().find(|source| source.flow_id == id).map(|source| source.domain_id.clone()))
        .ok_or_else(|| format!("{id}: not a video flow of this machine (give its domain)"))?;
    Ok(Some(Some((domain, id.to_string()))))
}

/// Applies the settings of a POST to `v`, checked before anything changes, and gives the acts that follow.
fn apply(measure: &mut VideoMeasure, fields: &Map<String, Value>) -> Result<Actions, String> {
    let mut next = measure.clone();
    let mut acts = Actions::default();
    let object_field = |key: &str| -> Result<Option<&Map<String, Value>>, String> {
        match fields.get(key) {
            None => Ok(None),
            Some(Value::Object(object)) => Ok(Some(object)),
            Some(_) => Err(format!("{key} must be an object")),
        }
    };
    if let Some(meter_fields) = object_field("meter")? {
        if let Some(base_value) = meter_fields.get("base") {
            next.meter.base = base_ok(base_value.as_str().ok_or("base must be text")?)?;
        }
        if let Some(sensitivity) = meter_fields.get("sens") {
            next.meter.sens = sensitivity.as_f64().ok_or("sens must be a number")?.clamp(SENS.0, SENS.1);
        }
        acts.meter_route = source_of(meter_fields, &next.sources)?;
        if meter_fields.get("reset").is_some_and(truthy) || acts.meter_route.is_some() {
            next.meter.edits.reset();
        }
    }
    if let Some(probe_fields) = object_field("probe")? {
        probe_settings(&mut next.probe.settings, probe_fields)?;
    }
    if let Some(scope_fields) = object_field("scope")? {
        if let Some(base_value) = scope_fields.get("base") {
            next.scope.base = base_ok(base_value.as_str().ok_or("base must be text")?)?;
        }
        acts.scope_route = source_of(scope_fields, &next.sources)?;
        let mut set = Map::new();
        for (key, list) in [("mode", MODES), ("layout", LAYOUTS)] {
            if let Some(value) = scope_fields.get(key) {
                let chosen = value.as_str().filter(|allowed| list.contains(allowed)).ok_or_else(|| format!("{key} is one of {}", list.join(", ")))?;
                set.insert(key.into(), json!(chosen));
            }
        }
        if !set.is_empty() {
            acts.scope_set = Some(Value::Object(set));
        }
    }
    *measure = next;
    Ok(acts)
}

/// Applies POST /api/vmeasure: the settings, then the calls to the scopes. Gives the new GET reply, with `error` (the
/// first call that failed). Why: the face draws the result at once; a refusal shows as a dot alarm.
pub fn post(fields: &Map<String, Value>) -> Result<Value, String> {
    let (acts, snapshot) = {
        let mut measure = lock();
        let follows = apply(&mut measure, fields)?;
        save(&measure);
        (follows, measure.clone())
    };
    let mut errors = Vec::new();
    fn pair(route_pair: &Option<(String, String)>) -> Option<(&str, &str)> {
        route_pair.as_ref().map(|(domain, flow)| (domain.as_str(), flow.as_str()))
    }
    if let Some(route_to) = &acts.meter_route {
        if let Err(error) = scopes::route(&snapshot.meter.base, pair(route_to)) {
            errors.push(format!("METER SOURCE: {error}"));
        }
    }
    if let Some(route_to) = &acts.scope_route {
        if let Err(error) = scopes::route(&snapshot.scope.base, pair(route_to)) {
            errors.push(format!("SCOPE SOURCE: {error}"));
        }
    }
    if let Some(settings) = &acts.scope_set {
        if let Err(error) = scopes::set_scope(&snapshot.scope.base, settings) {
            errors.push(format!("SCOPE: {error}"));
        }
    }
    if acts != Actions::default() {
        refresh_slow(&snapshot);
    }
    let mut out = status();
    out["error"] = errors.first().map_or(Value::Null, |error| json!(error));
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
    for domain_entry in scan.as_object().into_iter().flat_map(|object| object.values()) {
        for flow in domain_entry["flows"].as_array().into_iter().flatten() {
            let video = flow["format"].as_str().is_some_and(|text| text.ends_with(":video")) || flow["media_type"].as_str().is_some_and(|text| text.starts_with("video/"));
            let Some(id) = flow["flow_id"].as_str().filter(|_| video) else { continue };
            if out.iter().any(|source: &Source| source.flow_id == id) {
                continue;
            }
            out.push(Source {
                flow_id: id.into(),
                domain_id: flow["_def_domain_id"].as_str().or(domain_entry["id"].as_str()).unwrap_or("").into(),
                label: flow["label"].as_str().filter(|text| !text.is_empty()).unwrap_or(id).into(),
            });
        }
    }
    out
}

/// The seconds since the first call. Why: the edit detector's clock.
fn seconds() -> f64 {
    static FIRST_CALL: OnceLock<Instant> = OnceLock::new();
    FIRST_CALL.get_or_init(Instant::now).elapsed().as_secs_f64()
}

/// Reads the meter's metrics once and feeds the edit detector. Why: five times a second, for the readouts.
fn refresh_meter(base: &str) {
    let outcome = scopes::reading(base);
    let time = seconds();
    let mut measure = lock();
    if measure.meter.base != base {
        return;
    }
    match outcome {
        Ok(reading) => {
            let luma = reading.mean.filter(|_| reading.state == "running" || reading.state.is_empty());
            let sens = measure.meter.sens;
            measure.meter.edits.feed(time, luma, sens);
            measure.meter.online = true;
            measure.meter.error.clear();
            measure.meter.reading = reading;
        }
        Err(error) => {
            measure.meter.online = false;
            measure.meter.error = error;
            measure.meter.reading = Reading::default();
        }
    }
}

/// Feeds the probe what is known now. Why: each tick, so that its hold times run while a scope does not answer.
fn step_probe(measure: &mut VideoMeasure, time: f64) {
    let meter = &measure.meter;
    let evidence = probe::Evidence {
        online: meter.online,
        state: &meter.reading.state,
        luma: meter.reading.mean,
        // the probe puts in what its last slow read found
        multiviewer: None,
    };
    measure.probe.step(evidence, &meter.input.flow_id, time);
}

/// Gives a plugin's GET answer as JSON (JavaScript Object Notation); Null when no plugin answers.
fn plugin_get(path: &str) -> Value {
    match wbs_plugin::route_get(path, "") {
        Some(Ok(wbs_plugin::Reply::Json(_, body))) => serde_json::from_slice(&body).unwrap_or(Value::Null),
        _ => Value::Null,
    }
}

/// Reads the multiviewer's alarms of the probed flow and the audio alarms. Why: freeze and loss come from the
/// multiviewer, and the X777 shows video and audio alarms in one list. The multiviewer is asked only with a flow to
/// guard: asking wakes its reader.
fn refresh_alarm_sources() {
    let flow_id = lock().probe.flow_id.clone();
    let multiviewer = if flow_id.is_empty() { None } else { probe::multiviewer_seen(&plugin_get("/api/mv"), &flow_id) };
    let audio = probe::audio_alarms(&plugin_get("/api/signal-presence"));
    let mut measure = lock();
    measure.probe.audio = audio;
    if measure.probe.flow_id == flow_id {
        measure.probe.multiviewer = multiviewer;
    }
}

/// Reads the inputs of both scopes, the X776's settings and the source list once. Why: each second, and after a POST.
fn refresh_slow(snapshot: &VideoMeasure) {
    let meter_input = scopes::input(&snapshot.meter.base);
    let scope_input = scopes::input(&snapshot.scope.base);
    let scope_settings = scope_input.as_ref().ok().map(|_| scopes::scope(&snapshot.scope.base));
    let sources = scan_sources();
    let mut measure = lock();
    measure.sources = sources;
    if measure.meter.base == snapshot.meter.base {
        if let Ok(input) = meter_input {
            measure.meter.input = input;
        } else {
            measure.meter.input = Input::default();
        }
    }
    if measure.scope.base == snapshot.scope.base {
        match (scope_input, scope_settings) {
            (Ok(input), Some(Ok((mode, layout)))) => {
                measure.scope.online = true;
                measure.scope.error.clear();
                measure.scope.input = input;
                measure.scope.mode = mode;
                measure.scope.layout = layout;
            }
            (Err(error), _) | (_, Some(Err(error))) => {
                measure.scope.online = false;
                measure.scope.error = error;
                measure.scope.input = Input::default();
            }
            _ => {}
        }
    }
}

/// True after the first `start`.
static STARTED: AtomicBool = AtomicBool::new(false);

/// Starts the refresher: the meter's metrics each 200 milliseconds (each 2 s while it does not answer), the inputs, the
/// scope's settings and the sources each second. Why: the readouts and lamps without a page open (BCP-008, IS-07).
pub fn start() {
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    wbs_plugin::spawn_named("vmeasure-refresh", || {
        let mut tick = 0u64;
        loop {
            let snapshot = lock().clone();
            if snapshot.meter.online || tick.is_multiple_of(10) {
                refresh_meter(&snapshot.meter.base);
            }
            if tick.is_multiple_of(5) {
                refresh_slow(&snapshot);
                refresh_alarm_sources();
            }
            step_probe(&mut lock(), seconds());
            tick += 1;
            std::thread::sleep(Duration::from_millis(200));
        }
    });
}

/// Gives the three modules as devices. Why: the devices list, NMOS and BCP-008 show each and the flow its scope reads.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let measure = lock();
    let device_of = |id: &str, model: &str, label: &str, on: bool, input: &Input, base: &str| wbs_plugin::Device {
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
        device_of("meter", MODELS[0], "VIDEO INPUT METER", measure.meter.online, &measure.meter.input, &measure.meter.base),
        device_of("scope", MODELS[1], "SCOPE SETUP", measure.scope.online, &measure.scope.input, &measure.scope.base),
        device_of("probe", MODELS[2], "VIDEO SIGNAL PROBE", measure.meter.online, &measure.meter.input, &measure.meter.base),
    ]
}
