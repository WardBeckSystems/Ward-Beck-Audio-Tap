// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The FILTERS and DYNAMICS racks (the XTM's FILTERS and COMPRESSOR tabs). Each module in them is an MXL receiver,
//! the module's DSP and an MXL transmitter.
//!
//! Why: the racks put the module DSP (wbs-insert-dsp, the Rust DSP of the module repositories) on any flow, as
//! inserts on the router's flows.
//!
//! A module reads the flow that it gets (any domain, 1 … 64 channels, any rate). It writes its own flow with the
//! same number of channels at the same rate. The label of the output comes from the source:
//! - `<source>.Filtered` (M404, M464, M464V, M404F)
//! - `<source>.Equalized` (M402B, M462, M462A, M462B, M462P, M402G)
//! - the M418 Crossover: no one output; each way its own flow `wbs-xov-<n>-<way>`, `<source>.Way<k>` (worker.rs)
//! - `<source>.Compressed` (M466, M466C, M406B), `<source>.DeEssed` (M466D)
//! - `<source>.Denoised` (M466S)
//! - `<source>.Gated` (M467)
//! - `<source>.EchoFree` (M705E), `<source>.Transaural` (M705C)
//! - `<source>.Shuffled` (M468S Channel Shuffler, beside TRIM)
//! - `<source>.Trimmed` (M425), `<source>.Delayed` (M423, M423K), `<source>.Reverbed` (M465S, M465P), `<source>.Defective` (M400F), `<source>.Distorted` (M459S), `<source>.FeedbackFree` (M401F)
//! - `<source>.Limited` (M466L; in TRUE PEAK the LEVEL rack's look-ahead true peak limiter, was the M466P), `<source>.Leveled` (M406L), `<source>.Compensated` (M417)
//! - `<source>.Shifted` (M426 Pitch Shifter, REVERB rack 2)
//! - `<source>.Expanded` (M467E Expander), `<source>.RmsLimited` (M466R RMS Limiter): LEVEL rack 3
//! - `<source>.Echoed` (M465E Multi-tap Echo), `<source>.Flanged` (M427 Flanger), `<source>.FreqShifted` (M428 Frequency Shifter): REVERB rack 3
//! - `<source>.Analyzed` (CM-14 Real-time Analyser, CM-15 Transfer Function Analyser: the audio passes untouched)
//!
//! A module can take the flow of another module, so modules make a chain. The dynamics are linked: one detector
//! reads all channels.
//!
//! This file holds the modules' state and the API. Other files:
//! - worker.rs: the audio thread of each module.
//! - store.rs: the settings in racks.json.
//! - plugin.rs: the plugin that connects the crate to the Tap host.
//! - path.rs: the signal-path step of a module's output (for the SDP).
//! - params.rs: each module's controls as parameters of the Tap's registry (NMOS IS-12 objects, RPC procedures).
//!
//! API:
//! - GET  /api/racks: each rack module (source, channels, settings, meters, input and output peaks).
//! - GET  /api/racks/flows: the flows that a module can take (all MXL domains).
//! - GET  /api/racks/<id>?on=true&<setting>=<v>…: the same as a POST, by URL (the SDP's a=x-wbs-control). It sets
//!   what the query names and gives the module.
//! - POST /api/racks {id, source: "<flow id>"|""}: receive a flow. Empty: stop, and the output flow goes away.
//! - POST /api/racks {id, on: true|false}: switch the module IN or OUT (OUT: the flow passes with no change).
//! - POST /api/racks {id, settings: {...}}: change its controls.
//! - POST /api/racks {id, key: "<flow id>"|""}: the KEY input of a keyed module (the M467). Empty: the module keys
//!   from itself. This is the default (user, 2026-12-04: "default is itself").
//!
//! A rack id is the XTM's: the model, then .2, .3 … for more copies of one model (M466, M466.2 …).
//! The Tap keeps the settings in racks.json beside the log.

mod params;
mod path;
mod plugin;
mod store;
mod worker;
pub use plugin::plug;
pub use store::start;

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock};
use store::save;
use wbs_insert_dsp::{modules_json, Insert, MODULES};
use wbs_mxl::{engine, MxlFlow};
use wbs_rackio::{lock, MAX_CHANNELS};
use worker::set_source;

/// Gives the word in a module's output label: `<source>.<word>`.
///
/// Why: the user sees in the router what a flow went through (Filtered, Equalized, Compressed …).
fn word(model: &str) -> &'static str {
    match model {
        "M404" | "M464" | "M464V" | "M404F" => "Filtered",
        "M466" | "M466C" | "M406B" => "Compressed",
        "M466D" => "DeEssed",
        "M466S" => "Denoised",
        "M467" => "Gated",
        "AEC-1" => "EchoFree",
        "CTC-1" => "Transaural",
        "M425" => "Trimmed",
        "M468S" => "Shuffled",
        "M423" | "DLY-1K" => "Delayed",
        "RBX30" | "REMT" | "M465M" | "M465T" => "Reverbed",
        "RMA-404" => "Defective",
        "SONIC" => "Distorted",
        "M401F" => "FeedbackFree",
        "M466L" => "Limited",
        "M406L" => "Leveled",
        "M417" => "Compensated",
        "M426" => "Shifted",
        "M467E" => "Expanded",
        "M466R" => "RmsLimited",
        "M465E" => "Echoed",
        "M427" => "Flanged",
        "M428" => "FreqShifted",
        "CM-14" | "CM-15" => "Analyzed",
        _ => "Equalized",
    }
}

/// Gives what the face of a rack module shows: the id with the model number of today (AEC-1.2 → M705E.2).
///
/// Why: ids are for good (saved settings, flows and the API use them); the faces got Ward-Beck numbers on 2026-12-17.
fn face_number(id: &str) -> String {
    let model = model_of(id);
    let face = match model {
        "AEC-1" => "M705E",
        "CTC-1" => "M705C",
        "RBX30" => "M465S",
        "REMT" => "M465P",
        "DLY-1K" => "M423K",
        "RMA-404" => "M400F",
        "SONIC" => "M459S",
        _ => return id.to_string(),
    };
    format!("{face}{}", &id[model.len()..])
}

/// Gives the model of a rack id (M466.2 → M466). Why: the DSP and the label word depend on the model only.
fn model_of(id: &str) -> &str {
    id.split('.').next().unwrap_or(id)
}

/// Gives the output flow id of rack module `id` (M462A.3 → wbs-rack-m462a-3).
///
/// Why: the router, the signal path and the devices find a module's output by this id.
pub fn out_flow_id(id: &str) -> String {
    format!("wbs-rack-{}", id.to_ascii_lowercase().replace('.', "-"))
}

/// One rack module: its DSP insert, its source and KEY, its output flow, its peaks and its thread's stop flag.
///
/// Why: the API, the audio thread and the store share this state through the module's mutex.
struct Module {
    insert: Insert,
    source: String,
    source_label: String,
    /// The KEY flow ("": the module keys from itself).
    key: String,
    key_label: String,
    key_peak: Vec<f32>,
    /// The KEY level in dB: the key (its own program, or the KEY flow) goes up or down by this level before the gate
    /// hears it.
    key_db: f32,
    channels: usize,
    rate: u32,
    out: Option<Arc<MxlFlow>>,
    in_peak: Vec<f32>,
    out_peak: Vec<f32>,
    error: String,
    stop: Option<Arc<AtomicBool>>,
}

impl Module {
    /// Makes a module with no source. None: the model has no DSP. Why: `module` makes each new rack id with it.
    fn new(id: &str) -> Option<Module> {
        Some(Module {
            insert: Insert::new(model_of(id))?,
            source: String::new(),
            source_label: String::new(),
            key: String::new(),
            key_label: String::new(),
            key_peak: Vec::new(),
            key_db: 0.0,
            channels: 0,
            rate: 0,
            out: None,
            in_peak: Vec::new(),
            out_peak: Vec::new(),
            error: String::new(),
            stop: None,
        })
    }

    /// Gives the module as GET /api/racks shows it (peaks in dBFS, -120 for silence).
    ///
    /// Why: the face of the module shows its state, settings and meters.
    fn json(&self, id: &str) -> Value {
        let db = |v: &[f32]| v.iter().map(|p| if *p > 1e-6 { (20.0 * p.log10() * 10.0).round() / 10.0 } else { -120.0 }).collect::<Vec<_>>();
        json!({
            "id": id, "module": self.insert.module, "on": self.insert.on, "source": self.source, "source_label": self.source_label,
            "keyed": self.insert.dsp.keyed(), "key": self.key, "key_label": self.key_label, "key_dbfs": db(&self.key_peak), "key_db": self.key_db,
            "channels": self.channels, "rate": self.rate, "settings": self.insert.dsp.settings(), "meters": self.insert.dsp.meters(),
            "out_flow": self.out.as_ref().map(|f| f.flow_id.clone()), "out_label": self.out.as_ref().map(|f| f.label.clone()),
            "in_dbfs": db(&self.in_peak), "out_dbfs": db(&self.out_peak), "error": self.error,
        })
    }
}

/// A module under its own mutex. Why: the audio thread and the API share one module.
type Shared = Arc<Mutex<Module>>;

/// Gives the map of the rack modules by id. Why: all files of the crate find the modules in this one map.
fn state() -> &'static Mutex<BTreeMap<String, Shared>> {
    static S: OnceLock<Mutex<BTreeMap<String, Shared>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(BTreeMap::new()))
}

/// Tells if a rack id is valid: a model with DSP and an optional copy number (M466, M466.2 … M466.999).
///
/// Why: the API must refuse an id that the XTM cannot show. Up to .999 since 2026-12-13: the 128-channel console's
/// CH 49-128 inserts are copies 100 + n (Faders.WBSps.ca names.rs insert_module, M466.149 … M466.228).
fn valid_id(id: &str) -> bool {
    let mut p = id.split('.');
    let model = p.next().unwrap_or_default();
    let copy_ok = p.next().is_none_or(|n| n.parse::<u32>().is_ok_and(|n| (2..1000).contains(&n)));
    MODULES.iter().any(|m| m.id == model) && copy_ok && p.next().is_none()
}

/// Gives the module `id`, and makes it the first time. An invalid id gives an error.
///
/// Why: a POST or racks.json can name a module that is not made yet.
fn module(id: &str) -> Result<Shared, String> {
    if !valid_id(id) {
        return Err(format!("no bucket module '{id}' (a model of {} with an optional .2 … .999)", MODULES.iter().map(|m| m.id).collect::<Vec<_>>().join(", ")));
    }
    let mut s = lock(state());
    if let Some(m) = s.get(id) {
        return Ok(m.clone());
    }
    let new = Module::new(id).ok_or("no such model")?;
    let settings = new.insert.dsp.settings();
    let m = Arc::new(Mutex::new(new));
    s.insert(id.to_string(), m.clone());
    drop(s);
    // its controls as parameters (a path declared before, a model's first copy, is kept)
    params::declare_module(id, &settings);
    Ok(m)
}

/// Gives GET /api/racks: the models, each rack module and the channel limit.
///
/// Why: the FILTERS and COMPRESSOR tabs poll it.
pub fn status() -> Value {
    let s = lock(state());
    let racks: Map<String, Value> = s.iter().map(|(id, m)| (id.clone(), lock(m).json(id))).collect();
    json!({"modules": modules_json(), "racks": racks, "max_channels": MAX_CHANNELS})
}

/// Gives each rack module made so far as a device for GET /api/plugins: the flow that it writes, the program (and
/// KEY) that it reads.
///
/// Why: the plugins list shows each instance of each plugin. The call is fast: it reads the modules under their
/// locks, as `status` does.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let s = lock(state());
    s.iter().map(|(id, m)| device(id, &lock(m))).collect()
}

/// Makes the device of one module. Why: a test can check it with no MXL engine.
fn device(id: &str, m: &Module) -> wbs_plugin::Device {
    wbs_plugin::Device {
        id: id.to_string(),
        label: face_number(id),
        kind: format!("rack-{}", word(model_of(id)).to_ascii_lowercase()),
        on: m.insert.on && m.out.is_some(),
        // (a crossover writes one flow for each way, and no other: worker.rs)
        writes: match m.insert.dsp.ways() {
            n if n > 1 => (1..=n).map(|k| worker::way_flow_id(id, k)).collect(),
            _ => vec![m.out.as_ref().map(|f| f.flow_id.clone()).unwrap_or_else(|| out_flow_id(id))],
        },
        reads: [&m.source, &m.key].into_iter().filter(|f| !f.is_empty()).cloned().collect(),
        endpoints: vec![format!("/api/racks#{id}"), format!("/api/racks/{id}")],
        extra: json!({"module": m.insert.module, "source_label": m.source_label, "key_label": m.key_label,
                      "channels": m.channels, "rate": m.rate, "error": m.error}),
    }
}

/// Gives each flow that a module can take, from each MXL domain (with the racks' own outputs, so that modules make a
/// chain).
///
/// Why: the module's SOURCE and KEY lists show these flows. Only audio flows with 1 … MAX_CHANNELS channels count.
pub fn flows() -> Value {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    let mut add = |id: String, label: String, ch: u64, rate: u64, domain: String| {
        if !id.is_empty() && seen.insert(id.clone()) && (1..=MAX_CHANNELS as u64).contains(&ch) {
            out.push(json!({"id": id, "label": label, "channels": ch, "rate": rate, "domain": domain}));
        }
    };
    let e = engine();
    for id in e.flow_ids() {
        if let Some(f) = e.flow(&id) {
            add(id, f.label.clone(), f.channel_count as u64, f.sample_rate as u64, e.domain_id());
        }
    }
    if let Value::Object(domains) = e.scan_all_domains() {
        for dom in domains.values() {
            let dl = dom.get("label").and_then(Value::as_str).unwrap_or_default().to_string();
            for f in dom.get("flows").and_then(Value::as_array).into_iter().flatten() {
                if f.get("format").and_then(Value::as_str).is_some_and(|x| !x.contains("audio")) {
                    continue;
                }
                let num = |v: Option<&Value>| v.and_then(|x| x.as_u64().or_else(|| x.get("numerator").and_then(Value::as_u64))).unwrap_or(0);
                let id = f.get("flow_id").or_else(|| f.get("id")).and_then(Value::as_str).unwrap_or_default().to_string();
                let label = f.get("label").and_then(Value::as_str).unwrap_or(&id).to_string();
                add(id, label, num(f.get("channel_count")), num(f.get("sample_rate")), dl.clone());
            }
        }
    }
    // A process with no engine (WBS_PROCESSES=racks) has no scan: the flows of the other TAP processes, of the plugins
    // (REAPER's tracks) and of other MXL programs come from their flow_def.json (user, 2026-12-14: "this stream manager
    // is not showing everything", "I can see the reaper in the rx-8 router... but not in the console inputs").
    listed(std::path::Path::new(&e.shm_base_dir()), 0, &mut add);
    json!({"flows": out})
}

/// Gives `add` each audio flow that has a flow_def.json below `dir` (domains in domains, at most 4 deep):
/// (id, label, channels, rate, domain folder).
///
/// Why: it reads the descriptions only. Opening a flow asks its writer to make its ring (rings on want), so a list
/// that opened each one would wake every flow of the Tap.
fn listed(dir: &std::path::Path, depth: usize, add: &mut dyn FnMut(String, String, u64, u64, String)) {
    let mut dirs: Vec<_> = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|d| d.path()).filter(|p| p.is_dir()).collect();
    dirs.sort();
    for p in dirs {
        let Ok(b) = std::fs::read(p.join("flow_def.json")) else {
            if depth < 4 {
                listed(&p, depth + 1, add);
            }
            continue;
        };
        let Ok(f) = serde_json::from_slice::<Value>(&b) else { continue };
        if f["format"].as_str().is_some_and(|x| !x.contains("audio")) {
            continue;
        }
        let num = |v: &Value| v.as_u64().or_else(|| v["numerator"].as_u64()).unwrap_or(0);
        let name = |p: Option<&std::path::Path>| p.and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or_default().to_string();
        let id = f["flow_id"].as_str().or_else(|| f["id"].as_str()).map(String::from).unwrap_or_else(|| name(Some(&p)).trim_end_matches(".mxl-flow").to_string());
        let label = f["label"].as_str().unwrap_or(&id).to_string();
        add(id, label, num(&f["channel_count"]), num(&f["sample_rate"]), name(p.parent()));
    }
}

#[cfg(test)]
mod flow_list_tests {
    #[test]
    fn every_domain_is_listed_and_video_is_not() {
        let base = std::env::temp_dir().join(format!("wbs-racks-flows-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for (d, def) in [
            ("domain-home/wbs-a", r#"{"label":"A","channel_count":2,"sample_rate":48000}"#),
            ("domain-wbs-plugins/u-1.mxl-flow", r#"{"id":"u-1","label":"REAPER 1 kick","format":"urn:x-nmos:format:audio","channel_count":2,"sample_rate":{"numerator":48000,"denominator":1}}"#),
            ("domain-x/domain-y/v.mxl-flow", r#"{"id":"v","format":"urn:x-nmos:format:video"}"#),
        ] {
            std::fs::create_dir_all(base.join(d)).unwrap();
            std::fs::write(base.join(d).join("flow_def.json"), def).unwrap();
        }
        let mut got = Vec::new();
        super::listed(&base, 0, &mut |id, label, ch, rate, dom| got.push((id, label, ch, rate, dom)));
        let s = |x: &str| x.to_string();
        assert_eq!(got, vec![(s("wbs-a"), s("A"), 2, 48000, s("domain-home")), (s("u-1"), s("REAPER 1 kick"), 2, 48000, s("domain-wbs-plugins"))]);
        let _ = std::fs::remove_dir_all(&base);
    }
}

/// Does one POST /api/racks (on, settings, key_db, key, source) and gives the module.
///
/// Why: the face of each module sends its changes with this call. Each POST saves racks.json.
pub fn post(d: &Map<String, Value>) -> Result<Value, String> {
    let id = d.get("id").and_then(Value::as_str).ok_or("id is missing")?.to_string();
    let m = module(&id)?;
    if let Some(on) = d.get("on") {
        let on = wbs_pyshim::truthy(on);
        lock(&m).insert.on = on;
        wbs_log::info("racks", &format!("{id} switched {}", if on { "in" } else { "out" }));
    }
    if let Some(Value::Object(ch)) = d.get("settings") {
        let mut g = lock(&m);
        g.insert.dsp.set(ch).map_err(|e| format!("{id}: {e}"))?;
    }
    if let Some(v) = d.get("key_db") {
        // The KEY level (user, 2026-12-04: "a KEY level above the ATTEN"): -20 … +20 dB.
        let v = v.as_f64().ok_or("key_db must be a number (-20 … +20 dB)")? as f32;
        let mut g = lock(&m);
        if !g.insert.dsp.keyed() {
            return Err(format!("{id} has no KEY input"));
        }
        g.key_db = v.clamp(-20.0, 20.0);
    }
    if let Some(k) = d.get("key") {
        let k = k.as_str().unwrap_or_default().trim().to_string();
        if !lock(&m).insert.dsp.keyed() && !k.is_empty() {
            return Err(format!("{id} has no KEY input"));
        }
        if k == out_flow_id(&id) {
            return Err(format!("{id} cannot key from its own output"));
        }
        let (changed, src) = {
            let mut g = lock(&m);
            let changed = g.key != k;
            g.key = k;
            g.key_label.clear();
            g.key_peak.clear();
            (changed, g.source.clone())
        };
        if changed && !src.is_empty() {
            // The thread opens the KEY when it starts. Start the thread again.
            lock(&m).source.clear();
            set_source(&id, &m, src);
        }
    }
    if let Some(src) = d.get("source") {
        let src = src.as_str().unwrap_or_default().trim().to_string();
        if src == out_flow_id(&id) {
            return Err(format!("{id} cannot take its own output"));
        }
        set_source(&id, &m, src);
    }
    save();
    let v = lock(&m).json(&id);
    Ok(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_one_per_module() {
        let mut m = Module::new("M466.2").unwrap();
        m.source = "wbs-router-out-1".into();
        let d = device("M466.2", &m);
        assert_eq!((d.kind.as_str(), d.writes[0].as_str(), d.reads[0].as_str()), ("rack-compressed", "wbs-rack-m466-2", "wbs-router-out-1"));
        assert!(!d.on, "no output flow yet");
        // The M418 writes its ways, not an output of its own (XTM.WBSps.ca#165: its OUT meter stayed SILENT).
        let x = device("M418.3", &Module::new("M418.3").unwrap());
        assert!(x.writes.len() > 1 && x.writes[0] == "wbs-xov-3-1", "{:?}", x.writes);
        assert_eq!(d.endpoints[0], "/api/racks#M466.2");
    }

    #[test]
    fn ids_and_words() {
        assert!(valid_id("M466") && valid_id("M466.2") && valid_id("M462B.5"));
        assert!(!valid_id("M466.1") && !valid_id("M999") && !valid_id("M466.2.3"));
        assert!(valid_id("M466.228") && valid_id("M462B.149") && !valid_id("M466.1000"), "the console's CH 49-128 inserts");
        assert_eq!(out_flow_id("M462A.3"), "wbs-rack-m462a-3");
        assert_eq!(word("M464"), "Filtered");
        assert_eq!(word("M462B"), "Equalized");
        // Only an equalizer says Equalized: a new module gets its own word.
        let eq: Vec<&str> = MODULES.iter().map(|m| m.id).filter(|id| word(id) == "Equalized").collect();
        assert_eq!(eq, ["M402B", "M462", "M462A", "M462B", "M462P", "M402G", "M418"]);
    }
}
