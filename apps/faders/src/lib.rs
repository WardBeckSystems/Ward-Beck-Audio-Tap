// Copyright (c) 2026 Ward-Beck Systems (Ward-Beck.com - Ward-Beck.ca). All rights reserved.
//! The FADERS rack (the XTM's M470F modules): ten faders, the Penny & Giles fader of the AMS-81 with the M470A's
//! four AUX sends and the M470C's assigns (MASTER 1 / 2, SUB 1 … 8), onto the console's buses.
//!
//!   channels 1 … 8   mono: an MXL flow's first channel
//!   channels 9, 10   stereo: a flow's channels 1 / 2 (a mono flow feeds both)
//!
//! Each strip: the fader (−16 = OFF … +15 dB, the AMS-81's range), PAN (constant power, −3 dB at the centre; on a
//! stereo strip the balance), CH ON, the assigns M1 (left) and M2 (right), SUB 1 … 8 (paired 1/2 … 7/8: odd the
//! left share, even the right share, after the fader), and AUX 1 … 4 (the strip summed to mono, stereo (L+R)/2, × the
//! send level −60 = OFF … +10 dB, its ON key (after the M520's; off = silent); PRE before the fader, still × CH
//! ON; else after it).
//!
//! SOLO (the M470A's): solo in place. While any strip is soloed, MASTER and SUB carry only the soloed strips; the
//! AUX sends are untouched (pre and post as ever).
//!
//! Three transmitters: wbs-faders-master (2 ch, "FADERS MASTER"), wbs-faders-sub (8 ch, "FADERS SUB 1-8"),
//! wbs-faders-aux (4 ch, "FADERS AUX 1-4"). Gains move on a 10 ms ramp, so a fader moved is never a click.
//!
//! GET  /api/faders   {channels: [{ch, stereo, flow, label, level_db, pan, on, solo, m1, m2, subs: [8], aux: [{level_db,
//!                    pre, on}] ×4, dbfs}] ×10, buses: {master|sub|aux: {flow, dbfs}}, error}
//! POST /api/faders   {ch: 1…10, flow?, level_db?, pan?, on?, solo?, m1?, m2?, subs?: [bool ×8]}
//!                    {ch: 1…10, aux: 1…4, level_db?, pre?, on?}
//! Kept in faders.json beside the log.

mod plugin;
pub use plugin::plug;

use serde_json::{json, Map, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use wbs_mxl::{engine, MxlFlow};
use wbs_rackio::{lock, peaks, Reader, MAX_BLOCK, MAX_CHANNELS, RING_S};

pub const STRIPS: usize = 10;
/// channels 9 and 10 are stereo
pub fn stereo(k: usize) -> bool {
    k >= 8
}
pub const FADER_RANGE: [f64; 2] = [-16.0, 15.0];
pub const AUX_RANGE: [f64; 2] = [-60.0, 10.0];
const RATE: u32 = 48000;
const RAMP_S: f64 = 0.01;
/// the three transmitters: id, label, channels
pub const OUTS: [(&str, &str, usize); 3] =
    [("wbs-faders-master", "FADERS MASTER", 2), ("wbs-faders-sub", "FADERS SUB 1-8", 8), ("wbs-faders-aux", "FADERS AUX 1-4", 4)];
/// the subs
pub const SUBS: usize = 8;
/// the coefficients a strip has: master L, R, sub 1 … 8, aux 1 … 4
const NC: usize = 2 + SUBS + 4;
const AUX0: usize = 2 + SUBS;

/// The fader: its bottom (−16) is off.
pub fn fader_gain(db: f64) -> f64 {
    if db <= FADER_RANGE[0] { 0.0 } else { 10f64.powf(db.min(FADER_RANGE[1]) / 20.0) }
}
/// An AUX send: its bottom (−60) is off.
pub fn aux_gain(db: f64) -> f64 {
    if db <= AUX_RANGE[0] { 0.0 } else { 10f64.powf(db.min(AUX_RANGE[1]) / 20.0) }
}
/// Constant-power pan: (left, right), −3 dB each at the centre.
pub fn pan_law(pan: f64) -> (f64, f64) {
    let t = (pan.clamp(-1.0, 1.0) + 1.0) * std::f64::consts::FRAC_PI_4;
    (t.cos(), t.sin())
}

#[derive(Clone, Copy)]
pub struct Aux {
    pub level_db: f64,
    pub pre: bool,
    pub on: bool,
}

#[derive(Clone)]
pub struct Strip {
    pub flow: String,
    pub label: String,
    pub level_db: f64,
    pub pan: f64,
    pub on: bool,
    pub solo: bool,
    pub m1: bool,
    pub m2: bool,
    pub subs: [bool; SUBS],
    pub aux: [Aux; 4],
    peak: Vec<f32>,
    g: [f64; NC],
}

impl Strip {
    pub fn new() -> Strip {
        Strip {
            flow: String::new(),
            label: String::new(),
            level_db: 0.0,
            pan: 0.0,
            on: true,
            solo: false,
            m1: true,
            m2: true,
            subs: [false; SUBS],
            aux: [Aux { level_db: AUX_RANGE[0], pre: false, on: true }; 4],
            peak: Vec::new(),
            g: [0.0; NC],
        }
    }
    /// the fader × CH ON
    pub fn post(&self) -> f64 {
        if self.on { fader_gain(self.level_db) } else { 0.0 }
    }
    /// What each bus gets with nothing soloed.
    pub fn coefs(&self) -> [f64; NC] {
        self.coefs_with(false)
    }
    /// What each bus gets: [0, 1] master L / R off the left / right shares, [2 … 9] sub 1 … 8, [10 … 13] aux 1 … 4
    /// (off the mono sum). `any_solo`: some strip is soloed, so a strip that is not is muted on MASTER and SUB
    /// (solo in place); its AUX sends stay.
    pub fn coefs_with(&self, any_solo: bool) -> [f64; NC] {
        let f = self.post();
        let bus = if any_solo && !self.solo { 0.0 } else { f };
        let (gl, gr) = pan_law(self.pan);
        let mut c = [0.0; NC];
        c[0] = if self.m1 { gl * bus } else { 0.0 };
        c[1] = if self.m2 { gr * bus } else { 0.0 };
        for (k, on) in self.subs.iter().enumerate() {
            c[2 + k] = if *on { if k % 2 == 0 { gl * bus } else { gr * bus } } else { 0.0 };
        }
        for (j, a) in self.aux.iter().enumerate() {
            let at = if a.pre { if self.on { 1.0 } else { 0.0 } } else { f };
            c[AUX0 + j] = if a.on { aux_gain(a.level_db) * at } else { 0.0 };
        }
        c
    }
}

impl Default for Strip {
    fn default() -> Strip {
        Strip::new()
    }
}

/// Add one strip's block (left, right; the same for mono) into the buses (master 2, sub 8, aux 4) with per-sample
/// coefficients `c[i][k]` (sample i, coefficient k).
pub fn apply(l: &[f64], r: &[f64], c: &[[f64; NC]], buses: &mut [Vec<Vec<f64>>; 3]) {
    for (i, (x, y)) in l.iter().zip(r).enumerate() {
        let k = &c[i];
        buses[0][0][i] += x * k[0];
        buses[0][1][i] += y * k[1];
        for s in 0..SUBS {
            buses[1][s][i] += (if s % 2 == 0 { x } else { y }) * k[2 + s];
        }
        let m = (x + y) * 0.5;
        for a in 0..4 {
            buses[2][a][i] += m * k[AUX0 + a];
        }
    }
}

struct Rack {
    strips: Vec<Strip>,
    bus_peak: [Vec<f32>; 3],
    outs: [Option<Arc<MxlFlow>>; 3],
    error: String,
}

fn rack() -> &'static Mutex<Rack> {
    static S: OnceLock<Mutex<Rack>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(Rack { strips: (0..STRIPS).map(|_| Strip::new()).collect(), bus_peak: Default::default(), outs: Default::default(), error: String::new() }))
}

static REV: AtomicU64 = AtomicU64::new(0);

fn db(v: &[f32]) -> Vec<f64> {
    v.iter().map(|p| if *p > 1e-6 { (20.0 * p.log10() as f64 * 10.0).round() / 10.0 } else { -120.0 }).collect()
}

pub fn status() -> Value {
    let r = lock(rack());
    let channels: Vec<Value> = r
        .strips
        .iter()
        .enumerate()
        .map(|(k, s)| {
            let w = if stereo(k) { 2 } else { 1 };
            let mut d = db(&s.peak);
            d.resize(w, -120.0);
            json!({"ch": k + 1, "stereo": stereo(k), "flow": s.flow, "label": s.label, "level_db": s.level_db, "pan": s.pan, "on": s.on, "solo": s.solo,
                "m1": s.m1, "m2": s.m2, "subs": s.subs, "aux": s.aux.iter().map(|a| json!({"level_db": a.level_db, "pre": a.pre, "on": a.on})).collect::<Vec<_>>(),
                "dbfs": d})
        })
        .collect();
    let bus = |i: usize| {
        let mut d = db(&r.bus_peak[i]);
        d.resize(OUTS[i].2, -120.0);
        json!({"flow": OUTS[i].0, "dbfs": d})
    };
    json!({"channels": channels, "buses": {"master": bus(0), "sub": bus(1), "aux": bus(2)}, "error": r.error})
}

fn num(d: &Map<String, Value>, k: &str, r: [f64; 2]) -> Result<Option<f64>, String> {
    match d.get(k) {
        None => Ok(None),
        Some(v) => v.as_f64().map(|x| Some(x.clamp(r[0], r[1]))).ok_or_else(|| format!("{k} must be a number ({} … {})", r[0], r[1])),
    }
}

pub fn post(d: &Map<String, Value>) -> Result<Value, String> {
    let k = d.get("ch").and_then(Value::as_u64).filter(|n| (1..=STRIPS as u64).contains(n)).ok_or("ch must be 1 … 10")? as usize - 1;
    let flow = match d.get("flow") {
        None => None,
        Some(v) => {
            let v = v.as_str().ok_or("flow must be a flow id or \"\"")?.trim().to_string();
            if OUTS.iter().any(|o| o.0 == v) {
                return Err(format!("channel {} cannot take the rack's own output {v}", k + 1));
            }
            Some(v)
        }
    };
    if let Some(a) = d.get("aux") {
        let j = a.as_u64().filter(|n| (1..=4).contains(n)).ok_or("aux must be 1 … 4")? as usize - 1;
        let lvl = num(d, "level_db", AUX_RANGE)?;
        let mut r = lock(rack());
        let x = &mut r.strips[k].aux[j];
        if let Some(l) = lvl {
            x.level_db = l;
        }
        if let Some(p) = d.get("pre") {
            x.pre = wbs_pyshim::truthy(p);
        }
        if let Some(o) = d.get("on") {
            x.on = wbs_pyshim::truthy(o);
        }
    } else {
        let lvl = num(d, "level_db", FADER_RANGE)?;
        let pan = num(d, "pan", [-1.0, 1.0])?;
        let subs = match d.get("subs") {
            None => None,
            Some(v) => {
                let a = v.as_array().ok_or("subs must be [bool ×8]")?;
                let mut s = lock(rack()).strips[k].subs;
                for (i, b) in a.iter().take(SUBS).enumerate() {
                    s[i] = wbs_pyshim::truthy(b);
                }
                Some(s)
            }
        };
        let mut r = lock(rack());
        let s = &mut r.strips[k];
        if let Some(f) = flow {
            if s.flow != f {
                s.flow = f;
                s.label.clear();
                s.peak.clear();
                REV.fetch_add(1, Ordering::AcqRel);
            }
        }
        if let Some(l) = lvl {
            s.level_db = l;
        }
        if let Some(p) = pan {
            s.pan = p;
        }
        for (key, b) in [("on", &mut s.on), ("solo", &mut s.solo), ("m1", &mut s.m1), ("m2", &mut s.m2)] {
            if let Some(v) = d.get(key) {
                *b = wbs_pyshim::truthy(v);
            }
        }
        if let Some(x) = subs {
            s.subs = x;
        }
    }
    save();
    Ok(status())
}

// ── the worker ───────────────────────────────────────────────────────────────────────────────────────────────────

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
    fn take(&mut self, n: usize) -> Vec<Vec<f64>> {
        let Some(r) = &self.r else { return Vec::new() };
        let len = r.len().max(1);
        let c = r.read(self.cursor, n);
        self.cursor = (self.cursor + n) % len;
        c.into_iter().map(|ch| ch.into_iter().map(f64::from).collect()).collect()
    }
}

fn ensure_outs() -> [Arc<MxlFlow>; 3] {
    let mut r = lock(rack());
    std::array::from_fn(|i| {
        if let Some(f) = &r.outs[i] {
            return f.clone();
        }
        let (id, label, ch) = OUTS[i];
        let e = engine();
        let f = Arc::new(MxlFlow::new(&e.shm_base_dir(), &e.domain_id(), id, label, RATE, ch, RATE as usize * RING_S, 256, "rack"));
        wbs_mxl::register_flow(f.clone());
        wbs_log::info("faders", &format!("writing {id} ({ch} ch)"));
        r.outs[i] = Some(f.clone());
        f
    })
}

fn worker() {
    let mut rev = u64::MAX;
    let mut ins: Vec<In> = Vec::new();
    let mut tries = Instant::now() - Duration::from_secs(10);
    let mut quiet = Instant::now();
    let step = 1.0 - (-1.0 / (RAMP_S * RATE as f64)).exp();
    let outs = ensure_outs();
    loop {
        let now_rev = REV.load(Ordering::Acquire);
        if now_rev != rev {
            rev = now_rev;
            let want: Vec<String> = lock(rack()).strips.iter().map(|s| s.flow.clone()).collect();
            if ins.len() != want.len() {
                ins = want.iter().map(|s| In { src: s.clone(), r: None, cursor: 0 }).collect();
            }
            for (i, w) in ins.iter_mut().zip(&want) {
                if i.src != *w {
                    *i = In { src: w.clone(), r: None, cursor: 0 };
                }
            }
            tries = Instant::now() - Duration::from_secs(10);
            if want.iter().all(String::is_empty) {
                lock(rack()).error.clear();
            }
        }
        if ins.iter().any(|i| !i.src.is_empty() && i.r.is_none()) && tries.elapsed() >= Duration::from_secs(1) {
            tries = Instant::now();
            let mut why: Vec<String> = Vec::new();
            for (k, i) in ins.iter_mut().enumerate() {
                if i.src.is_empty() || i.r.is_some() {
                    continue;
                }
                match Reader::open(&i.src) {
                    Some(rd) if (1..=MAX_CHANNELS).contains(&rd.channels()) => {
                        if rd.rate() != RATE {
                            why.push(format!("CH {}: {} Hz (the rack runs at 48 kHz)", k + 1, rd.rate()));
                        }
                        i.cursor = rd.head().unwrap_or(0);
                        lock(rack()).strips[k].label = rd.label();
                        i.r = Some(rd);
                    }
                    Some(rd) => why.push(format!("CH {}: {} channels (1 … {MAX_CHANNELS})", k + 1, rd.channels())),
                    None => why.push(format!("CH {}: {} not found", k + 1, i.src)),
                }
            }
            lock(rack()).error = why.join("; ");
        } else if ins.iter().all(|i| i.src.is_empty() || i.r.is_some()) {
            let mut r = lock(rack());
            if !r.error.is_empty() && !r.error.contains("Hz") {
                r.error.clear();
            }
        }
        // the clock: the first input open, else the wall clock (silence)
        let n = match ins.iter().position(|i| i.r.is_some()) {
            Some(lead) => {
                quiet = Instant::now();
                ins[lead].avail()
            }
            None => {
                let n = (RATE as f64 * quiet.elapsed().as_secs_f64()) as usize;
                if n > 0 {
                    quiet = Instant::now();
                }
                n.min(MAX_BLOCK)
            }
        };
        if n == 0 {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        let blocks: Vec<Vec<Vec<f64>>> = ins
            .iter_mut()
            .map(|i| {
                if i.r.is_some() {
                    let a = i.avail().min(n);
                    let mut b = i.take(a);
                    for c in &mut b {
                        c.resize(n, 0.0);
                    }
                    b
                } else {
                    Vec::new()
                }
            })
            .collect();
        let mut buses: [Vec<Vec<f64>>; 3] = std::array::from_fn(|i| vec![vec![0.0; n]; OUTS[i].2]);
        {
            let mut r = lock(rack());
            let any_solo = r.strips.iter().any(|s| s.solo);
            for (k, blk) in blocks.iter().enumerate() {
                let s = &mut r.strips[k];
                let t = s.coefs_with(any_solo);
                // ramp every coefficient towards its target
                let mut c = vec![[0.0; NC]; n];
                let mut x = s.g;
                for row in c.iter_mut() {
                    for j in 0..NC {
                        x[j] += (t[j] - x[j]) * step;
                    }
                    *row = x;
                }
                s.g = x;
                if blk.is_empty() {
                    s.peak.clear();
                    continue;
                }
                let l = &blk[0];
                let rr = if stereo(k) && blk.len() > 1 { &blk[1] } else { &blk[0] };
                let f = s.post();
                let metered: Vec<Vec<f32>> = if stereo(k) { vec![l.iter().map(|v| (v * f) as f32).collect(), rr.iter().map(|v| (v * f) as f32).collect()] } else { vec![l.iter().map(|v| (v * f) as f32).collect()] };
                peaks(&metered, &mut s.peak);
                apply(l, rr, &c, &mut buses);
            }
            for (i, b) in buses.iter().enumerate() {
                let f: Vec<Vec<f32>> = b.iter().map(|c| c.iter().map(|v| *v as f32).collect()).collect();
                peaks(&f, &mut r.bus_peak[i]);
            }
        }
        for (f, b) in outs.iter().zip(&buses) {
            wbs_mxl::write_planar(f, b);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

// ── kept ─────────────────────────────────────────────────────────────────────────────────────────────────────────

fn file() -> PathBuf {
    wbs_log::log_path().with_file_name("faders.json")
}

fn save() {
    let v = {
        let r = lock(rack());
        json!({"channels": r.strips.iter().map(|s| json!({"flow": s.flow, "level_db": s.level_db, "pan": s.pan, "on": s.on, "solo": s.solo, "m1": s.m1, "m2": s.m2,
            "subs": s.subs, "aux": s.aux.iter().map(|a| json!({"level_db": a.level_db, "pre": a.pre, "on": a.on})).collect::<Vec<_>>()})).collect::<Vec<_>>()})
    };
    let f = file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Err(e) = std::fs::write(&f, serde_json::to_string_pretty(&v).unwrap_or_default()) {
        wbs_log::warn("faders", &format!("could not save {}: {e}", f.display()));
    }
}

fn restore() {
    let Ok(text) = std::fs::read_to_string(file()) else { return };
    let Ok(v) = serde_json::from_str::<Value>(&text) else { return };
    let mut r = lock(rack());
    load_into(&v, &mut r.strips);
}

/// A saved rack into the strips (older files: six subs, auxes without ON).
fn load_into(v: &Value, strips: &mut [Strip]) {
    let Some(chs) = v.get("channels").and_then(Value::as_array) else { return };
    let f = |v: &Value, k: &str, d: f64| v.get(k).and_then(Value::as_f64).unwrap_or(d);
    let b = |v: &Value, k: &str, d: bool| v.get(k).and_then(Value::as_bool).unwrap_or(d);
    for (k, x) in chs.iter().take(strips.len()).enumerate() {
        let s = &mut strips[k];
        s.flow = x.get("flow").and_then(Value::as_str).unwrap_or_default().to_string();
        s.level_db = f(x, "level_db", 0.0).clamp(FADER_RANGE[0], FADER_RANGE[1]);
        s.pan = f(x, "pan", 0.0).clamp(-1.0, 1.0);
        s.on = b(x, "on", true);
        s.solo = b(x, "solo", false);
        s.m1 = b(x, "m1", true);
        s.m2 = b(x, "m2", true);
        if let Some(a) = x.get("subs").and_then(Value::as_array) {
            // an older file has six: the rest stay off
            for (i, y) in a.iter().take(SUBS).enumerate() {
                s.subs[i] = y.as_bool().unwrap_or(false);
            }
        }
        if let Some(a) = x.get("aux").and_then(Value::as_array) {
            for (j, y) in a.iter().take(4).enumerate() {
                s.aux[j] = Aux { level_db: f(y, "level_db", AUX_RANGE[0]).clamp(AUX_RANGE[0], AUX_RANGE[1]), pre: b(y, "pre", false), on: b(y, "on", true) };
            }
        }
    }
}

static STARTED: OnceLock<()> = OnceLock::new();

/// The rack as it was saved, receiving again, its three transmitters on.
pub fn start() {
    if STARTED.set(()).is_err() {
        return;
    }
    restore();
    REV.fetch_add(1, Ordering::AcqRel);
    std::thread::Builder::new().name("faders".into()).spawn(worker).ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(s: &Strip, l: f64, r: f64) -> [Vec<Vec<f64>>; 3] {
        let mut buses: [Vec<Vec<f64>>; 3] = std::array::from_fn(|i| vec![vec![0.0; 1]; OUTS[i].2]);
        apply(&[l], &[r], &[s.coefs()], &mut buses);
        buses
    }

    #[test]
    fn the_pan_law() {
        let (l, r) = pan_law(0.0);
        assert!((20.0 * l.log10() + 3.0103).abs() < 1e-3 && (l - r).abs() < 1e-12, "−3 dB each at the centre");
        let (l, r) = pan_law(-1.0);
        assert!((l - 1.0).abs() < 1e-12 && r.abs() < 1e-12, "hard left");
        let (l, r) = pan_law(1.0);
        assert!(l.abs() < 1e-12 && (r - 1.0).abs() < 1e-12, "hard right");
        for p in [-0.7, -0.2, 0.3, 0.9] {
            let (l, r) = pan_law(p);
            assert!((l * l + r * r - 1.0).abs() < 1e-12, "constant power");
        }
        assert_eq!(fader_gain(-16.0), 0.0, "the fader's bottom is off");
        assert!((20.0 * fader_gain(99.0).log10() - 15.0).abs() < 1e-9, "no more than +15");
        // CH ON off: nothing anywhere post-fader
        let mut s = Strip::new();
        s.on = false;
        assert!(s.coefs()[..8].iter().all(|c| *c == 0.0));
    }

    #[test]
    fn sub_pairing() {
        let mut s = Strip::new();
        s.m1 = false;
        s.m2 = false;
        s.subs = [true, true, false, true, true, false, false, true];
        s.pan = -1.0; // hard left: only the odd subs
        let b = run(&s, 1.0, 1.0);
        assert_eq!(b[0][0][0] + b[0][1][0], 0.0, "not on the master");
        assert!((b[1][0][0] - 1.0).abs() < 1e-12, "SUB 1 = the left share");
        assert!(b[1][1][0].abs() < 1e-12, "SUB 2 = the right share (none)");
        assert!(b[1][3][0].abs() < 1e-12 && (b[1][4][0] - 1.0).abs() < 1e-12, "SUB 4 right (none), SUB 5 left");
        assert_eq!(b[1][2][0], 0.0, "SUB 3 not assigned");
        assert!(b[1][7][0].abs() < 1e-12, "SUB 8 = the right share (none)");
        assert_eq!(b[1].len(), 8, "eight subs");
        // a stereo strip at the centre: left into the odd, right into the even
        s.pan = 0.0;
        let b = run(&s, 1.0, 0.5);
        let c = std::f64::consts::FRAC_1_SQRT_2;
        assert!((b[1][0][0] - c).abs() < 1e-12 && (b[1][1][0] - 0.5 * c).abs() < 1e-12);
        // the master: M1 left, M2 right
        s.m1 = true;
        let b = run(&s, 1.0, 0.5);
        assert!((b[0][0][0] - c).abs() < 1e-12 && b[0][1][0] == 0.0, "M2 off: nothing on the right");
    }

    #[test]
    fn aux_pre_and_post() {
        let mut s = Strip::new();
        s.aux[0] = Aux { level_db: 0.0, pre: false, on: true };
        s.aux[1] = Aux { level_db: 0.0, pre: true, on: true };
        s.level_db = -6.0;
        let b = run(&s, 1.0, 0.0); // a stereo strip's mono sum: (1 + 0) / 2
        let f = fader_gain(-6.0);
        assert!((b[2][0][0] - 0.5 * f).abs() < 1e-12, "post: after the fader");
        assert!((b[2][1][0] - 0.5).abs() < 1e-12, "pre: before the fader");
        assert_eq!(b[2][2][0], 0.0, "AUX 3 at its bottom is off");
        s.level_db = FADER_RANGE[0];
        let b = run(&s, 1.0, 1.0);
        assert_eq!(b[2][0][0], 0.0, "post with the fader down");
        assert!((b[2][1][0] - 1.0).abs() < 1e-12, "pre still sends");
        s.aux[1].on = false;
        assert_eq!(run(&s, 1.0, 1.0)[2][1][0], 0.0, "an aux's ON off: silent");
        s.aux[1].on = true;
        s.on = false;
        assert_eq!(run(&s, 1.0, 1.0)[2][1][0], 0.0, "CH ON off mutes the pre send too");
    }

    #[test]
    fn solo_in_place() {
        let mut a = Strip::new();
        let mut b = Strip::new();
        a.aux[0] = Aux { level_db: 0.0, pre: false, on: true };
        b.aux[0] = Aux { level_db: 0.0, pre: false, on: true };
        b.subs[0] = true;
        let mix = |a: &Strip, b: &Strip| {
            let any = a.solo || b.solo;
            let mut buses: [Vec<Vec<f64>>; 3] = std::array::from_fn(|i| vec![vec![0.0; 1]; OUTS[i].2]);
            apply(&[1.0], &[1.0], &[a.coefs_with(any)], &mut buses);
            apply(&[0.5], &[0.5], &[b.coefs_with(any)], &mut buses);
            buses
        };
        let c = std::f64::consts::FRAC_1_SQRT_2;
        let both = mix(&a, &b);
        assert!((both[0][0][0] - 1.5 * c).abs() < 1e-12, "both on the master");
        a.solo = true;
        let s = mix(&a, &b);
        assert!((s[0][0][0] - c).abs() < 1e-12 && (s[0][1][0] - c).abs() < 1e-12, "only the soloed one on the master");
        assert_eq!(s[1][0][0], 0.0, "the other muted on its SUB too");
        assert!((s[2][0][0] - 1.5).abs() < 1e-12, "AUX untouched by solo");
        a.solo = false;
        let back = mix(&a, &b);
        assert!((back[0][0][0] - 1.5 * c).abs() < 1e-12 && (back[1][0][0] - 0.5 * c).abs() < 1e-12, "un-solo: both again");
    }

    #[test]
    fn older_files_load() {
        let v = serde_json::json!({"channels": [{"flow": "x", "subs": [true, false, false, false, false, true], "aux": [{"level_db": -6.0, "pre": true}]}]});
        let mut strips = vec![Strip::new(), Strip::new()];
        load_into(&v, &mut strips);
        assert_eq!(strips[0].subs, [true, false, false, false, false, true, false, false], "six subs padded with off");
        assert!(strips[0].aux[0].on && strips[0].aux[0].pre && strips[0].aux[0].level_db == -6.0, "an aux without ON is on");
        assert_eq!(strips[1].flow, "", "a strip the file does not have stays new");
    }

    #[test]
    fn the_defaults() {
        let s = Strip::new();
        assert!(s.on && !s.solo && s.m1 && s.m2 && s.subs.iter().all(|b| !b) && s.level_db == 0.0 && s.pan == 0.0);
        assert!(s.aux.iter().all(|a| a.level_db == -60.0 && !a.pre && a.on));
        assert!(stereo(8) && stereo(9) && !stereo(7));
    }
}
