// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! Headphones on Cue/HP (HW 2), with the listener's ears protected.
//!
//! The TAP itself feeds every connected pair of headphones from the Cue/HP bus (`wbs_hw2.monitor`):
//! Bluetooth headphones (`bluez_output.*`) and the wired jack (an ALSA card whose active port is its
//! headphones port — counted only while the jack is plugged). Each feed:
//!   - follows the headphones: starts when they connect, stops the moment they go;
//!   - starts safe: from SAFE_DB, faded up to the HP knob over RAMP_S seconds, every time (the soft start: the
//!     Settings check box MONITOR OVERLOAD PROTECTION, `soft_start`, on unless it is cleared; it is every M475A's);
//!   - is pinned to its headphones (`node.dont-reconnect`): when they go it is cut, never moved to the
//!     speakers; with no headphones Cue/HP is silent;
//!   - is limited: the HP knob's gain, then a peak limiter at the ceiling (user selectable, -12 dBFS
//!     to start), then a hard clamp at the ceiling, so nothing louder ever reaches the ears.
//!
//! The panel is the M475A stereo monitor module: an input selector (five interlocked keys), the level
//! knob, MUTE and MONO.
//!
//! Every other hardware output the host has (each sound card sink, hot-plugged ones too) gets an
//! M475A of its own (`outputs`): the same input selector, knob, MUTE, MONO and CEILING, feeding that
//! output through the same fade-in and limiter. Its input starts off (it plays nothing until a key is
//! pressed); selecting a bus that already reaches the output through a plain HW OUT link takes that
//! link over (no doubled feed) and gives it back when the M475A lets go. Settings are kept per sink,
//! so an output that comes back finds its M475A as it was left.
//!
//!   GET  /api/headphones -> {"level", "ceiling_db", "follow", "source", "mute", "mono", "sources", "headphones", "peak_db",
//!                            "outputs": [{"sink", "label", "card", "card_name", "level", "ceiling_db", "source", "mute",
//!                                         "mono", "hears", "feeding", "ramping", "peak_db"}]}
//!   POST /api/headphones {"level": 0-1, "ceiling_db": -24…0, "follow", "source": bus, "mute", "mono", "soft_start"}  (Cue/HP)
//!   POST /api/headphones {"sink": "<output>", "level", "ceiling_db", "source": bus | "" (off), "mute", "mono"}
//!
//! The crosspoints it takes over and gives back are apps/hardware's, through `services::hardware()`.

mod plugin;
pub use plugin::plug;

use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use wbs_common::pactl::run_cmd;
use wbs_plugin::services;

/// Where a feed starts (dB) before it fades up to the knob, and how long the fade takes.
pub const SAFE_DB: f64 = -40.0;
pub const RAMP_S: f64 = 3.0;
pub const CEILING_MIN: f64 = -24.0;
pub const CEILING_MAX: f64 = 0.0;
const RATE: u32 = 48000;
/// The M475A input selector: what the headphones hear (a TAP bus, through its monitor).
pub const SOURCES: [(&str, &str); 5] = [
    ("wbs_hw2", "Cue/HP"),
    ("wbs_hw1", "Speakers"),
    ("wbs_input_bus", "To Tap"),
    ("wbs_meter_tap", "Meter"),
    ("wbs_test_point", "Test point"),
];

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// The HP knob, 0..1 (taper: 0 = off, 1 = 0 dB)
    pub level: f64,
    pub ceiling_db: f64,
    pub follow: bool,
    /// the selected bus (one of SOURCES)
    pub source: String,
    pub mute: bool,
    pub mono: bool,
    /// every feed fades up from SAFE_DB (kept on the Cue/HP settings, it is every M475A's)
    pub soft_start: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { level: 0.5, ceiling_db: -12.0, follow: true, source: SOURCES[0].0.into(), mute: false, mono: false, soft_start: true }
    }
}

/// The knob's gain in dB: 60 dB of travel, 0 at full; the bottom is off.
pub fn knob_db(level: f64) -> Option<f64> {
    let l = level.clamp(0.0, 1.0);
    (l > 0.001).then_some((l - 1.0) * 60.0)
}

/// A connected pair of headphones.
#[derive(Clone, Debug, PartialEq)]
pub struct Phones {
    pub sink: String,
    pub label: String,
    /// "bluetooth" | "wired"
    pub kind: &'static str,
}

/// The headphones among `pactl -f json list sinks`.
pub fn find(sinks: &[Value]) -> Vec<Phones> {
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    sinks
        .iter()
        .filter_map(|v| {
            let name = s(v, "name");
            if name.starts_with("bluez_output.") {
                return Some(Phones { sink: name, label: s(v, "description"), kind: "bluetooth" });
            }
            // Wired: only while the card plays through its headphones port (the jack is in)
            let port = s(v, "active_port").to_lowercase();
            (name.starts_with("alsa_output.") && port.contains("headphone"))
                .then(|| Phones { sink: name, label: s(v, "description"), kind: "wired" })
        })
        .collect()
}

/// The gain envelope of a feed `t` seconds after it started: SAFE_DB fading up to the knob.
pub fn ramp_db(t: f64, knob: f64) -> f64 {
    if knob <= SAFE_DB || t >= RAMP_S {
        return knob;
    }
    SAFE_DB + (knob - SAFE_DB) * (t / RAMP_S).clamp(0.0, 1.0)
}

/// Peak limiter: instant attack, ~150 ms release, then a hard clamp at the ceiling.
pub struct Limiter {
    env: f32,
    release: f32,
}

impl Limiter {
    pub fn new() -> Self {
        Limiter { env: 1.0, release: (1.0 - (-1.0 / (0.15 * RATE as f32)).exp()) }
    }
    /// Limit an interleaved stereo frame in place to `ceil` (linear).
    pub fn frame(&mut self, l: &mut f32, r: &mut f32, ceil: f32) {
        let peak = l.abs().max(r.abs());
        let want = if peak > ceil { ceil / peak } else { 1.0 };
        self.env = if want < self.env { want } else { self.env + (want - self.env) * self.release };
        *l = (*l * self.env).clamp(-ceil, ceil);
        *r = (*r * self.env).clamp(-ceil, ceil);
    }
}

impl Default for Limiter {
    fn default() -> Self {
        Self::new()
    }
}

// ---------------------------------------------------------------------------
// Every other hardware output: an M475A of its own
// ---------------------------------------------------------------------------

/// A hardware output on the host (a sound card sink that is not headphones and not a TAP bus).
#[derive(Clone, Debug, PartialEq)]
pub struct HwOut {
    pub sink: String,
    pub label: String,
    pub card: String,
    pub card_name: String,
}

/// The hardware outputs among `pactl -f json list sinks` that get an M475A of their own: every
/// sink but the TAP's buses (`wbs_*`), XTM's own (`XTM_*`) and the headphones (the Cue/HP M475A
/// feeds those).
pub fn outputs_of(sinks: &[Value], phones: &[Phones]) -> Vec<HwOut> {
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let prop = |v: &Value, k: &str| v.get("properties").and_then(|p| p.get(k)).and_then(Value::as_str).unwrap_or("").to_string();
    sinks
        .iter()
        .filter_map(|v| {
            let sink = s(v, "name");
            let skip = sink.is_empty() || sink.starts_with("wbs_") || sink.starts_with("XTM_") || phones.iter().any(|p| p.sink == sink);
            (!skip).then(|| HwOut { label: s(v, "description"), card: prop(v, "alsa.card"), card_name: prop(v, "alsa.card_name"), sink })
        })
        .collect()
}

/// One hardware output's M475A: the same controls as Cue/HP; `source` "" = off (it feeds nothing).
#[derive(Clone, Debug, PartialEq)]
pub struct OutSettings {
    pub settings: Settings,
    /// The bus whose plain HW OUT link to this output the M475A took over ("" = none): it carries
    /// that bus now (with its knob and limiter), and gives the link back when it lets go.
    pub replaced: String,
}

impl Default for OutSettings {
    fn default() -> Self {
        OutSettings { settings: Settings { source: String::new(), ..Settings::default() }, replaced: String::new() }
    }
}

/// Apply a POST body to one M475A's settings. `may_be_off`: a hardware output's M475A may select
/// no input ("" or null); the Cue/HP one always listens to a bus.
pub fn apply(s: &mut Settings, data: &serde_json::Map<String, Value>, may_be_off: bool) -> Result<(), String> {
    let mut n = s.clone();
    if let Some(v) = data.get("level") {
        n.level = v.as_f64().filter(|x| x.is_finite()).ok_or("level must be 0 to 1")?.clamp(0.0, 1.0);
    }
    if let Some(v) = data.get("ceiling_db") {
        n.ceiling_db = v.as_f64().filter(|x| x.is_finite()).ok_or("ceiling_db must be a number")?.clamp(CEILING_MIN, CEILING_MAX);
    }
    if let Some(v) = data.get("follow") {
        n.follow = v.as_bool().ok_or("follow must be true or false")?;
    }
    if let Some(v) = data.get("source") {
        let off = v.is_null() || v.as_str() == Some("");
        n.source = if off && may_be_off {
            String::new()
        } else {
            v.as_str().filter(|s| SOURCES.iter().any(|(b, _)| b == s)).ok_or("source must be one of the TAP buses in sources")?.to_string()
        };
    }
    if let Some(v) = data.get("mute") {
        n.mute = v.as_bool().ok_or("mute must be true or false")?;
    }
    if let Some(v) = data.get("mono") {
        n.mono = v.as_bool().ok_or("mono must be true or false")?;
    }
    if let Some(v) = data.get("soft_start") {
        n.soft_start = v.as_bool().ok_or("soft_start must be true or false")?;
    }
    *s = n;
    Ok(())
}

/// Which feeds to cut and which to start: `running` and `wanted` are (feed key, bus). A feed
/// whose bus changed is cut and started again (safe again, from SAFE_DB).
pub fn plan(running: &[(String, String)], wanted: &[(String, String)]) -> (Vec<String>, Vec<String>) {
    let stop: Vec<String> = running.iter().filter(|r| !wanted.contains(r)).map(|(k, _)| k.clone()).collect();
    let start: Vec<String> = wanted
        .iter()
        .filter(|w| !running.iter().any(|r| r.0 == w.0 && !stop.contains(&r.0)))
        .map(|(k, _)| k.clone())
        .collect();
    (stop, start)
}

// ---------------------------------------------------------------------------
// State
// ---------------------------------------------------------------------------

/// What a feed belongs to: the Cue/HP M475A (one feed per pair of headphones) or a hardware
/// output's own M475A.
#[derive(Clone, Debug, PartialEq)]
enum Unit {
    Hp,
    Out(String),
}

struct Feed {
    label: String,
    stop: Arc<AtomicBool>,
    since: Instant,
    /// the bus it listens to (a new selection restarts the feed, safe again)
    source: String,
}

struct State {
    settings: Settings,
    /// every hardware output's M475A, by sink name (kept while the output is away)
    outputs: BTreeMap<String, OutSettings>,
    /// the hardware outputs on the host now
    present: Vec<HwOut>,
    connected: Vec<Phones>,
    /// "hp:<sink>" (Cue/HP to a pair of headphones) or "out:<sink>" (an output's M475A)
    feeds: HashMap<String, Feed>,
    /// the loudest sample sent in the last second (dBFS): Cue/HP, and each output
    peak_db: f64,
    out_peak: HashMap<String, f64>,
    /// What each feed's source carries, every channel (dBFS peak a second): 5.1 for the TAP's 5.1 points
    src_db: Vec<f64>,
    out_src: HashMap<String, Vec<f64>>,
}

fn state() -> MutexGuard<'static, State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| {
        let (settings, outputs) = load();
        Mutex::new(State { settings, outputs, present: Vec::new(), connected: Vec::new(), feeds: HashMap::new(), peak_db: -120.0, out_peak: HashMap::new(), src_db: Vec::new(), out_src: HashMap::new() })
    })
    .lock()
    .unwrap_or_else(|e| e.into_inner())
}

fn file() -> PathBuf {
    wbs_log::log_path().with_file_name("headphones.json")
}

/// One M475A's settings from its saved JSON (anything missing or wrong: the default).
fn settings_from(v: Option<&Value>, d: Settings, may_be_off: bool) -> Settings {
    let f = |k: &str, dflt: f64| v.and_then(|v| v.get(k)).and_then(Value::as_f64).unwrap_or(dflt);
    let b = |k: &str, dflt: bool| v.and_then(|v| v.get(k)).and_then(Value::as_bool).unwrap_or(dflt);
    let source = v
        .and_then(|v| v.get("source"))
        .and_then(Value::as_str)
        .filter(|s| (may_be_off && s.is_empty()) || SOURCES.iter().any(|(b, _)| b == s))
        .map(String::from);
    Settings {
        level: f("level", d.level).clamp(0.0, 1.0),
        ceiling_db: f("ceiling_db", d.ceiling_db).clamp(CEILING_MIN, CEILING_MAX),
        follow: b("follow", d.follow),
        source: source.unwrap_or(d.source),
        mute: b("mute", d.mute),
        mono: b("mono", d.mono),
        soft_start: b("soft_start", d.soft_start),
    }
}

/// The Cue/HP settings (top-level keys, as before) and every output's (under "outputs").
pub fn parse_saved(v: Option<&Value>) -> (Settings, BTreeMap<String, OutSettings>) {
    let hp = settings_from(v, Settings::default(), false);
    let outs = v
        .and_then(|v| v.get("outputs"))
        .and_then(Value::as_object)
        .map(|m| {
            m.iter()
                .map(|(sink, o)| {
                    let replaced = o.get("replaced").and_then(Value::as_str).filter(|s| SOURCES.iter().any(|(b, _)| b == s)).unwrap_or("").to_string();
                    (sink.clone(), OutSettings { settings: settings_from(Some(o), OutSettings::default().settings, true), replaced })
                })
                .collect()
        })
        .unwrap_or_default();
    (hp, outs)
}

fn load() -> (Settings, BTreeMap<String, OutSettings>) {
    let v: Option<Value> = std::fs::read_to_string(file()).ok().and_then(|t| serde_json::from_str(&t).ok());
    parse_saved(v.as_ref())
}

fn settings_json(s: &Settings) -> Value {
    json!({"level": s.level, "ceiling_db": s.ceiling_db, "follow": s.follow, "source": s.source, "mute": s.mute, "mono": s.mono, "soft_start": s.soft_start})
}

fn save(g: &State) {
    let f = file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let mut v = settings_json(&g.settings);
    let outs: serde_json::Map<String, Value> = g
        .outputs
        .iter()
        .map(|(k, o)| {
            let mut j = settings_json(&o.settings);
            j["replaced"] = json!(o.replaced);
            (k.clone(), j)
        })
        .collect();
    v["outputs"] = Value::Object(outs);
    let _ = std::fs::write(f, serde_json::to_string_pretty(&v).unwrap_or_default());
}

/// The TAP bus heard by each hardware output through a plain HW OUT link ("wbs_hw1" …), by sink.
fn raw_links() -> Vec<(String, String)> {
    let mods = run_cmd(&["pactl", "list", "short", "modules"]).1;
    services::hardware().loopbacks(&mods)
        .into_iter()
        .filter_map(|(_, src, sink, _)| src.strip_suffix(".monitor").map(|b| (b.to_string(), sink)))
        .collect()
}

pub fn status() -> Value {
    let links = raw_links();
    let g = state();
    let soft = g.settings.soft_start;
    let ramping = |f: Option<&Feed>| soft && f.map(|f| f.since.elapsed().as_secs_f64() < RAMP_S).unwrap_or(false);
    let phones: Vec<Value> = g
        .connected
        .iter()
        .map(|p| {
            let feed = g.feeds.get(&format!("hp:{}", p.sink));
            json!({"sink": p.sink, "label": p.label, "kind": p.kind, "feeding": feed.is_some(), "ramping": ramping(feed)})
        })
        .collect();
    let outputs: Vec<Value> = g
        .present
        .iter()
        .map(|o| {
            let d = OutSettings::default();
            let s = g.outputs.get(&o.sink).unwrap_or(&d);
            let feed = g.feeds.get(&format!("out:{}", o.sink));
            // what reaches it: its M475A's input and any plain HW OUT link from a TAP bus
            let mut hears: Vec<&str> = links.iter().filter(|(_, k)| k == &o.sink).map(|(b, _)| b.as_str()).collect();
            if !s.settings.source.is_empty() && !hears.contains(&s.settings.source.as_str()) {
                hears.push(&s.settings.source);
            }
            json!({
                "sink": o.sink, "label": o.label, "card": o.card, "card_name": o.card_name,
                "level": s.settings.level, "ceiling_db": s.settings.ceiling_db, "source": s.settings.source,
                "mute": s.settings.mute, "mono": s.settings.mono, "hears": hears,
                "feeding": feed.is_some(), "ramping": ramping(feed),
                "peak_db": (g.out_peak.get(&o.sink).copied().unwrap_or(-120.0) * 10.0).round() / 10.0,
                "source_db": g.out_src.get(&o.sink).cloned().unwrap_or_default(),
            })
        })
        .collect();
    json!({
        "level": g.settings.level, "ceiling_db": g.settings.ceiling_db, "follow": g.settings.follow,
        "source": g.settings.source, "mute": g.settings.mute, "mono": g.settings.mono, "soft_start": g.settings.soft_start,
        "sources": SOURCES.iter().map(|(b, l)| json!({"bus": b, "label": l})).collect::<Vec<_>>(),
        "safe_db": SAFE_DB, "ramp_s": RAMP_S, "ceiling_range": [CEILING_MIN, CEILING_MAX],
        "headphones": phones, "peak_db": (g.peak_db * 10.0).round() / 10.0, "source_db": g.src_db,
        "outputs": outputs,
    })
}

/// POST /api/headphones: without "sink" the Cue/HP M475A (as before); with "sink" that hardware
/// output's own M475A.
pub fn set(data: &serde_json::Map<String, Value>) -> Result<Value, String> {
    match data.get("sink") {
        None | Some(Value::Null) => {
            let mut g = state();
            let mut s = g.settings.clone();
            apply(&mut s, data, false)?;
            g.settings = s;
            save(&g);
        }
        Some(v) => {
            let sink = v.as_str().filter(|s| !s.is_empty()).ok_or("sink must be a hardware output name")?;
            set_output(sink, data)?;
        }
    }
    reconcile();
    Ok(status())
}

fn set_output(sink: &str, data: &serde_json::Map<String, Value>) -> Result<(), String> {
    let (before, mut after) = {
        let g = state();
        if !g.present.iter().any(|o| o.sink == sink) && !g.outputs.contains_key(sink) {
            return Err(format!("no hardware output {sink}"));
        }
        let o = g.outputs.get(sink).cloned().unwrap_or_default();
        (o.clone(), o)
    };
    apply(&mut after.settings, data, true)?;
    let (old, new) = (before.settings.source.clone(), after.settings.source.clone());
    if old != new {
        // Give back the plain link it took over, then take over the new bus's (no doubled feed)
        if !after.replaced.is_empty() && after.replaced != new {
            if let Err(e) = services::hardware().set(&format!("{}.monitor", after.replaced), sink, true) {
                wbs_log::warn("headphones", &format!("{sink}: give back {}: {e}", after.replaced));
            }
            after.replaced.clear();
        }
        if !new.is_empty() && raw_links().iter().any(|(b, k)| b == &new && k == sink) {
            match services::hardware().set(&format!("{new}.monitor"), sink, false) {
                Ok(_) => after.replaced = new.clone(),
                Err(e) => wbs_log::warn("headphones", &format!("{sink}: take over {new}: {e}")),
            }
        }
        wbs_log::info("headphones", &format!("{sink}: M475A input {} -> {}", if old.is_empty() { "off" } else { &old }, if new.is_empty() { "off" } else { &new }));
    }
    let mut g = state();
    g.outputs.insert(sink.to_string(), after);
    save(&g);
    Ok(())
}

/// True when an output's M475A listens to `bus` (for the patchbay: HW 1 is already on the speakers).
pub fn feeds_from(bus: &str) -> bool {
    state().outputs.values().any(|o| o.settings.source == bus)
}

// ---------------------------------------------------------------------------
// The watcher and the feeds
// ---------------------------------------------------------------------------

/// Look for headphones and hardware outputs every half second; start and stop the feeds to match.
pub fn start() {
    thread::Builder::new()
        .name("headphones".into())
        .spawn(|| loop {
            reconcile();
            thread::sleep(Duration::from_millis(500));
        })
        .ok();
}

/// Every output is protected by its M475A (user, 2026-12-01): a plain HW OUT link from a TAP bus
/// (wbs_*) to an output whose M475A has no input is adopted. The M475A takes that bus at unity
/// (the level the plain link had, its ceiling now limiting it) and the plain link goes.
fn adopt() {
    if wbs_common::dry_run() {
        return;
    }
    let links = raw_links();
    let present: Vec<String> = state().present.iter().map(|o| o.sink.clone()).collect();
    for sink in present {
        if state().outputs.get(&sink).is_some_and(|o| !o.settings.source.is_empty()) {
            continue;
        }
        let Some(bus) = links.iter().find(|(b, k)| k == &sink && b.starts_with("wbs_")).map(|(b, _)| b.clone()) else { continue };
        match services::hardware().set(&format!("{bus}.monitor"), &sink, false) {
            Ok(_) => {
                let mut g = state();
                let o = g.outputs.entry(sink.clone()).or_default();
                o.settings.source = bus.clone();
                o.settings.level = 1.0;
                o.replaced = bus.clone();
                let ceiling = o.settings.ceiling_db;
                save(&g);
                wbs_log::info("headphones", &format!("{sink}: M475A adopts the plain link from {bus} (unity, ceiling {ceiling} dBFS)"));
            }
            Err(e) => wbs_log::warn("headphones", &format!("{sink}: adopt {bus}: {e}")),
        }
    }
}

fn reconcile() {
    static TICK: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    // every 5 s (the module list is a pactl call): no output left on a plain link
    if TICK.fetch_add(1, Ordering::Relaxed) % 10 == 5 {
        adopt();
    }
    let (code, out, _) = run_cmd(&["pactl", "-f", "json", "list", "sinks"]);
    let sinks: Vec<Value> = if code == 0 { serde_json::from_str::<Value>(&out).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default() } else { Vec::new() };
    let found = find(&sinks);
    let present = outputs_of(&sinks, &found);
    let mut g = state();
    // What should be fed: every pair of headphones from Cue/HP's bus (while followed), and every
    // present output whose M475A has an input selected
    let mut wanted: Vec<(String, String)> = Vec::new();
    let mut labels: HashMap<String, (Unit, String)> = HashMap::new();
    if g.settings.follow {
        for p in &found {
            let k = format!("hp:{}", p.sink);
            wanted.push((k.clone(), g.settings.source.clone()));
            labels.insert(k, (Unit::Hp, format!("{} ({})", p.label, p.kind)));
        }
    }
    for o in &present {
        if let Some(s) = g.outputs.get(&o.sink).filter(|s| !s.settings.source.is_empty()) {
            let k = format!("out:{}", o.sink);
            wanted.push((k.clone(), s.settings.source.clone()));
            labels.insert(k, (Unit::Out(o.sink.clone()), o.label.clone()));
        }
    }
    let running: Vec<(String, String)> = g.feeds.iter().map(|(k, f)| (k.clone(), f.source.clone())).collect();
    let (stop, start) = plan(&running, &wanted);
    // Gone (or not followed, or another input selected): cut at once
    for k in stop {
        if let Some(f) = g.feeds.remove(&k) {
            f.stop.store(true, Ordering::SeqCst);
            wbs_log::info("headphones", &format!("{}: feed cut", f.label));
        }
    }
    // New: a feed of its own, starting safe
    for k in start {
        let Some((unit, label)) = labels.get(&k).cloned() else { continue };
        let Some(source) = wanted.iter().find(|w| w.0 == k).map(|w| w.1.clone()) else { continue };
        let sink = k.split_once(':').map(|x| x.1.to_string()).unwrap_or_default();
        let stop = Arc::new(AtomicBool::new(false));
        wbs_log::info("headphones", &format!("{label} <- {source}: fading up from {SAFE_DB} dB"));
        if wbs_common::dry_run() {
            // A dry run plays nothing (the live TAP may be feeding the same headphones)
            println!("[DRY RUN] feed {source}.monitor -> {sink}");
        } else {
            let (st, src, u) = (stop.clone(), source.clone(), unit.clone());
            thread::Builder::new().name("hp-feed".into()).spawn(move || feed(u, &sink, &src, st)).ok();
        }
        g.feeds.insert(k, Feed { label, stop, since: Instant::now(), source });
    }
    g.connected = found;
    g.present = present;
}

fn spawn(args: &[&str], stdin: bool) -> Option<Child> {
    Command::new(args[0])
        .args(&args[1..])
        .stdin(if stdin { Stdio::piped() } else { Stdio::null() })
        .stdout(if stdin { Stdio::null() } else { Stdio::piped() })
        .stderr(Stdio::null())
        .spawn()
        .ok()
}

/// One feed: the bus → knob → fade-in → limiter → the sink, until `stop`. A 5.1 bus is read whole (every channel
/// metered: `source_db`) and folded to stereo here, at the edge (ITU, wbs_plugin::buses::fold_51). The knob, MUTE, MONO and
/// the ceiling are read from its M475A (`unit`) every block.
fn feed(unit: Unit, sink: &str, source: &str, stop: Arc<AtomicBool>) {
    let rate = RATE.to_string();
    let dev_in = format!("--device={source}.monitor");
    let dev_out = format!("--device={sink}");
    let fmt = ["--format=float32le", "--channels=2"];
    let name = if unit == Unit::Hp { "--property=media.name=wbs_hp_feed" } else { "--property=media.name=wbs_m475a_feed" };
    let nch = wbs_plugin::buses::bus_channels(source);
    let ch_in = format!("--channels={nch}");
    let map_in = format!("--channel-map={}", if nch == 6 { wbs_plugin::buses::MAP_51 } else { "front-left,front-right" });
    let Some(mut rec) = spawn(&["parec", &dev_in, fmt[0], &ch_in, &map_in, &format!("--rate={rate}"), "--latency-msec=20"], false) else { return };
    let Some(mut play) = spawn(&["pacat", "--playback", &dev_out, fmt[0], fmt[1], &format!("--rate={rate}"), "--latency-msec=40",
        "--property=node.dont-reconnect=true", name, "--client-name=Ward-Beck TAP M475A"], true) else {
        wbs_sys::kill(rec.id(), wbs_sys::SIGTERM);
        let _ = rec.wait();
        return;
    };
    let (Some(mut src), Some(mut dst)) = (rec.stdout.take(), play.stdin.take()) else { return };
    let started = Instant::now();
    let mut lim = Limiter::new();
    let mut buf = vec![0u8; 256 * 4 * nch]; // 256 float frames of the source's channels
    let mut out = vec![0u8; 256 * 8]; // 256 stereo float frames
    let (mut peak, mut peak_at) = (0f32, Instant::now());
    let mut src_peak = vec![0f32; nch];
    while !stop.load(Ordering::SeqCst) {
        if src.read_exact(&mut buf).is_err() {
            break;
        }
        let Some((s, soft)) = ({
            let g = state();
            let soft = g.settings.soft_start;
            match &unit {
                Unit::Hp => Some(g.settings.clone()),
                Unit::Out(k) => g.outputs.get(k).map(|o| o.settings.clone()),
            }
            .map(|s| (s, soft))
        }) else { break };
        let (knob, ceil) = (knob_db(s.level), 10f32.powf(s.ceiling_db as f32 / 20.0));
        let gain = if s.mute { 0.0 } else { knob.map(|k| 10f32.powf(if soft { ramp_db(started.elapsed().as_secs_f64(), k) } else { k } as f32 / 20.0)).unwrap_or(0.0) };
        for (i, fr) in buf.chunks_exact(4 * nch).enumerate() {
            let x = |c: usize| {
                let v = f32::from_le_bytes(fr[c * 4..c * 4 + 4].try_into().unwrap());
                if v.is_finite() { v } else { 0.0 }
            };
            for (c, p) in src_peak.iter_mut().enumerate() {
                *p = p.max(x(c).abs());
            }
            let (l0, r0) = if nch == 6 {
                let (l, r) = wbs_plugin::buses::fold_51(x(0) as f64, x(1) as f64, x(2) as f64, x(4) as f64, x(5) as f64);
                (l as f32, r as f32)
            } else {
                (x(0), x(1))
            };
            let mut l = l0 * gain;
            let mut r = r0 * gain;
            if !l.is_finite() || !r.is_finite() {
                (l, r) = (0.0, 0.0);
            }
            if s.mono {
                let m = 0.5 * (l + r);
                (l, r) = (m, m);
            }
            lim.frame(&mut l, &mut r, ceil);
            peak = peak.max(l.abs()).max(r.abs());
            out[i * 8..i * 8 + 4].copy_from_slice(&l.to_le_bytes());
            out[i * 8 + 4..i * 8 + 8].copy_from_slice(&r.to_le_bytes());
        }
        if dst.write_all(&out).is_err() {
            break;
        }
        if peak_at.elapsed() >= Duration::from_secs(1) {
            let db = 20.0 * (peak.max(1e-6) as f64).log10();
            let src: Vec<f64> = src_peak.iter().map(|p| (20.0 * (p.max(1e-6) as f64).log10() * 10.0).round() / 10.0).collect();
            match &unit {
                Unit::Hp => {
                    let mut g = state();
                    g.peak_db = db;
                    g.src_db = src;
                }
                Unit::Out(k) => {
                    let mut g = state();
                    g.out_peak.insert(k.clone(), db);
                    g.out_src.insert(k.clone(), src);
                }
            }
            (peak, peak_at) = (0.0, Instant::now());
            src_peak.iter_mut().for_each(|p| *p = 0.0);
        }
    }
    for c in [&mut rec, &mut play] {
        wbs_sys::kill(c.id(), wbs_sys::SIGTERM);
        let _ = c.wait();
    }
    // nothing monitored any more: no channel bars
    let mut g = state();
    match &unit {
        Unit::Hp => g.src_db.clear(),
        Unit::Out(k) => {
            g.out_src.remove(k);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_bluetooth_and_plugged_jacks_only() {
        let sinks: Vec<Value> = serde_json::from_str(r#"[
            {"name":"bluez_output.AA_BB.1","description":"WH-1000XM4","active_port":""},
            {"name":"alsa_output.pci-0000_00_1f.3.analog-stereo","description":"Built-in","active_port":"analog-output-headphones"},
            {"name":"alsa_output.pci-0000_01_00.1.hdmi","description":"HDMI","active_port":"hdmi-output-0"},
            {"name":"alsa_output.usb.analog-stereo","description":"USB","active_port":"analog-output-speaker"},
            {"name":"wbs_hw2","description":"TAP HW 2","active_port":""}]"#).unwrap();
        let p = find(&sinks);
        assert_eq!(p.iter().map(|p| p.kind).collect::<Vec<_>>(), ["bluetooth", "wired"]);
    }

    #[test]
    fn starts_safe_and_fades_up() {
        assert_eq!(ramp_db(0.0, -6.0), SAFE_DB);
        assert!((ramp_db(RAMP_S / 2.0, -6.0) - (SAFE_DB - 6.0) / 2.0).abs() < 1e-9);
        assert_eq!(ramp_db(RAMP_S, -6.0), -6.0);
        assert_eq!(knob_db(0.0), None, "the bottom of the knob is off");
        assert_eq!(knob_db(1.0), Some(0.0));
    }

    #[test]
    fn never_past_the_ceiling() {
        let ceil = 10f32.powf(-12.0 / 20.0);
        let mut lim = Limiter::new();
        for i in 0..48000 {
            let x = if i % 2 == 0 { 1.0 } else { -1.0 };
            let (mut l, mut r) = (x, x * 0.5);
            lim.frame(&mut l, &mut r, ceil);
            assert!(l.abs() <= ceil + 1e-6 && r.abs() <= ceil + 1e-6);
        }
        let (mut l, mut r) = (0.01f32, 0.01f32);
        let mut quiet = Limiter::new();
        quiet.frame(&mut l, &mut r, ceil);
        assert_eq!(l, 0.01, "quiet audio passes untouched");
    }

    fn obj(s: &str) -> serde_json::Map<String, Value> {
        serde_json::from_str::<Value>(s).unwrap().as_object().unwrap().clone()
    }

    #[test]
    fn every_other_output_gets_its_own_m475a() {
        let sinks: Vec<Value> = serde_json::from_str(r#"[
            {"name":"bluez_output.AA_BB.1","description":"WH-1000XM4","active_port":""},
            {"name":"alsa_output.pci-0000_01_00.1.hdmi","description":"HDMI","active_port":"hdmi-output-0",
             "properties":{"alsa.card":"0","alsa.card_name":"HDA NVidia"}},
            {"name":"alsa_output.platform-snd_aloop.0.analog-stereo","description":"Loopback","active_port":"",
             "properties":{"alsa.card":"4","alsa.card_name":"Loopback"}},
            {"name":"wbs_hw1","description":"TAP HW 1","active_port":""},
            {"name":"XTM_Audio_Sink","description":"XTM","active_port":""}]"#).unwrap();
        let o = outputs_of(&sinks, &find(&sinks));
        assert_eq!(o.iter().map(|o| o.sink.as_str()).collect::<Vec<_>>(),
            ["alsa_output.pci-0000_01_00.1.hdmi", "alsa_output.platform-snd_aloop.0.analog-stereo"]);
        assert_eq!((o[0].card.as_str(), o[0].card_name.as_str()), ("0", "HDA NVidia"));
    }

    #[test]
    fn an_output_m475a_starts_off_and_may_be_switched_off() {
        let mut s = OutSettings::default().settings;
        assert_eq!(s.source, "", "plays nothing until a key is pressed");
        apply(&mut s, &obj(r#"{"source":"wbs_hw1","level":0.8,"mute":true}"#), true).unwrap();
        assert_eq!((s.source.as_str(), s.level, s.mute), ("wbs_hw1", 0.8, true));
        apply(&mut s, &obj(r#"{"source":null}"#), true).unwrap();
        assert_eq!(s.source, "");
        apply(&mut s, &obj(r#"{"source":""}"#), true).unwrap();
        assert_eq!(s.source, "");
    }

    #[test]
    fn cue_hp_always_has_an_input_and_bad_values_change_nothing() {
        let mut s = Settings::default();
        assert!(apply(&mut s, &obj(r#"{"source":""}"#), false).is_err());
        assert!(apply(&mut s, &obj(r#"{"level":0.9,"source":"nowhere"}"#), true).is_err());
        assert_eq!(s, Settings::default(), "a refused body leaves the settings alone");
        apply(&mut s, &obj(r#"{"ceiling_db":-60,"level":3}"#), false).unwrap();
        assert_eq!((s.ceiling_db, s.level), (CEILING_MIN, 1.0));
    }

    #[test]
    fn saved_settings_keep_the_old_keys_and_add_outputs() {
        let v: Value = serde_json::from_str(r#"{"level":0.3,"ceiling_db":-18,"follow":true,"source":"wbs_hw1","mute":false,"mono":true,
            "outputs":{"alsa_output.hdmi":{"level":0.6,"ceiling_db":-6,"source":"wbs_hw1","mute":true,"mono":false,"replaced":"wbs_hw1"},
                       "alsa_output.usb":{"source":"bogus"}}}"#).unwrap();
        let (hp, outs) = parse_saved(Some(&v));
        assert_eq!((hp.level, hp.ceiling_db, hp.source.as_str(), hp.mono), (0.3, -18.0, "wbs_hw1", true));
        let h = &outs["alsa_output.hdmi"];
        assert_eq!((h.settings.level, h.settings.source.as_str(), h.settings.mute, h.replaced.as_str()), (0.6, "wbs_hw1", true, "wbs_hw1"));
        assert_eq!(outs["alsa_output.usb"].settings.source, "", "an unknown bus loads as off");
        let (hp0, outs0) = parse_saved(None);
        assert_eq!(hp0, Settings::default());
        assert!(outs0.is_empty());
    }

    #[test]
    fn plan_cuts_the_gone_and_restarts_a_changed_input() {
        let r = |v: &[(&str, &str)]| v.iter().map(|(a, b)| (a.to_string(), b.to_string())).collect::<Vec<_>>();
        let running = r(&[("hp:bt", "wbs_hw2"), ("out:hdmi", "wbs_hw1"), ("out:usb", "wbs_hw1")]);
        let wanted = r(&[("hp:bt", "wbs_hw2"), ("out:hdmi", "wbs_meter_tap"), ("out:aloop", "wbs_hw1")]);
        let (stop, start) = plan(&running, &wanted);
        assert_eq!(stop, ["out:hdmi", "out:usb"]);
        assert_eq!(start, ["out:hdmi", "out:aloop"]);
        assert_eq!(plan(&wanted, &wanted), (vec![], vec![]));
    }
}
