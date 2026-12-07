// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! The P160 rack (the XTM's P160 tab): POD16 stereo audio faders, after the Ward-Beck POD16 (1998|31, firmware
//! POD16V101, pd16v101.asm). A POD16 is a unity-gain two-by-one fader: two MXL receivers (INPUT 1, INPUT 2), the
//! transition, one MXL transmitter. As every routing point here, it is N channels: its output has as many channels
//! as the wider input (1 … 64), a narrower input on its first channels.
//!
//! The front panel as the firmware reads it:
//!   MANUAL      on: the INPUT keys select; off: they are locked out (the POD16 then follows its tallies)
//!   LOG FADE    linear dB cross fade (db_table)
//!   CROSS FADE  linear voltage cross fade (linear_table)
//!   V-FADE      linear dB V-fade: the outgoing input fades out, then the incoming fades in (xdb_table)
//!   INPUT 1 / 2 fade to that input
//!   FADE TIME   the transition, CUT (10 ms) … 2 s
//!   DUCK        a half-way fade (user, 2026-12-04: "a Duck like a half way fade"): the other input comes fully up,
//!               the one on air goes only half way down its law (LOG / V: −24 dB, CROSS: −6 dB); again: back
//!   DUCKER      a third receiver, the interrupt (user, 2026-12-04: "ducker input … the thing that lowers the program
//!               on one thing"): while it has signal (peaks over KEY_DB, held KEY_HOLD_S after) the program on air
//!               goes half way down the mode's law (LOG / V −24 dB, CROSS −6 dB) and the interrupt is heard over it;
//!               down in CUT (10 ms), back up in the FADE TIME
//!   FADER       the side module (user, 2026-12-04: "a side module that is just a fader"): one long fader, INPUT 1 at
//!               the bottom, INPUT 2 at the top, on the mode's law; moving it takes the fade by hand, an INPUT key
//!               or DUCK hands it back to the POD16
//!
//! GET  /api/pods                                   every POD16: inputs, mode, time, where the fade is, peaks
//! POST /api/pods {id, in1?, in2?, duck_in?, mode?: "log"|"cross"|"v", manual?, select?: 1|2, duck?: bool, fader?: 0…1|null, time_s?}
//! Ids are POD16, POD16.2 … POD16.99. Kept in pods.json beside the log.

mod plugin;
pub use plugin::plug;

use wbs_rackio::{lock, peaks, Reader, MAX_BLOCK, MAX_CHANNELS, RING_S};
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use wbs_mxl::{engine, MxlFlow};

/// The fade time's ends: CUT and 2 seconds (the manual: "variable from 10 mS - 2 seconds").
pub const TIME_MIN: f64 = 0.01;
pub const TIME_MAX: f64 = 2.0;
/// The dB tables' range: 255 counts of 0.1875 dB (DBK in the simulator) = 48.1 dB, then off.
const DB_RANGE: f64 = 48.1;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Log,
    Cross,
    V,
}

impl Mode {
    fn parse(s: &str) -> Option<Mode> {
        match s.to_ascii_lowercase().as_str() {
            "log" => Some(Mode::Log),
            "cross" => Some(Mode::Cross),
            "v" => Some(Mode::V),
            _ => None,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Mode::Log => "log",
            Mode::Cross => "cross",
            Mode::V => "v",
        }
    }
}

/// A fader position (0 … 1) on a dB law: 0 is off, 1 unity, between them linear in dB over DB_RANGE.
fn db_law(x: f64) -> f64 {
    if x <= 0.0 { 0.0 } else { 10f64.powf(-DB_RANGE * (1.0 - x.min(1.0)) / 20.0) }
}

/// A fader position's gain on the mode's law (CROSS: linear voltage; LOG and V: linear dB).
pub fn gain(mode: Mode, a: f64) -> f64 {
    let a = a.clamp(0.0, 1.0);
    if mode == Mode::Cross { a } else { db_law(a) }
}

/// Where each input's fader goes: the selected input up, the other off; ducked, the other up and the selected half way.
pub fn targets(select: u8, duck: bool) -> [f64; 2] {
    let (on, other) = if duck { (0.5, 1.0) } else { (1.0, 0.0) };
    if select == 2 { [other, on] } else { [on, other] }
}

/// Where the side fader at `f` puts the two faders (V: the outgoing all the way down before the incoming starts).
pub fn fader_targets(mode: Mode, f: f64) -> [f64; 2] {
    let f = f.clamp(0.0, 1.0);
    match mode {
        Mode::V => [(1.0 - 2.0 * f).max(0.0), (2.0 * f - 1.0).max(0.0)],
        _ => [1.0 - f, f],
    }
}

/// The interrupt: signal is a peak over KEY_DB on any of its channels, and it keeps the program down KEY_HOLD_S after.
pub const KEY_DB: f32 = -40.0;
pub const KEY_HOLD_S: f64 = 0.5;

/// A hand on the side fader moves the sound this fast (a full throw in 10 ms at most), not at the fade time.
const FADER_S: f64 = 0.01;

/// Move the two faders one sample towards their targets. A fade takes `step`'s time; a V-fade takes the same time in
/// two halves: the faders going down move first (at twice the rate), the ones going up wait for them.
pub fn advance(mode: Mode, a: &mut [f64; 2], target: [f64; 2], step: f64) {
    let v = mode == Mode::V;
    let falling = (0..2).any(|k| a[k] > target[k] + 1e-12);
    for k in 0..2 {
        let st = if v { 2.0 * step } else { step };
        if a[k] > target[k] {
            a[k] = (a[k] - st).max(target[k]);
        } else if a[k] < target[k] && !(v && falling) {
            a[k] = (a[k] + st).min(target[k]);
        }
    }
}

struct Pod {
    inputs: [String; 2],
    labels: [String; 2],
    mode: Mode,
    manual: bool,
    /// the input faded to (1 or 2)
    select: u8,
    /// DUCK held: the other input up, this one half way
    duck: bool,
    /// the ducker's key flow, its label, and whether it is ducking now (samples of hold left)
    key: String,
    key_label: String,
    keyed: bool,
    key_hold: f64,
    key_peak: Vec<f32>,
    /// the program's gain under the interrupt (1: not lowered)
    key_g: f64,
    /// the side fader, when a hand is on it (0: INPUT 1 … 1: INPUT 2)
    fader: Option<f64>,
    time_s: f64,
    /// each input's fader, 0 … 1
    a: [f64; 2],
    channels: usize,
    rate: u32,
    out: Option<Arc<MxlFlow>>,
    in_peak: [Vec<f32>; 2],
    out_peak: Vec<f32>,
    error: String,
    stop: Option<Arc<AtomicBool>>,
}

impl Pod {
    fn new() -> Pod {
        Pod {
            inputs: Default::default(),
            labels: Default::default(),
            mode: Mode::Log,
            manual: true,
            select: 1,
            duck: false,
            key: String::new(),
            key_label: String::new(),
            keyed: false,
            key_hold: 0.0,
            key_peak: Vec::new(),
            key_g: 1.0,
            fader: None,
            time_s: 1.0,
            a: [1.0, 0.0],
            channels: 0,
            rate: 0,
            out: None,
            in_peak: Default::default(),
            out_peak: Vec::new(),
            error: String::new(),
            stop: None,
        }
    }

    fn json(&self, id: &str) -> Value {
        let db = |v: &[f32]| v.iter().map(|p| if *p > 1e-6 { (20.0 * p.log10() * 10.0).round() / 10.0 } else { -120.0 }).collect::<Vec<_>>();
        let gain_db = self.a.map(|a| gain(self.mode, a)).map(|g| if g > 1e-6 { (20.0 * g.log10() * 10.0).round() / 10.0 } else { -120.0 });
        json!({
            "id": id, "in1": self.inputs[0], "in2": self.inputs[1], "in1_label": self.labels[0], "in2_label": self.labels[1],
            "mode": self.mode.name(), "manual": self.manual, "select": self.select, "duck": self.duck,
            "duck_in": self.key, "duck_in_label": self.key_label, "keyed": self.keyed, "duck_in_dbfs": db(&self.key_peak), "fader": self.fader, "time_s": self.time_s,
            "faders": self.a.map(|a| (a * 1000.0).round() / 1000.0), "fading": (0..2).any(|k| (self.a[k] - self.target()[k]).abs() > 1e-6),
            "gain_db": gain_db,
            "channels": self.channels, "rate": self.rate,
            "out_flow": self.out.as_ref().map(|f| f.flow_id.clone()), "out_label": self.out.as_ref().map(|f| f.label.clone()),
            "in1_dbfs": db(&self.in_peak[0]), "in2_dbfs": db(&self.in_peak[1]), "out_dbfs": db(&self.out_peak), "error": self.error,
        })
    }

    fn target(&self) -> [f64; 2] {
        match self.fader {
            Some(f) => fader_targets(self.mode, f),
            None => targets(self.select, self.duck),
        }
    }
}

type Shared = Arc<Mutex<Pod>>;

fn state() -> &'static Mutex<BTreeMap<String, Shared>> {
    static S: OnceLock<Mutex<BTreeMap<String, Shared>>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(BTreeMap::new()))
}

/// POD16, POD16.2 … POD16.99.
fn valid_id(id: &str) -> bool {
    let mut p = id.split('.');
    p.next() == Some("POD16") && p.next().is_none_or(|n| n.parse::<u32>().is_ok_and(|n| (2..100).contains(&n))) && p.next().is_none()
}

pub fn out_flow_id(id: &str) -> String {
    format!("wbs-pod-{}", id.to_ascii_lowercase().replace('.', "-"))
}

fn pod(id: &str) -> Result<Shared, String> {
    if !valid_id(id) {
        return Err(format!("no POD16 '{id}' (POD16, POD16.2 … POD16.99)"));
    }
    Ok(lock(state()).entry(id.to_string()).or_insert_with(|| Arc::new(Mutex::new(Pod::new()))).clone())
}

pub fn status() -> Value {
    let s = lock(state());
    let pods: Map<String, Value> = s.iter().map(|(id, p)| (id.clone(), lock(p).json(id))).collect();
    json!({"pods": pods, "time_range": [TIME_MIN, TIME_MAX], "modes": ["log", "cross", "v"], "max_channels": MAX_CHANNELS})
}

/// Apply one POST; the reply is that POD16.
pub fn post(d: &Map<String, Value>) -> Result<Value, String> {
    let id = d.get("id").and_then(Value::as_str).ok_or("id is missing")?.to_string();
    let p = pod(&id)?;
    {
        let mut g = lock(&p);
        if let Some(m) = d.get("mode") {
            g.mode = Mode::parse(m.as_str().unwrap_or_default()).ok_or("mode must be log, cross or v")?;
        }
        if let Some(m) = d.get("manual") {
            g.manual = wbs_pyshim::truthy(m);
        }
        if let Some(t) = d.get("time_s") {
            g.time_s = t.as_f64().ok_or("time_s must be a number")?.clamp(TIME_MIN, TIME_MAX);
        }
        if let Some(s) = d.get("select") {
            let s = s.as_u64().filter(|s| *s == 1 || *s == 2).ok_or("select must be 1 or 2")? as u8;
            if !g.manual {
                return Err(format!("{id}: MANUAL is off, the INPUT keys are locked out"));
            }
            g.select = s;
            g.duck = false;
            g.fader = None;
        }
        if let Some(dk) = d.get("duck") {
            if !g.manual {
                return Err(format!("{id}: MANUAL is off, DUCK is locked out"));
            }
            g.duck = wbs_pyshim::truthy(dk);
            g.fader = None;
        }
        if let Some(f) = d.get("fader") {
            g.fader = if f.is_null() { None } else { Some(f.as_f64().ok_or("fader must be 0 … 1 or null")?.clamp(0.0, 1.0)) };
            // the INPUT key lit is the side the fader is nearer
            if let Some(f) = g.fader {
                g.select = if f > 0.5 { 2 } else { 1 };
                g.duck = false;
            }
        }
    }
    let mut restart = false;
    if let Some(v) = d.get("duck_in") {
        let v = v.as_str().unwrap_or_default().trim().to_string();
        if v == out_flow_id(&id) {
            return Err(format!("{id} cannot key from its own output"));
        }
        let mut g = lock(&p);
        if g.key != v {
            g.key = v;
            g.keyed = false;
            g.key_hold = 0.0;
            g.key_peak.clear();
            g.key_label.clear();
            restart = true;
        }
    }
    for (k, i) in [("in1", 0usize), ("in2", 1)] {
        if let Some(v) = d.get(k) {
            let v = v.as_str().unwrap_or_default().trim().to_string();
            if v == out_flow_id(&id) {
                return Err(format!("{id} cannot take its own output"));
            }
            let mut g = lock(&p);
            if g.inputs[i] != v {
                g.inputs[i] = v;
                restart = true;
            }
        }
    }
    if restart || lock(&p).stop.is_none() {
        run(&id, &p);
    }
    save();
    let v = lock(&p).json(&id);
    Ok(v)
}

/// (Re)start the POD16's worker. Every POD16 transmits (user, 2026-12-04: "each of these P160 modules shall generate
/// an out"): with no inputs its flow is two channels of silence at 48 kHz, there for the router and the receivers.
fn run(id: &str, p: &Shared) {
    let old = {
        let mut g = lock(p);
        g.error.clear();
        g.stop.take()
    };
    if let Some(stop) = old {
        stop.store(true, Ordering::Release);
    }
    let stop = Arc::new(AtomicBool::new(false));
    lock(p).stop = Some(stop.clone());
    let (id, p) = (id.to_string(), p.clone());
    std::thread::Builder::new().name(format!("pod-{id}")).spawn(move || worker(&id, &p, &stop)).ok();
}

fn close_out(p: &Shared) {
    let out = {
        let mut g = lock(p);
        g.channels = 0;
        g.out_peak.clear();
        g.in_peak = Default::default();
        g.out.take()
    };
    if let Some(f) = out {
        wbs_mxl::unregister_flow(&f.flow_id);
        f.close();
    }
}

/// One input: its reader and where it has been read to.
struct In {
    src: String,
    r: Option<Reader>,
    cursor: usize,
}

impl In {
    fn avail(&mut self) -> usize {
        let Some(r) = &self.r else { return 0 };
        let Some(head) = r.head() else {
            self.r = None;
            return 0;
        };
        let len = r.len().max(1);
        let mut a = (head + len - self.cursor) % len;
        if a > MAX_BLOCK {
            self.cursor = (head + len - MAX_BLOCK) % len;
            a = MAX_BLOCK;
        }
        a
    }
    fn take(&mut self, n: usize) -> Vec<Vec<f32>> {
        let Some(r) = &self.r else { return Vec::new() };
        let len = r.len().max(1);
        let c = r.read(self.cursor, n);
        self.cursor = (self.cursor + n) % len;
        c
    }
}

fn worker(id: &str, p: &Shared, stop: &AtomicBool) {
    let (srcs, key) = { let g = lock(p); (g.inputs.clone(), g.key.clone()) };
    // INPUT 1, INPUT 2, then the ducker's key (listened to, never mixed)
    let mut ins: Vec<In> = srcs.iter().chain(std::iter::once(&key)).map(|s| In { src: s.clone(), r: None, cursor: 0 }).collect();
    let mut tries = std::time::Instant::now() - Duration::from_secs(10);
    let mut quiet = std::time::Instant::now();
    while !stop.load(Ordering::Acquire) {
        // (re)open what is missing, every second
        if ins.iter().any(|i| !i.src.is_empty() && i.r.is_none()) && tries.elapsed() >= Duration::from_secs(1) {
            tries = std::time::Instant::now();
            let mut why = Vec::new();
            for (k, i) in ins.iter_mut().enumerate() {
                if i.src.is_empty() || i.r.is_some() {
                    continue;
                }
                let name = if k == 2 { "DUCKER".to_string() } else { format!("INPUT {}", k + 1) };
                match Reader::open(&i.src) {
                    Some(r) if (1..=MAX_CHANNELS).contains(&r.channels()) => {
                        i.cursor = r.head().unwrap_or(0);
                        let mut g = lock(p);
                        if k == 2 { g.key_label = r.label(); } else { g.labels[k] = r.label(); }
                        drop(g);
                        i.r = Some(r);
                    }
                    Some(r) => why.push(format!("{name}: {} channels (1 … {MAX_CHANNELS})", r.channels())),
                    None => why.push(format!("{name}: {} not found", i.src)),
                }
            }
            open_out(id, p, &ins[..2]);
            lock(p).error = why.join("; ");
        }
        // the clock is the first live input; the other gives what it has, the rest silence (the key is never the clock)
        let lead = ins[..2].iter().position(|i| i.r.is_some());
        let Some(lead) = lead else {
            // nothing received: silence at the flow's own rate, so the output is always there
            if lock(p).out.is_none() {
                open_silent(id, p);
            }
            let (out, ch, rate) = { let g = lock(p); (g.out.clone(), g.channels.max(1), g.rate.max(1)) };
            let n = (rate as f64 * quiet.elapsed().as_secs_f64()) as usize;
            if n > 0 {
                quiet = std::time::Instant::now();
                if let Some(f) = out {
                    wbs_mxl::write_planar(&f, &vec![vec![0.0f64; n.min(MAX_BLOCK)]; ch]);
                }
                let mut g = lock(p);
                g.out_peak = vec![0.0; ch];
                g.in_peak = Default::default();
            }
            std::thread::sleep(Duration::from_millis(5));
            continue;
        };
        quiet = std::time::Instant::now();
        let n = ins[lead].avail();
        if n == 0 {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        let blocks: Vec<Vec<Vec<f32>>> = ins
            .iter_mut()
            .enumerate()
            .map(|(k, i)| if k == lead { i.take(n) } else { let a = i.avail().min(n); i.take(a) })
            .collect();
        let (out, ch) = {
            let mut g = lock(p);
            let ch = g.channels.max(1);
            let rate = g.rate.max(1) as f64;
            // the interrupt: signal holds the program down KEY_HOLD_S
            if let Some(kb) = blocks.get(2) {
                if ins[2].r.is_some() {
                    if !kb.is_empty() {
                        peaks(kb, &mut g.key_peak);
                    }
                    let lim = 10f32.powf(KEY_DB / 20.0);
                    let hot = kb.iter().any(|c| c.iter().any(|v| v.abs() > lim));
                    g.key_hold = if hot { KEY_HOLD_S * rate } else { (g.key_hold - n as f64).max(0.0) };
                } else {
                    g.key_hold = 0.0;
                }
                g.keyed = g.key_hold > 0.0;
            }
            let t = if g.fader.is_some() { FADER_S } else { g.time_s.max(TIME_MIN) };
            let (target, step, mode) = (g.target(), 1.0 / (t * rate), g.mode);
            let mut mix = vec![vec![0.0f64; n]; ch];
            // the program's gain under the interrupt: down in CUT, back up in the fade time
            let (low, down, up) = (gain(mode, 0.5), 1.0 / (TIME_MIN * rate), 1.0 / (g.time_s.max(TIME_MIN) * rate));
            let key_on = g.keyed;
            for i in 0..n {
                let kt = if key_on { low } else { 1.0 };
                g.key_g = if g.key_g > kt { (g.key_g - down).max(kt) } else { (g.key_g + up).min(kt) };
                let kg = g.key_g;
                // the faders move one sample's worth towards where they go
                let mut a = g.a;
                advance(mode, &mut a, target, step);
                g.a = a;
                let (g1, g2) = (gain(mode, a[0]) * kg, gain(mode, a[1]) * kg);
                for (k, gain) in [(0usize, g1), (1, g2)] {
                    if gain == 0.0 {
                        continue;
                    }
                    for (c, data) in blocks[k].iter().enumerate().take(ch) {
                        if let Some(v) = data.get(i) {
                            mix[c][i] += gain * *v as f64;
                        }
                    }
                }
                // the interrupt over it, at unity
                if key_on || kg < 1.0 {
                    if let Some(kb) = blocks.get(2) {
                        for (c, data) in kb.iter().enumerate().take(ch) {
                            if let Some(v) = data.get(i) {
                                mix[c][i] += *v as f64;
                            }
                        }
                    }
                }
            }
            for (k, b) in blocks.iter().enumerate().take(2) {
                if !b.is_empty() {
                    peaks(b, &mut g.in_peak[k]);
                }
            }
            let f: Vec<Vec<f32>> = mix.iter().map(|c| c.iter().map(|v| *v as f32).collect()).collect();
            peaks(&f, &mut g.out_peak);
            (g.out.clone(), mix)
        };
        if let Some(f) = out {
            wbs_mxl::write_planar(&f, &ch);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// The output of a POD16 that receives nothing: two channels at 48 kHz.
fn open_silent(id: &str, p: &Shared) {
    let e = engine();
    let f = Arc::new(MxlFlow::new(&e.shm_base_dir(), &e.domain_id(), &out_flow_id(id), &format!("{id} Stereo Audio Fader"), 48000, 2, 48000 * RING_S, 256, "rack"));
    wbs_mxl::register_flow(f.clone());
    let mut g = lock(p);
    g.channels = 2;
    g.rate = 48000;
    g.out = Some(f);
}

/// The POD16's output: as many channels as the wider input, at the first live input's rate.
fn open_out(id: &str, p: &Shared, ins: &[In]) {
    let live: Vec<&Reader> = ins.iter().filter_map(|i| i.r.as_ref()).collect();
    let Some(first) = live.first() else { return };
    let ch = live.iter().map(|r| r.channels()).max().unwrap_or(2);
    let rate = first.rate();
    if live.iter().any(|r| r.rate() != rate) {
        lock(p).error = "INPUT 1 and INPUT 2 run at different rates".into();
    }
    {
        let g = lock(p);
        if g.out.as_ref().is_some_and(|f| f.channel_count == ch && f.sample_rate == rate) {
            return;
        }
    }
    close_out(p);
    let e = engine();
    let label = format!("{id} Stereo Audio Fader");
    let f = Arc::new(MxlFlow::new(&e.shm_base_dir(), &e.domain_id(), &out_flow_id(id), &label, rate, ch, rate as usize * RING_S, 256, "rack"));
    wbs_mxl::register_flow(f.clone());
    wbs_log::info("pods", &format!("{id}: writing {} ({ch} ch, {rate} Hz)", f.flow_id));
    let mut g = lock(p);
    g.channels = ch;
    g.rate = rate;
    g.out = Some(f);
}

fn file() -> PathBuf {
    wbs_log::log_path().with_file_name("pods.json")
}

fn save() {
    let s = lock(state());
    let m: Map<String, Value> = s
        .iter()
        .map(|(id, p)| {
            let g = lock(p);
            (id.clone(), json!({"in1": g.inputs[0], "in2": g.inputs[1], "duck_in": g.key, "mode": g.mode.name(), "manual": g.manual, "select": g.select, "duck": g.duck, "time_s": g.time_s}))
        })
        .collect();
    let f = file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Err(e) = std::fs::write(&f, serde_json::to_string_pretty(&Value::Object(m)).unwrap_or_default()) {
        wbs_log::warn("pods", &format!("could not save {}: {e}", f.display()));
    }
}

/// The P160's POD16s (the XTM's P160 tab: POD16, POD16.2 … POD16.5): each runs from the start, transmitting.
pub const P160: [&str; 5] = ["POD16", "POD16.2", "POD16.3", "POD16.4", "POD16.5"];

/// The POD16s as they were saved, receiving again; every P160 POD16 transmitting.
pub fn start() {
    restore();
    // an input with nothing picked: the M7886 announcers feed them, two to a POD16 (user, 2026-12-06: "all the
    // announcers should feed this by default"): POD16 announcers 1 + 2, POD16.2 3 + 4 … POD16.4 7 + 8 (apps/coms
    // wbs-coms-mic<n>); one picked stays as picked
    for (k, id) in P160.iter().enumerate().take(4) {
        if let Ok(p) = pod(id) {
            let (set, running) = {
                let mut g = lock(&p);
                let mut set = false;
                for j in 0..2 {
                    if g.inputs[j].is_empty() { g.inputs[j] = format!("wbs-coms-mic{}", 2 * k + j + 1); set = true; }
                }
                (set, g.stop.is_some())
            };
            // a restored one already running opens its new receivers
            if set && running { run(id, &p); }
        }
    }
    for id in P160 {
        if let Ok(p) = pod(id) {
            if lock(&p).stop.is_none() {
                run(id, &p);
            }
        }
    }
}

fn restore() {
    let Ok(text) = std::fs::read_to_string(file()) else { return };
    let Ok(Value::Object(saved)) = serde_json::from_str::<Value>(&text) else { return };
    for (id, v) in saved {
        let Ok(p) = pod(&id) else { continue };
        {
            let mut g = lock(&p);
            let s = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default().to_string();
            g.inputs = [s("in1"), s("in2")];
            g.key = s("duck_in");
            g.mode = Mode::parse(&s("mode")).unwrap_or(Mode::Log);
            g.manual = v.get("manual").and_then(Value::as_bool).unwrap_or(true);
            g.select = if v.get("select").and_then(Value::as_u64) == Some(2) { 2 } else { 1 };
            g.time_s = v.get("time_s").and_then(Value::as_f64).unwrap_or(1.0).clamp(TIME_MIN, TIME_MAX);
            g.duck = v.get("duck").and_then(Value::as_bool).unwrap_or(false);
            g.a = g.target();
        }
        run(&id, &p);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids() {
        assert!(valid_id("POD16") && valid_id("POD16.10"));
        assert!(!valid_id("POD16.1") && !valid_id("POD17") && !valid_id("POD16.2.3"));
        assert_eq!(out_flow_id("POD16.3"), "wbs-pod-pod16-3");
    }

    /// Run a fade to its end; the gains on the way (every 1 % of the time).
    fn fade(mode: Mode, from: [f64; 2], to: [f64; 2]) -> Vec<(f64, f64)> {
        let mut a = from;
        (0..=100).map(|_| { let g = (gain(mode, a[0]), gain(mode, a[1])); advance(mode, &mut a, to, 0.01); g }).collect()
    }

    #[test]
    fn the_three_laws() {
        let (one, two) = (targets(1, false), targets(2, false));
        assert_eq!((one, two), ([1.0, 0.0], [0.0, 1.0]));
        for m in [Mode::Log, Mode::Cross, Mode::V] {
            let f = fade(m, one, two);
            assert_eq!(f[0], (1.0, 0.0), "{m:?} starts on INPUT 1");
            assert_eq!(*f.last().unwrap(), (0.0, 1.0), "{m:?} ends on INPUT 2, in the fade time");
        }
        // linear voltage: half and half at the middle; linear dB: each 24 dB down
        let (a, b) = fade(Mode::Cross, one, two)[50];
        assert!((a - 0.5).abs() < 1e-9 && (b - 0.5).abs() < 1e-9);
        let (a, b) = fade(Mode::Log, one, two)[50];
        assert!((20.0 * a.log10() + DB_RANGE / 2.0).abs() < 1e-6 && (a - b).abs() < 1e-9);
        // V: the outgoing is gone at the middle before the incoming starts
        let v = fade(Mode::V, one, two);
        assert!(v[50].0 < 1e-9 && v[50].1 == 0.0);
        assert!(v[25].1 == 0.0 && v[75].0 == 0.0 && v[75].1 > 0.0);
    }

    #[test]
    fn the_side_fader() {
        assert_eq!(fader_targets(Mode::Cross, 0.25), [0.75, 0.25]);
        assert_eq!(fader_targets(Mode::V, 0.25), [0.5, 0.0]);
        assert_eq!(fader_targets(Mode::V, 0.5), [0.0, 0.0]);
        assert_eq!(fader_targets(Mode::Log, 1.0), targets(2, false));
    }

    #[test]
    fn duck_is_a_half_way_fade() {
        // on INPUT 1, DUCK: INPUT 2 comes fully up, INPUT 1 half way down its law
        assert_eq!(targets(1, true), [0.5, 1.0]);
        let end = *fade(Mode::Log, targets(1, false), targets(1, true)).last().unwrap();
        assert!((20.0 * end.0.log10() + DB_RANGE / 2.0).abs() < 1e-6 && end.1 == 1.0, "LOG: -24 dB under");
        let end = *fade(Mode::Cross, targets(1, false), targets(1, true)).last().unwrap();
        assert!((end.0 - 0.5).abs() < 1e-9 && end.1 == 1.0, "CROSS: -6 dB under");
        assert_eq!(*fade(Mode::Log, targets(1, true), targets(1, false)).last().unwrap(), (1.0, 0.0), "again: back");
    }
}
