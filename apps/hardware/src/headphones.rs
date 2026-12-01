// Copyright (c) 2026 Ward-Beck Systems (Ward-Beck.com - Ward-Beck.ca). All rights reserved.
//! Headphones on Cue/HP (HW 2), with the listener's ears protected.
//!
//! The TAP itself feeds every connected pair of headphones from the Cue/HP bus (`wbs_hw2.monitor`):
//! Bluetooth headphones (`bluez_output.*`) and the wired jack (an ALSA card whose active port is its
//! headphones port — counted only while the jack is plugged). Each feed:
//!   - follows the headphones: starts when they connect, stops the moment they go;
//!   - starts safe: from SAFE_DB, faded up to the HP knob over RAMP_S seconds, every time;
//!   - is pinned to its headphones (`node.dont-reconnect`): when they go it is cut, never moved to the
//!     speakers; with no headphones Cue/HP is silent;
//!   - is limited: the HP knob's gain, then a peak limiter at the ceiling (user selectable, -12 dBFS
//!     to start), then a hard clamp at the ceiling, so nothing louder ever reaches the ears.
//!
//! The panel is the M475A stereo monitor module: an input selector (five interlocked keys), the level
//! knob, MUTE and MONO.
//!
//!   GET  /api/headphones -> {"level", "ceiling_db", "follow", "source", "mute", "mono", "sources", "headphones", "peak_db"}
//!   POST /api/headphones {"level": 0-1, "ceiling_db": -24…0, "follow", "source": bus, "mute", "mono"}

use serde_json::{json, Value};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use wbs_common::pactl::run_cmd;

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
}

impl Default for Settings {
    fn default() -> Self {
        Settings { level: 0.5, ceiling_db: -12.0, follow: true, source: SOURCES[0].0.into(), mute: false, mono: false }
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
// State
// ---------------------------------------------------------------------------

struct Feed {
    phones: Phones,
    stop: Arc<AtomicBool>,
    since: Instant,
    /// the bus it listens to (a new selection restarts the feed, safe again)
    source: String,
}

struct State {
    settings: Settings,
    connected: Vec<Phones>,
    feeds: HashMap<String, Feed>,
    /// the loudest sample sent in the last second (dBFS)
    peak_db: f64,
}

fn state() -> MutexGuard<'static, State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(State { settings: load(), connected: Vec::new(), feeds: HashMap::new(), peak_db: -120.0 }))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn file() -> PathBuf {
    wbs_log::log_path().with_file_name("headphones.json")
}

fn load() -> Settings {
    let v: Option<Value> = std::fs::read_to_string(file()).ok().and_then(|t| serde_json::from_str(&t).ok());
    let d = Settings::default();
    let f = |k: &str, dflt: f64| v.as_ref().and_then(|v| v.get(k)).and_then(Value::as_f64).unwrap_or(dflt);
    let b = |k: &str, dflt: bool| v.as_ref().and_then(|v| v.get(k)).and_then(Value::as_bool).unwrap_or(dflt);
    let source = v.as_ref().and_then(|v| v.get("source")).and_then(Value::as_str).filter(|s| SOURCES.iter().any(|(b, _)| b == s)).map(String::from);
    Settings {
        level: f("level", d.level).clamp(0.0, 1.0),
        ceiling_db: f("ceiling_db", d.ceiling_db).clamp(CEILING_MIN, CEILING_MAX),
        follow: b("follow", d.follow),
        source: source.unwrap_or(d.source),
        mute: b("mute", d.mute),
        mono: b("mono", d.mono),
    }
}

fn save(s: &Settings) {
    let f = file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let v = json!({"level": s.level, "ceiling_db": s.ceiling_db, "follow": s.follow, "source": s.source, "mute": s.mute, "mono": s.mono});
    let _ = std::fs::write(f, serde_json::to_string_pretty(&v).unwrap_or_default());
}

pub fn status() -> Value {
    let g = state();
    let phones: Vec<Value> = g
        .connected
        .iter()
        .map(|p| {
            let feed = g.feeds.get(&p.sink);
            json!({"sink": p.sink, "label": p.label, "kind": p.kind, "feeding": feed.is_some(),
                   "ramping": feed.map(|f| f.since.elapsed().as_secs_f64() < RAMP_S).unwrap_or(false)})
        })
        .collect();
    json!({
        "level": g.settings.level, "ceiling_db": g.settings.ceiling_db, "follow": g.settings.follow,
        "source": g.settings.source, "mute": g.settings.mute, "mono": g.settings.mono,
        "sources": SOURCES.iter().map(|(b, l)| json!({"bus": b, "label": l})).collect::<Vec<_>>(),
        "safe_db": SAFE_DB, "ramp_s": RAMP_S, "ceiling_range": [CEILING_MIN, CEILING_MAX],
        "headphones": phones, "peak_db": (g.peak_db * 10.0).round() / 10.0,
    })
}

pub fn set(data: &serde_json::Map<String, Value>) -> Result<Value, String> {
    {
        let mut g = state();
        if let Some(v) = data.get("level") {
            g.settings.level = v.as_f64().filter(|x| x.is_finite()).ok_or("level must be 0 to 1")?.clamp(0.0, 1.0);
        }
        if let Some(v) = data.get("ceiling_db") {
            g.settings.ceiling_db = v.as_f64().filter(|x| x.is_finite()).ok_or("ceiling_db must be a number")?.clamp(CEILING_MIN, CEILING_MAX);
        }
        if let Some(v) = data.get("follow") {
            g.settings.follow = v.as_bool().ok_or("follow must be true or false")?;
        }
        if let Some(v) = data.get("source") {
            let b = v.as_str().filter(|s| SOURCES.iter().any(|(b, _)| b == s)).ok_or("source must be one of the TAP buses in sources")?;
            g.settings.source = b.to_string();
        }
        if let Some(v) = data.get("mute") {
            g.settings.mute = v.as_bool().ok_or("mute must be true or false")?;
        }
        if let Some(v) = data.get("mono") {
            g.settings.mono = v.as_bool().ok_or("mono must be true or false")?;
        }
        save(&g.settings);
    }
    reconcile();
    Ok(status())
}

// ---------------------------------------------------------------------------
// The watcher and the feeds
// ---------------------------------------------------------------------------

/// Look for headphones every half second; start and stop the feeds to match.
pub fn start() {
    thread::Builder::new()
        .name("headphones".into())
        .spawn(|| loop {
            reconcile();
            thread::sleep(Duration::from_millis(500));
        })
        .ok();
}

fn reconcile() {
    let (code, out, _) = run_cmd(&["pactl", "-f", "json", "list", "sinks"]);
    let sinks: Vec<Value> = if code == 0 { serde_json::from_str::<Value>(&out).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default() } else { Vec::new() };
    let found = find(&sinks);
    let mut g = state();
    let (follow, source) = (g.settings.follow, g.settings.source.clone());
    // Gone (or not followed, or another input selected): cut at once
    let stale: Vec<String> = g.feeds.iter().filter(|(k, f)| !follow || f.source != source || !found.iter().any(|p| &p.sink == *k)).map(|(k, _)| k.clone()).collect();
    for k in stale {
        if let Some(f) = g.feeds.remove(&k) {
            f.stop.store(true, Ordering::SeqCst);
            wbs_log::info("headphones", &format!("{} gone: feed cut", f.phones.label));
        }
    }
    // New: a feed of its own, starting safe
    if follow {
        for p in &found {
            if !g.feeds.contains_key(&p.sink) {
                let stop = Arc::new(AtomicBool::new(false));
                wbs_log::info("headphones", &format!("{} ({}) connected: fading up from {SAFE_DB} dB", p.label, p.kind));
                let (phones, st, src) = (p.clone(), stop.clone(), source.clone());
                thread::Builder::new().name("hp-feed".into()).spawn(move || feed(phones, &src, st)).ok();
                g.feeds.insert(p.sink.clone(), Feed { phones: p.clone(), stop, since: Instant::now(), source: source.clone() });
            }
        }
    }
    g.connected = found;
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

/// One pair of headphones: Cue/HP → knob → fade-in → limiter → the headphones, until `stop`.
fn feed(phones: Phones, source: &str, stop: Arc<AtomicBool>) {
    let rate = RATE.to_string();
    let dev_in = format!("--device={source}.monitor");
    let dev_out = format!("--device={}", phones.sink);
    let fmt = ["--format=float32le", "--channels=2"];
    let Some(mut rec) = spawn(&["parec", &dev_in, fmt[0], fmt[1], &format!("--rate={rate}"), "--latency-msec=20"], false) else { return };
    let Some(mut play) = spawn(&["pacat", "--playback", &dev_out, fmt[0], fmt[1], &format!("--rate={rate}"), "--latency-msec=40",
        "--property=node.dont-reconnect=true", "--property=media.name=wbs_hp_feed", "--client-name=Ward-Beck TAP headphones"], true) else {
        wbs_sys::kill(rec.id(), wbs_sys::SIGTERM);
        let _ = rec.wait();
        return;
    };
    let (Some(mut src), Some(mut dst)) = (rec.stdout.take(), play.stdin.take()) else { return };
    let started = Instant::now();
    let mut lim = Limiter::new();
    let mut buf = vec![0u8; 256 * 8]; // 256 stereo float frames
    let mut out = vec![0u8; buf.len()];
    let (mut peak, mut peak_at) = (0f32, Instant::now());
    while !stop.load(Ordering::SeqCst) {
        if src.read_exact(&mut buf).is_err() {
            break;
        }
        let (knob, ceil, mute, mono) = {
            let g = state();
            (knob_db(g.settings.level), 10f32.powf(g.settings.ceiling_db as f32 / 20.0), g.settings.mute, g.settings.mono)
        };
        let gain = if mute { 0.0 } else { knob.map(|k| 10f32.powf(ramp_db(started.elapsed().as_secs_f64(), k) as f32 / 20.0)).unwrap_or(0.0) };
        for (i, fr) in buf.chunks_exact(8).enumerate() {
            let mut l = f32::from_le_bytes(fr[0..4].try_into().unwrap()) * gain;
            let mut r = f32::from_le_bytes(fr[4..8].try_into().unwrap()) * gain;
            if !l.is_finite() || !r.is_finite() {
                (l, r) = (0.0, 0.0);
            }
            if mono {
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
            state().peak_db = 20.0 * (peak.max(1e-6) as f64).log10();
            (peak, peak_at) = (0.0, Instant::now());
        }
    }
    for c in [&mut rec, &mut play] {
        wbs_sys::kill(c.id(), wbs_sys::SIGTERM);
        let _ = c.wait();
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
}
