// Copyright (c) 2026 Ward-Beck Systems (Ward-Beck.com - Ward-Beck.ca). All rights reserved.
//! The FILTERS and DYNAMICS racks (the XTM's FILTERS and COMPRESSOR tabs): every module in them is an MXL
//! receiver, the module's DSP, and an MXL transmitter.
//!
//! A module reads the flow it is given (any domain, 1 … 64 channels, any rate) and writes its own flow with as
//! many channels at the same rate, labelled after its source: `<source>.Filtered` (M404, M464),
//! `<source>.Equalized` (M462, M462A, M462B), `<source>.Compressed` (M466), `<source>.Gated` (M467). A module can
//! take another module's flow, so modules chain. Dynamics are linked: one detector over every channel.
//!
//! GET  /api/racks                        every rack module: source, channels, settings, meters, in / out peaks
//! GET  /api/racks/flows                  the flows a module can take (every MXL domain)
//! POST /api/racks {id, source: "<flow id>"|""}    receive a flow (empty: stop, the output flow goes)
//! POST /api/racks {id, on: true|false}             switch the module in / out (out = the flow passes as it came)
//! POST /api/racks {id, settings: {...}}            change its controls
//! POST /api/racks {id, key: "<flow id>"|""}       a keyed module's (the M467's) KEY input; empty: the module keys
//!                                                  itself (the default; user, 2026-12-04: "default is itself")
//! Rack ids are the XTM's: the model, then .2, .3 … for more of one model (M466, M466.2 …).
//! Kept in racks.json beside the log.

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use wbs_insert_dsp::{modules_json, Insert, MODULES};
use wbs_mxl::{engine, MxlFlow};

/// Most channels a module carries.
pub const MAX_CHANNELS: usize = 64;
/// Ring of a module's output flow, seconds (like the engine's).
pub(crate) const RING_S: usize = 10;
/// Most frames one pass processes; a reader further behind skips to the live edge.
pub(crate) const MAX_BLOCK: usize = 4800;

/// What a module's output is called after: `<source>.<word>`.
fn word(model: &str) -> &'static str {
    match model {
        "M404" | "M464" => "Filtered",
        "M466" => "Compressed",
        "M467" => "Gated",
        _ => "Equalized",
    }
}

/// The model of a rack id (M466.2 → M466).
fn model_of(id: &str) -> &str {
    id.split('.').next().unwrap_or(id)
}

/// The output flow of rack module `id`.
pub fn out_flow_id(id: &str) -> String {
    format!("wbs-rack-{}", id.to_ascii_lowercase().replace('.', "-"))
}

struct Module {
    insert: Insert,
    source: String,
    source_label: String,
    /// the KEY flow ("" = itself)
    key: String,
    key_label: String,
    key_peak: Vec<f32>,
    /// KEY level, dB: the key (its own program, or the KEY flow) turned up or down before the gate hears it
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

type Shared = Arc<Mutex<Module>>;

fn state() -> &'static Mutex<BTreeMap<String, Shared>> {
    static S: OnceLock<Mutex<BTreeMap<String, Shared>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(BTreeMap::new()))
}

pub(crate) fn lock<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Rack ids are a model and an optional copy number (M466, M466.2 … M466.99).
fn valid_id(id: &str) -> bool {
    let mut p = id.split('.');
    let model = p.next().unwrap_or_default();
    let copy_ok = p.next().is_none_or(|n| n.parse::<u32>().is_ok_and(|n| (2..100).contains(&n)));
    MODULES.iter().any(|m| m.id == model) && copy_ok && p.next().is_none()
}

fn module(id: &str) -> Result<Shared, String> {
    if !valid_id(id) {
        return Err(format!("no rack module '{id}' (a model of {} with an optional .2 … .99)", MODULES.iter().map(|m| m.id).collect::<Vec<_>>().join(", ")));
    }
    let mut s = lock(state());
    if let Some(m) = s.get(id) {
        return Ok(m.clone());
    }
    let m = Arc::new(Mutex::new(Module::new(id).ok_or("no such model")?));
    s.insert(id.to_string(), m.clone());
    Ok(m)
}

pub fn status() -> Value {
    let s = lock(state());
    let racks: Map<String, Value> = s.iter().map(|(id, m)| (id.clone(), lock(m).json(id))).collect();
    json!({"modules": modules_json(), "racks": racks, "max_channels": MAX_CHANNELS})
}

/// Every flow a module can take, from every MXL domain (the racks' own outputs included, so modules chain).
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
    json!({"flows": out})
}

/// Apply one POST; the reply is that module.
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
        // the KEY level (user, 2026-12-04: "a KEY level above the ATTEN"): -20 … +20 dB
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
            // the worker opens the key when it starts: start it again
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

/// Point module `id` at `src` (empty: none): its worker stops and, with a source, starts again.
fn set_source(id: &str, m: &Shared, src: String) {
    let old = {
        let mut g = lock(m);
        if g.source == src && (src.is_empty() || g.stop.is_some()) {
            return;
        }
        g.source = src.clone();
        g.error.clear();
        g.stop.take()
    };
    if let Some(stop) = old {
        stop.store(true, Ordering::Release);
    }
    if src.is_empty() {
        close_out(m);
        wbs_log::info("racks", &format!("{id}: no source; its flow is gone"));
        return;
    }
    let stop = Arc::new(AtomicBool::new(false));
    lock(m).stop = Some(stop.clone());
    let (id, m) = (id.to_string(), m.clone());
    wbs_log::info("racks", &format!("{id}: receiving {src}"));
    std::thread::Builder::new().name(format!("rack-{id}")).spawn(move || worker(&id, &m, &stop)).ok();
}

fn close_out(m: &Shared) {
    let out = {
        let mut g = lock(m);
        g.channels = 0;
        g.in_peak.clear();
        g.out_peak.clear();
        g.out.take()
    };
    if let Some(f) = out {
        wbs_mxl::unregister_flow(&f.flow_id);
        f.close();
    }
}

/// Where a module reads: one of the engine's own flows, or a flow another writer owns.
pub(crate) enum Reader {
    Own(Arc<MxlFlow>),
    Ext(wbs_mxl::ExtFlow),
}

impl Reader {
    pub(crate) fn open(id: &str) -> Option<Reader> {
        let e = engine();
        e.flow(id).map(Reader::Own).or_else(|| e.external_flow(id).map(Reader::Ext))
    }
    pub(crate) fn label(&self) -> String {
        match self { Reader::Own(f) => f.label.clone(), Reader::Ext(f) => f.label.clone() }
    }
    pub(crate) fn channels(&self) -> usize {
        match self { Reader::Own(f) => f.channel_count, Reader::Ext(f) => f.channel_count }
    }
    pub(crate) fn rate(&self) -> u32 {
        match self { Reader::Own(f) => f.sample_rate, Reader::Ext(f) => f.sample_rate }
    }
    pub(crate) fn len(&self) -> usize {
        match self { Reader::Own(f) => f.buffer_length, Reader::Ext(f) => f.buffer_length }
    }
    pub(crate) fn head(&self) -> Option<usize> {
        match self { Reader::Own(f) => Some(f.write_head()), Reader::Ext(f) => f.write_head() }
    }
    pub(crate) fn read(&self, start: usize, count: usize) -> Vec<Vec<f32>> {
        match self { Reader::Own(f) => f.read_planar(start, count), Reader::Ext(f) => f.read_planar(start, count) }
    }
}

/// One module's life: read what its source wrote since last time, run the DSP over it, write it out.
fn worker(id: &str, m: &Shared, stop: &AtomicBool) {
    let (src, key_src) = { let g = lock(m); (g.source.clone(), g.key.clone()) };
    let mut reader: Option<Reader> = None;
    // the KEY input: read beside the source, as far as it has got (it keys from itself where it has nothing)
    let mut key: Option<Reader> = None;
    let mut key_cursor = 0usize;
    let mut key_tried = std::time::Instant::now() - Duration::from_secs(10);
    let mut cursor = 0usize;
    let mut idle = 0u32;
    while !stop.load(Ordering::Acquire) {
        if reader.is_none() {
            reader = Reader::open(&src);
            match &reader {
                Some(r) if (1..=MAX_CHANNELS).contains(&r.channels()) => {
                    cursor = r.head().unwrap_or(0);
                    open_out(id, m, r);
                }
                Some(r) => {
                    lock(m).error = format!("{} has {} channels (1 … {MAX_CHANNELS})", src, r.channels());
                    reader = None;
                    std::thread::sleep(Duration::from_secs(2));
                    continue;
                }
                None => {
                    lock(m).error = format!("{src}: not found");
                    std::thread::sleep(Duration::from_secs(1));
                    continue;
                }
            }
        }
        let r = reader.as_ref().unwrap();
        let Some(head) = r.head() else {
            // the writer went away: look for it again
            reader = None;
            continue;
        };
        let len = r.len().max(1);
        let mut avail = (head + len - cursor) % len;
        if avail > MAX_BLOCK {
            cursor = (head + len - MAX_BLOCK) % len;
            avail = MAX_BLOCK;
        }
        if avail == 0 {
            idle += 1;
            if idle > 400 {
                // two seconds without a frame: the flow may have been made again elsewhere
                reader = None;
                idle = 0;
            }
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        idle = 0;
        let mut chans = r.read(cursor, avail);
        cursor = (cursor + avail) % len;
        let rate = r.rate();
        if !key_src.is_empty() && key.is_none() && key_tried.elapsed() >= Duration::from_secs(1) {
            key_tried = std::time::Instant::now();
            key = Reader::open(&key_src).filter(|k| (1..=MAX_CHANNELS).contains(&k.channels()));
            match &key {
                Some(k) => { key_cursor = k.head().unwrap_or(0); lock(m).key_label = k.label(); }
                None => lock(m).error = format!("KEY {key_src}: not found (keying from itself)"),
            }
        }
        let keyed: Vec<Vec<f32>> = match &key {
            Some(k) => match k.head() {
                Some(h) => {
                    let kl = k.len().max(1);
                    let mut ka = (h + kl - key_cursor) % kl;
                    if ka > MAX_BLOCK { key_cursor = (h + kl - MAX_BLOCK) % kl; ka = MAX_BLOCK; }
                    let ka = ka.min(avail);
                    let b = k.read(key_cursor, ka);
                    key_cursor = (key_cursor + ka) % kl;
                    b
                }
                None => { key = None; Vec::new() }
            },
            None => Vec::new(),
        };
        let out = {
            let mut g = lock(m);
            // the KEY level: the key heard louder or softer (keying from itself: a copy of the program)
            let mut keyed = keyed;
            if g.key_db != 0.0 && g.insert.dsp.keyed() {
                let k = 10f32.powf(g.key_db / 20.0);
                if keyed.is_empty() { keyed = chans.clone(); }
                keyed.iter_mut().for_each(|c| c.iter_mut().for_each(|v| *v *= k));
            }
            if key.is_some() || key_src.is_empty() { g.error.clear(); }
            peaks(&chans, &mut g.in_peak);
            if !keyed.is_empty() { peaks(&keyed, &mut g.key_peak); }
            if g.insert.on {
                let mut sl: Vec<&mut [f32]> = chans.iter_mut().map(|c| c.as_mut_slice()).collect();
                let ks: Vec<&[f32]> = keyed.iter().map(|c| c.as_slice()).collect();
                g.insert.dsp.process_keyed(rate, &mut sl, &ks);
            }
            peaks(&chans, &mut g.out_peak);
            g.out.clone()
        };
        if let Some(f) = out {
            let planar: Vec<Vec<f64>> = chans.iter().map(|c| c.iter().map(|v| *v as f64).collect()).collect();
            wbs_mxl::write_planar(&f, &planar);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// Per-channel peak, held and falling (about 20 dB a second at the pass rate).
pub(crate) fn peaks(chans: &[Vec<f32>], held: &mut Vec<f32>) {
    held.resize(chans.len(), 0.0);
    for (h, c) in held.iter_mut().zip(chans) {
        let p = c.iter().fold(0.0f32, |a, v| a.max(v.abs()));
        *h = p.max(*h * 0.97);
    }
}

/// The module's output flow, as many channels as its source at its rate, named after it.
fn open_out(id: &str, m: &Shared, r: &Reader) {
    let (ch, rate) = (r.channels(), r.rate());
    let label = format!("{}.{}", r.label(), word(model_of(id)));
    {
        let mut g = lock(m);
        g.source_label = r.label();
        if g.out.as_ref().is_some_and(|f| f.channel_count == ch && f.sample_rate == rate && f.label == label) {
            return;
        }
    }
    close_out(m);
    let e = engine();
    let f = Arc::new(MxlFlow::new(&e.shm_base_dir(), &e.domain_id(), &out_flow_id(id), &label, rate, ch, rate as usize * RING_S, 256, "rack"));
    wbs_mxl::register_flow(f.clone());
    wbs_log::info("racks", &format!("{id}: writing {} ({ch} ch, {rate} Hz) as '{label}'", f.flow_id));
    let mut g = lock(m);
    g.channels = ch;
    g.rate = rate;
    g.out = Some(f);
}

fn file() -> PathBuf {
    wbs_log::log_path().with_file_name("racks.json")
}

fn save() {
    let s = lock(state());
    let m: Map<String, Value> = s
        .iter()
        .map(|(id, m)| {
            let g = lock(m);
            (id.clone(), json!({"source": g.source, "key": g.key, "key_db": g.key_db, "on": g.insert.on, "settings": g.insert.dsp.settings()}))
        })
        .collect();
    let f = file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Err(e) = std::fs::write(&f, serde_json::to_string_pretty(&Value::Object(m)).unwrap_or_default()) {
        wbs_log::warn("racks", &format!("could not save {}: {e}", f.display()));
    }
}

/// The racks as they were saved: each module set up again, receiving its source.
pub fn start() {
    let Ok(text) = std::fs::read_to_string(file()) else { return };
    let Ok(Value::Object(saved)) = serde_json::from_str::<Value>(&text) else {
        wbs_log::warn("racks", "racks.json is not readable; the racks start empty");
        return;
    };
    for (id, v) in saved {
        let Ok(m) = module(&id) else { continue };
        {
            let mut g = lock(&m);
            g.insert.on = v.get("on").and_then(Value::as_bool).unwrap_or(true);
            g.key = v.get("key").and_then(Value::as_str).unwrap_or_default().to_string();
            g.key_db = v.get("key_db").and_then(Value::as_f64).unwrap_or(0.0).clamp(-20.0, 20.0) as f32;
            if let Some(Value::Object(s)) = v.get("settings") {
                let _ = g.insert.dsp.set(s);
            }
        }
        if let Some(src) = v.get("source").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            set_source(&id, &m, src.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_and_words() {
        assert!(valid_id("M466") && valid_id("M466.2") && valid_id("M462B.5"));
        assert!(!valid_id("M466.1") && !valid_id("M999") && !valid_id("M466.2.3"));
        assert_eq!(out_flow_id("M462A.3"), "wbs-rack-m462a-3");
        assert_eq!(word("M464"), "Filtered");
        assert_eq!(word("M462B"), "Equalized");
    }

    #[test]
    fn peaks_hold_and_fall() {
        let mut h = Vec::new();
        peaks(&[vec![0.5, -0.8], vec![0.1]], &mut h);
        assert_eq!(h, vec![0.8, 0.1]);
        peaks(&[vec![0.0], vec![0.0]], &mut h);
        assert!(h[0] < 0.8 && h[0] > 0.7);
    }
}
