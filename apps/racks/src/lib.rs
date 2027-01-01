// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The FILTERS and DYNAMICS racks (the XTM (Ward-Beck XTM console)'s FILTERS and COMPRESSOR tabs). Each module in them is an MXL (Media eXchange Layer) receiver,
//! the module's DSP (Digital Signal Processing) and an MXL transmitter.
//!
//! Why: the racks put the module DSP (wbs-insert-dsp, the Rust DSP of the module repositories) on any flow, as
//! inserts on the router's flows.
//!
//! A module reads the flow that it gets (any domain, 1 … 64 channels, any rate). It writes its own flow with the
//! same number of channels at the same rate. The label of the output comes from the source:
//! - `<source>.Filtered` (M404, M464, M464V, M404F)
//! - `<source>.Equalized` (M402B, M462, M462A, M462B, M462P, M402G, and the McCurdy filters M462N, M462D, M462S, M462T)
//! - the M418 Crossover: no one output; each way its own flow `wbs-xov-<n>-<way>`, `<source>.Way<k>` (worker.rs)
//! - `<source>.Compressed` (M466, M466C, M406B, M406K the McCurdy compressor), `<source>.DeEssed` (M466D)
//! - `<source>.Denoised` (M466S)
//! - `<source>.Gated` (M467)
//! - `<source>.EchoFree` (M705E), `<source>.Transaural` (M705C)
//! - `<source>.Shuffled` (M468S Channel Shuffler, beside TRIM)
//! - `<source>.Trimmed` (M425), `<source>.Delayed` (M423, M423K), `<source>.Reverbed` (M465S, M465P), `<source>.Defective` (M400F), `<source>.Distorted` (M459S), `<source>.FeedbackFree` (M401F)
//! - `<source>.Limited` (M466X Multiband Limiter; M466L, in TRUE PEAK the LEVEL rack's look-ahead true peak limiter, was the M466P), `<source>.Leveled` (M406L), `<source>.Compensated` (M417)
//! - `<source>.Shifted` (M426 Pitch Shifter, REVERB rack 2)
//! - `<source>.Expanded` (M467E Expander), `<source>.RmsLimited` (M466R RMS (Root Mean Square) Limiter): LEVEL rack 3
//! - `<source>.Echoed` (M465E Multi-tap Echo), `<source>.Flanged` (M427 Flanger), `<source>.FreqShifted` (M428 Frequency Shifter): REVERB rack 3
//! - `<source>.Analyzed` (CM-14 Real-time Analyser, CM-15 Transfer Function Analyser: the audio passes untouched)
//!
//! A module can take the flow of another module, so modules make a chain. The dynamics are linked: one detector
//! reads all channels.
//!
//! This file holds the modules' state and the API (Application Programming Interface). Other files:
//! - worker.rs: the audio thread of each module.
//! - store.rs: the settings in racks.json.
//! - sidechain.rs: the two filter bands before the detector of a keyed module.
//! - gang.rs: the GANGED DELAY's controller.
//! - pair.rs: the A and B settings of an equaliser.
//! - plugin.rs: the plugin that connects the crate to the Tap host.
//! - path.rs: the signal-path step of a module's output (for the SDP (Session Description Protocol)).
//! - params.rs: each module's controls as parameters of the Tap's registry (NMOS (Networked Media Open Specifications) IS-12 objects, RPC (Remote Procedure Call) procedures).
//!
//! API:
//! - GET  /api/racks: each rack module (source, channels, settings, meters, input and output peaks).
//! - GET  /api/racks/flows: the flows that a module can take (all MXL domains).
//! - GET  /api/racks/<id>?on=true&<setting>=<v>…: the same as a POST, by URL (Uniform Resource Locator) (the SDP's a=x-wbs-control). It sets
//!   what the query names and gives the module. With no settings it only reads: it gives a module that is made (404
//!   for one that is not) and makes none.
//! - GET and POST /api/racks/gang: the GANGED DELAY's controller (gang.rs).
//! - POST /api/racks {id, source: "<flow id>"|""}: receive a flow. Empty: stop, and the output flow goes away.
//! - POST /api/racks {id, on: true|false}: switch the module IN or OUT (OUT: the flow passes with no change).
//! - POST /api/racks {id, settings: {...}}: change its controls.
//! - POST /api/racks {id, use: "B"}, {id, copy_to: "B"}, {id, pair: {in_use, A, B}} and GET /api/racks/pairs: the A and
//!   B settings of an equaliser (pair.rs).
//! - POST /api/racks {id, key: "<flow id>"|""}: the KEY input of a keyed module (the M467). Empty: the module keys
//!   from itself. This is the default (user, 2026-12-04: "default is itself").
//! - POST /api/racks {id, sidechain: {on, bands: [{shape, frequency_hz, gain_db, q}, {…}]}}: the sidechain equaliser
//!   of a keyed module (shape: off, low_cut, low_shelf, bell, high_shelf, high_cut). The detector only.
//! - POST /api/racks {id, video: {source, cover}}: the picture the M423 delays with its sound (video.rs).
//!
//! A rack id is the XTM's: the model, then .2, .3 … for more copies of one model (M466, M466.2 …).
//! The Tap keeps the settings in racks.json beside the log.

mod clerk;
mod gang;
mod known_names;
mod pair;
mod params;
mod path;
mod plugin;
mod sidechain;
mod store;
mod video;
mod worker;
pub use pair::pairs;
pub use plugin::plug;
pub use store::start;

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::sync::atomic::AtomicBool;
use std::sync::{Arc, Mutex, OnceLock};
use store::save;
use wbs_insert_dsp::{modules_json, InsertSlot, MODULES};
use wbs_mxl::{engine, MxlFlow};
use wbs_rackio::{lock, MAXIMUM_CHANNELS};
use worker::set_source;

/// The program of this plugin that runs apart from the Tap: the M423's picture delay. None for other arguments.
pub fn subcommand(arguments: &[String]) -> Option<i32> {
    (arguments.first()? == wbs_video_delay::FLAG).then(|| wbs_video_delay::run(&arguments[1..]))
}

/// Gives the word in a module's output label: `<source>.<word>`.
///
/// Why: the user sees in the router what a flow went through (Filtered, Equalized, Compressed …).
fn word(model: &str) -> &'static str {
    match model {
        "M404" | "M464" | "M464V" | "M404F" => "Filtered",
        "M466" | "M466C" | "M406B" | "M406K" => "Compressed",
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
        "M466L" | "M466X" => "Limited",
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
    id.split(['.', '@']).next().unwrap_or(id)
}

/// Gives the console that rack module `id` belongs to (`M466@Pauline` → `Pauline`), or None: the rack's own.
///
/// Why: each module of a console is its own, with its own input, output and settings, declared under the console's
/// name (user, 2026-12-30: "anything that is in the console become unique to it").
fn console_of(id: &str) -> Option<&str> {
    id.split_once('@').map(|(_, console)| console)
}

/// Gives the output flow id of rack module `id` (M462A.3 → wbs-rack-m462a-3).
///
/// Why: the router, the signal path and the devices find a module's output by this id.
pub fn out_flow_id(id: &str) -> String {
    format!("wbs-rack-{}", id.to_ascii_lowercase().replace('.', "-").replace('@', "-at-"))
}

/// One rack module: its DSP insert, its source and KEY, its output flow, its peaks and its thread's stop flag.
///
/// Why: the API, the audio thread and the store share this state through the module's mutex.
struct Module {
    /// The DSP (Digital Signal Processing) insert with the setting in use.
    insert: InsertSlot,
    /// The A and B settings of an equaliser: the letter in use, and the other setting (pair.rs).
    pair: pair::Pair,
    /// The insert that was in use before the last change of letter, while it is still heard.
    leaving: Option<pair::Leaving>,
    source: String,
    source_label: String,
    /// The KEY flow ("": the module keys from itself).
    key: String,
    key_label: String,
    key_peak: Vec<f32>,
    /// The KEY level in decibels: the key (its own program, or the KEY flow) goes up or down by this level before the gate
    /// hears it.
    key_decibels: f32,
    sidechain: sidechain::Sidechain,
    channels: usize,
    rate: u32,
    out: Option<Arc<MxlFlow>>,
    in_peak: Vec<f32>,
    out_peak: Vec<f32>,
    error: String,
    stop: Option<Arc<AtomicBool>>,
    /// The picture this module delays with its sound (the M423), and what video.rs last said about it.
    video: video::Setting,
    video_status: Option<Value>,
}

impl Module {
    /// Makes a module with no source. None: the model has no DSP. Why: `module` makes each new rack id with it.
    fn new(id: &str) -> Option<Module> {
        Some(Module {
            insert: InsertSlot::new(model_of(id))?,
            pair: pair::Pair::default(),
            leaving: None,
            source: String::new(),
            source_label: String::new(),
            key: String::new(),
            key_label: String::new(),
            key_peak: Vec::with_capacity(MAXIMUM_CHANNELS),
            key_decibels: 0.0,
            sidechain: sidechain::Sidechain::default(),
            channels: 0,
            rate: 0,
            out: None,
            in_peak: Vec::with_capacity(MAXIMUM_CHANNELS),
            out_peak: Vec::with_capacity(MAXIMUM_CHANNELS),
            error: String::new(),
            stop: None,
            video: video::Setting::default(),
            video_status: None,
        })
    }

    /// Copies what GET /api/racks tells of the module.
    ///
    /// Why: the audio thread waits for the module's lock, so a route holds it for this copy only and builds the answer
    /// after that (WardBeckSystems/WBSps.ca-Site-building-tools#64).
    fn snapshot(&self) -> Snapshot {
        let settings = self.insert.dsp.settings();
        Snapshot {
            module: self.insert.module,
            on: self.insert.on,
            is_keyed: self.insert.dsp.keyed(),
            pair: pair::told(&self.pair, self.insert.module, &settings, self.insert.on),
            pair_saved: pair::saved(&self.pair),
            settings,
            meters: self.insert.dsp.meters(),
            source: self.source.clone(),
            source_label: self.source_label.clone(),
            key: self.key.clone(),
            key_label: self.key_label.clone(),
            key_peak: self.key_peak.clone(),
            key_decibels: self.key_decibels,
            sidechain: self.sidechain.setting,
            channels: self.channels,
            rate: self.rate,
            out: self.out.as_ref().map(|flow| (flow.flow_id.clone(), flow.label.clone())),
            in_peak: self.in_peak.clone(),
            out_peak: self.out_peak.clone(),
            error: self.error.clone(),
            video: self.video.clone(),
            video_status: self.video_status.clone(),
        }
    }
}

/// A copy of what GET /api/racks tells of a module, with no lock.
struct Snapshot {
    module: &'static str,
    on: bool,
    is_keyed: bool,
    /// What GET /api/racks tells of the A and B settings. None: the model has no pair.
    pair: Option<Value>,
    /// The pair as racks.json keeps it. None: B was never made.
    pair_saved: Option<Value>,
    settings: Value,
    meters: Value,
    source: String,
    source_label: String,
    key: String,
    key_label: String,
    key_peak: Vec<f32>,
    key_decibels: f32,
    sidechain: sidechain::Setting,
    channels: usize,
    rate: u32,
    /// The id and the label of the output flow. Why not the flow: the last holder of a flow closes its files.
    out: Option<(String, String)>,
    in_peak: Vec<f32>,
    out_peak: Vec<f32>,
    error: String,
    video: video::Setting,
    video_status: Option<Value>,
}

impl Snapshot {
    /// Gives the module as GET /api/racks shows it (peaks in dBFS, -120 for silence).
    ///
    /// Why: the face of the module shows its state, settings and meters.
    fn json(self, id: &str) -> Value {
        let decibels_of = |peaks: &[f32]| peaks.iter().map(|peak| if *peak > 1e-6 { (20.0 * peak.log10() * 10.0).round() / 10.0 } else { -120.0 }).collect::<Vec<_>>();
        let mut meters = self.meters;
        if let Some(video) = self.video_status {
            meters["video_alarm"] = json!(video["alarm"].as_str().is_some_and(|alarm| !alarm.is_empty()));
            meters["video"] = video;
        }
        // A module can say itself what is wrong with it (the M423 with no memory for its TIME).
        let error = if self.error.is_empty() { meters["error"].as_str().unwrap_or_default().to_string() } else { self.error };
        let (out_flow, out_label) = self.out.unzip();
        let mut told = json!({
            "id": id, "module": self.module, "video": self.video, "on": self.on, "source": self.source, "source_label": self.source_label,
            "keyed": self.is_keyed, "key": self.key, "key_label": self.key_label, "key_dbfs": decibels_of(&self.key_peak), "key_db": self.key_decibels,
            "sidechain": self.is_keyed.then_some(self.sidechain),
            "channels": self.channels, "rate": self.rate, "settings": self.settings, "meters": meters,
            "out_flow": out_flow, "out_label": out_label,
            "in_dbfs": decibels_of(&self.in_peak), "out_dbfs": decibels_of(&self.out_peak), "error": error,
        });
        // Only an equaliser has the key: the answer of each other module stays as it was.
        if let Some(pair) = self.pair {
            told["pair"] = pair;
        }
        told
    }
}

/// Gives module `id` as GET /api/racks shows it. The module's lock is held for the copy only.
fn json_of(id: &str, module: &Shared) -> Value {
    let (snapshot, gone) = {
        let mut locked = lock(module);
        (locked.snapshot(), pair::retire(&mut locked))
    };
    // (the insert that left after a change of letter is freed here, with no lock: the audio thread frees nothing)
    drop(gone);
    snapshot.json(id)
}

/// A module under its own mutex. Why: the audio thread and the API share one module.
type Shared = Arc<Mutex<Module>>;

/// Gives the map of the rack modules by id. Why: all files of the crate find the modules in this one map.
fn state() -> &'static Mutex<BTreeMap<String, Shared>> {
    static STATE: OnceLock<Mutex<BTreeMap<String, Shared>>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(BTreeMap::new()))
}

/// Tells if a rack id is valid: a model with DSP and an optional copy number (M466, M466.2 … M466.999).
///
/// Why: the API must refuse an id that the XTM cannot show. Up to .999 since 2026-12-13: the 128-channel console's
/// channel 49-128 inserts are copies 100 + n (Faders.WBSps.ca names.rs insert_module, M466.149 … M466.228).
fn valid_id(id: &str) -> bool {
    let console_ok = console_of(id).is_none_or(|console| (1..=16).contains(&console.len()) && console.chars().all(|character| character.is_ascii_alphanumeric() || character == '_' || character == '-'));
    let mut parts = id.split('@').next().unwrap_or_default().split('.');
    let model = parts.next().unwrap_or_default();
    let copy_ok = parts.next().is_none_or(|copy| copy.parse::<u32>().is_ok_and(|copy_number| (2..1000).contains(&copy_number) && copy_number.to_string() == copy));
    MODULES.iter().any(|known| known.id == model) && copy_ok && console_ok && parts.next().is_none()
}

/// The most rack modules of one Tap. Why: each new id makes a module that stays until the Tap stops, so a caller must not
/// be able to make them without end (WardBeckSystems/WBSps.ca-Site-building-tools#41). 64 consoles with the 228 inserts
/// of a full console each are 14 592; nothing near that is in use.
pub(crate) const MOST_MODULES: usize = 16_384;

/// Gives the module `id` as GET /api/racks shows it, or None when it is not made. It makes nothing.
///
/// Why: a GET of a module address with no settings only reads (plugin.rs `by_url`).
pub fn read(id: &str) -> Option<Value> {
    existing(id).map(|module| json_of(id, &module))
}

/// Gives the module `id`, and makes it the first time. An invalid id gives an error.
///
/// Why: a POST or racks.json can name a module that is not made yet.
fn module(id: &str) -> Result<Shared, String> {
    if !valid_id(id) {
        return Err(format!("no bucket module '{id}' (a model of {} with an optional .2 … .999)", MODULES.iter().map(|known| known.id).collect::<Vec<_>>().join(", ")));
    }
    let mut locked = lock(state());
    if let Some(existing) = locked.get(id) {
        return Ok(existing.clone());
    }
    if locked.len() >= MOST_MODULES {
        return Err(format!("no room for {id}: {MOST_MODULES} rack modules are made"));
    }
    let new = Module::new(id).ok_or("no such model")?;
    let settings = new.insert.dsp.settings();
    let shared = Arc::new(Mutex::new(new));
    locked.insert(id.to_string(), shared.clone());
    drop(locked);
    // its controls as parameters (a path declared before, a model's first copy, is kept)
    params::declare_module(id, &settings);
    Ok(shared)
}

/// Gives each rack module made so far with its id.
///
/// Why: whoever goes through the modules waits for the lock of each one, and must not hold the map's meanwhile.
fn all_modules() -> Vec<(String, Shared)> {
    lock(state()).iter().map(|(id, module)| (id.clone(), module.clone())).collect()
}

/// Gives the module `id` if it is made. Why: the GANGED DELAY sets the engines that are there and makes none.
fn existing(id: &str) -> Option<Shared> {
    lock(state()).get(id).cloned()
}

/// Gives GET /api/racks: the models, each rack module and the channel limit.
///
/// Why: the FILTERS and COMPRESSOR tabs poll it. It holds one module's lock at a time, for a short copy.
pub fn status() -> Value {
    let racks: Map<String, Value> = all_modules().into_iter().map(|(id, module)| {
        let rack = json_of(&id, &module);
        (id, rack)
    }).collect();
    json!({"modules": modules_json(), "racks": racks, "max_channels": MAXIMUM_CHANNELS})
}

/// Gives each rack module made so far as a device for GET /api/plugins: the flow that it writes, the program (and
/// KEY) that it reads.
///
/// Why: the plugins list shows each instance of each plugin. The call is fast: it reads the modules under their
/// locks, as `status` does.
pub fn devices() -> Vec<wbs_plugin::Device> {
    all_modules().iter().map(|(id, module)| device(id, &lock(module))).collect()
}

/// Makes the device of one module. Why: a test can check it with no MXL engine.
fn device(id: &str, module: &Module) -> wbs_plugin::Device {
    wbs_plugin::Device {
        id: id.to_string(),
        label: face_number(id),
        kind: format!("rack-{}", word(model_of(id)).to_ascii_lowercase()),
        on: module.insert.on && module.out.is_some(),
        // (a crossover writes one flow for each way, and no other: worker.rs)
        writes: match module.insert.dsp.ways() {
            n if n > 1 => (1..=n).map(|way| clerk::way_flow_id(id, way)).collect(),
            _ => vec![module.out.as_ref().map(|flow| flow.flow_id.clone()).unwrap_or_else(|| out_flow_id(id))],
        },
        reads: [&module.source, &module.key].into_iter().filter(|flow| !flow.is_empty()).cloned().collect(),
        endpoints: vec![format!("/api/racks#{id}"), format!("/api/racks/{id}")],
        // one input place (the source), listed also while nothing is connected (XTM (Ward-Beck XTM console) issue 260)
        extra: json!({"module": module.insert.module, "source_label": module.source_label, "key_label": module.key_label,
                      "channels": module.channels, "rate": module.rate, "error": module.error, "input_places": 1}),
    }
}

/// Gives each flow that a module can take, from each MXL domain (with the racks' own outputs, so that modules make a
/// chain).
///
/// Why: the module's SOURCE and KEY lists show these flows. Only audio flows with 1 … MAXIMUM_CHANNELS channels count.
pub fn flows() -> Value {
    let mut seen = std::collections::BTreeSet::new();
    let mut out = Vec::new();
    let mut add = |id: String, label: String, channel_count: u64, rate: u64, domain: String| {
        if !id.is_empty() && seen.insert(id.clone()) && (1..=MAXIMUM_CHANNELS as u64).contains(&channel_count) {
            out.push(json!({"id": id, "label": label, "channels": channel_count, "rate": rate, "domain": domain}));
        }
    };
    let mxl_engine = engine();
    for id in mxl_engine.flow_ids() {
        if let Some(flow) = mxl_engine.flow(&id) {
            add(id, flow.label.clone(), flow.channel_count as u64, flow.sample_rate as u64, mxl_engine.domain_id());
        }
    }
    if let Value::Object(domains) = mxl_engine.scan_all_domains() {
        for domain in domains.values() {
            let domain_label = domain.get("label").and_then(Value::as_str).unwrap_or_default().to_string();
            for flow in domain.get("flows").and_then(Value::as_array).into_iter().flatten() {
                if flow.get("format").and_then(Value::as_str).is_some_and(|format| !format.contains("audio")) {
                    continue;
                }
                let number_of = |value: Option<&Value>| value.and_then(|present| present.as_u64().or_else(|| present.get("numerator").and_then(Value::as_u64))).unwrap_or(0);
                let id = flow.get("flow_id").or_else(|| flow.get("id")).and_then(Value::as_str).unwrap_or_default().to_string();
                let label = flow.get("label").and_then(Value::as_str).unwrap_or(&id).to_string();
                add(id, label, number_of(flow.get("channel_count")), number_of(flow.get("sample_rate")), domain_label.clone());
            }
        }
    }
    // A process with no engine (WBS_PROCESSES=racks) has no scan: the flows of the other TAP processes, of the plugins
    // (REAPER's tracks) and of other MXL programs come from their flow_def.json (user, 2026-12-14: "this stream manager
    // is not showing everything", "I can see the reaper in the rx-8 router... but not in the console inputs").
    listed(std::path::Path::new(&mxl_engine.shared_memory_base_folder()), 0, &mut add);
    // `away`: the kept names of the flows that are not in the list now, so that a picker of a missing source shows
    // its name (known_names.rs; XTM issue WardBeckSystems/XTM.WBSps.ca#444)
    let away = known_names::away_of(&out);
    json!({"flows": out, "away": away})
}

/// Gives `add` each audio flow that has a flow_def.json below `folder` (domains in domains, at most 4 deep):
/// (id, label, channels, rate, domain folder).
///
/// Why: it reads the descriptions only. Opening a flow asks its writer to make its ring (rings on want), so a list
/// that opened each one would wake every flow of the Tap.
fn listed(folder: &std::path::Path, depth: usize, add: &mut dyn FnMut(String, String, u64, u64, String)) {
    let mut folders: Vec<_> = std::fs::read_dir(folder).into_iter().flatten().flatten().map(|entry| entry.path()).filter(|path| path.is_dir()).collect();
    folders.sort();
    for path in folders {
        let Ok(bytes) = std::fs::read(path.join("flow_def.json")) else {
            if depth < 4 {
                listed(&path, depth + 1, add);
            }
            continue;
        };
        let Ok(definition) = serde_json::from_slice::<Value>(&bytes) else { continue };
        if definition["format"].as_str().is_some_and(|format| !format.contains("audio")) {
            continue;
        }
        let number_of = |value: &Value| value.as_u64().or_else(|| value["numerator"].as_u64()).unwrap_or(0);
        let name = |path: Option<&std::path::Path>| path.and_then(|path| path.file_name()).and_then(|name| name.to_str()).unwrap_or_default().to_string();
        let id = definition["flow_id"].as_str().or_else(|| definition["id"].as_str()).map(String::from).unwrap_or_else(|| name(Some(&path)).trim_end_matches(".mxl-flow").to_string());
        let label = definition["label"].as_str().unwrap_or(&id).to_string();
        add(id, label, number_of(&definition["channel_count"]), number_of(&definition["sample_rate"]), name(path.parent()));
    }
}

#[cfg(test)]
mod flow_list_tests {
    #[test]
    fn every_domain_is_listed_and_video_is_not() {
        let base = std::env::temp_dir().join(format!("wbs-racks-flows-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        for (folder, definition) in [
            ("domain-home/wbs-a", r#"{"label":"A","channel_count":2,"sample_rate":48000}"#),
            ("domain-wbs-plugins/u-1.mxl-flow", r#"{"id":"u-1","label":"REAPER 1 kick","format":"urn:x-nmos:format:audio","channel_count":2,"sample_rate":{"numerator":48000,"denominator":1}}"#),
            ("domain-x/domain-y/v.mxl-flow", r#"{"id":"v","format":"urn:x-nmos:format:video"}"#),
        ] {
            std::fs::create_dir_all(base.join(folder)).unwrap();
            std::fs::write(base.join(folder).join("flow_def.json"), definition).unwrap();
        }
        let mut got = Vec::new();
        super::listed(&base, 0, &mut |id, label, channels, rate, domain| got.push((id, label, channels, rate, domain)));
        let owned = |text: &str| text.to_string();
        assert_eq!(got, vec![(owned("wbs-a"), owned("A"), 2, 48000, owned("domain-home")), (owned("u-1"), owned("REAPER 1 kick"), 2, 48000, owned("domain-wbs-plugins"))]);
        let _ = std::fs::remove_dir_all(&base);
    }
}

/// Does one POST /api/racks (on, settings, key_db, key, source) and gives the module.
///
/// Why: the face of each module sends its changes with this call. Each POST saves racks.json.
pub fn post(fields: &Map<String, Value>) -> Result<Value, String> {
    let id = fields.get("id").and_then(Value::as_str).ok_or("id is missing")?.to_string();
    let module = module(&id)?;
    if let Some(on) = fields.get("on") {
        let on = wbs_values::is_switched_on(on);
        lock(&module).insert.on = on;
        wbs_log::information("racks", &format!("{id} switched {}", if on { "in" } else { "out" }));
    }
    if let Some(Value::Object(settings)) = fields.get("settings") {
        let mut locked = lock(&module);
        locked.insert.dsp.set(settings).map_err(|error| format!("{id}: {error}"))?;
    }
    pair::post(&id, &module, fields)?;
    sidechain::post(&mut lock(&module), &id, fields)?;
    if let Some(requested) = fields.get("key_db") {
        // The KEY level (user, 2026-12-04: "a KEY level above the ATTEN"): -20 … +20 decibels.
        let level = requested.as_f64().ok_or("key_db must be a number (-20 … +20 dB)")? as f32;
        let mut locked = lock(&module);
        if !locked.insert.dsp.keyed() {
            return Err(format!("{id} has no KEY input"));
        }
        locked.key_decibels = level.clamp(-20.0, 20.0);
    }
    if let Some(requested) = fields.get("key") {
        let key = requested.as_str().unwrap_or_default().trim().to_string();
        if !lock(&module).insert.dsp.keyed() && !key.is_empty() {
            return Err(format!("{id} has no KEY input"));
        }
        if key == out_flow_id(&id) {
            return Err(format!("{id} cannot key from its own output"));
        }
        let (changed, source) = {
            let mut locked = lock(&module);
            let changed = locked.key != key;
            locked.key = key;
            locked.key_label.clear();
            locked.key_peak.clear();
            (changed, locked.source.clone())
        };
        if changed && !source.is_empty() {
            // The thread opens the KEY when it starts. Start the thread again.
            lock(&module).source.clear();
            set_source(&id, &module, source);
        }
    }
    if let Some(requested) = fields.get("video") {
        video::take(&id, &mut lock(&module).video, requested)?;
        video::start();
    }
    if let Some(requested) = fields.get("source") {
        let source = requested.as_str().unwrap_or_default().trim().to_string();
        if source == out_flow_id(&id) {
            return Err(format!("{id} cannot take its own output"));
        }
        // The other order of the same loop (Ward-Beck-Audio-Tap#118): the router takes the module first, then the
        // module asks for that router output. No lock of the racks is held: the walk asks the racks' own lookup.
        if wbs_plugin::path::upstream(&source).contains(&out_flow_id(&id)) {
            return Err(format!("{id} cannot take {source}, because {source} is already fed by {id} (a loop: feedback)"));
        }
        set_source(&id, &module, source);
    }
    save();
    Ok(json_of(&id, &module))
}

/// The locks that a route holds while it answers.
#[cfg(test)]
mod lock_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_console_has_its_own_instance_of_a_module() {
        assert!(valid_id("M466@Pauline") && valid_id("M466.2@Pauline"));
        assert!(!valid_id("M466@") && !valid_id("M466@two words") && !valid_id("M466@seventeen-letters"));
        assert!(valid_id("M466.999") && ["M466.02", "M466.+2", "M466.002", "M466."].iter().all(|id| !valid_id(id)), "one spelling for each");
        assert_eq!(model_of("M466@Pauline"), "M466");
        assert_eq!(out_flow_id("M466.2@Pauline"), "wbs-rack-m466-2-at-pauline");
        assert_ne!(out_flow_id("M466@2"), out_flow_id("M466.2"));
    }

    #[test]
    fn devices_one_per_module() {
        let mut module = Module::new("M466.2").unwrap();
        module.source = "wbs-router-out-1".into();
        let first = device("M466.2", &module);
        assert_eq!((first.kind.as_str(), first.writes[0].as_str(), first.reads[0].as_str()), ("rack-compressed", "wbs-rack-m466-2", "wbs-router-out-1"));
        assert!(!first.on, "no output flow yet");
        // The M418 writes its ways, not an output of its own (XTM.WBSps.ca#165: its OUT meter stayed SILENT).
        let split_device = device("M418.3", &Module::new("M418.3").unwrap());
        assert!(split_device.writes.len() > 1 && split_device.writes[0] == "wbs-xov-3-1", "{:?}", split_device.writes);
        assert_eq!(first.endpoints[0], "/api/racks#M466.2");
    }

    /// Checks that a module refuses a source that its own output feeds (Ward-Beck-Audio-Tap#118).
    #[test]
    fn a_source_that_the_module_feeds_is_refused() {
        wbs_plugin::path::provide(|flow| (flow == "test-router-after-module").then(|| wbs_plugin::path::Hop::new().flow("wbs-rack-m466-7")));
        let fields = serde_json::json!({"id": "M466.7", "source": "test-router-after-module"});
        let refusal = post(fields.as_object().unwrap()).unwrap_err();
        assert_eq!(refusal, "M466.7 cannot take test-router-after-module, because test-router-after-module is already fed by M466.7 (a loop: feedback)");
        assert!(lock(&module("M466.7").unwrap()).source.is_empty());
    }

    #[test]
    fn ids_and_words() {
        assert!(valid_id("M466") && valid_id("M466.2") && valid_id("M462B.5"));
        assert!(!valid_id("M466.1") && !valid_id("M999") && !valid_id("M466.2.3"));
        assert!(valid_id("M466.228") && valid_id("M462B.149") && !valid_id("M466.1000"), "the console's CH 49-128 inserts");
        assert_eq!(out_flow_id("M462A.3"), "wbs-rack-m462a-3");
        assert_eq!(word("M464"), "Filtered");
        assert_eq!(word("M462B"), "Equalized");
        // the McCurdy compressor (the CP159 homage) is a compressor, in any copy
        assert_eq!(word("M406K"), "Compressed");
        assert!(valid_id("M406K") && valid_id("M406K.8"));
        // Only an equalizer says Equalized: a new module gets its own word.
        let eq: Vec<&str> = MODULES.iter().map(|module| module.id).filter(|id| word(id) == "Equalized").collect();
        assert_eq!(eq, ["M402B", "M462", "M462A", "M462B", "M462P", "M462N", "M462D", "M462S", "M462T", "M402G", "M418"]);
    }
}
