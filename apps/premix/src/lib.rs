// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! The PRE-MIXERS rack (the XTM's MIX tab): two M457 Pre-Mixer modules and the M457A Pre-Mixer Master, after the
//! Ward-Beck modules (1975|8).
//!
//!   M457   a 4 × 2 pre-mixer: four inputs, each with its SENSITIVITY (a trim over 30 dB, here −15 … +15 dB) and its
//!          MIXER LEVEL (normally with 10 dB "in hand": −60 (off) … +10 dB), and two assign switches putting it on
//!          the A and / or B summing bus. The summing outputs of both buses are brought out (the module's pins
//!          14/R and 15/S), meant for another pre-mixer or the master.
//!   M457A  the master: two identical channels, A and B. Each takes the pre-mixers' summing bus (MIX) or an EXTERNAL
//!          600 Ω line (its SW10), then a MASTER LEVEL into the booster amplifier's output.
//!
//! Here every input is an MXL receiver (any flow, 1 … 64 channels) and every output an MXL transmitter: each M457's
//! bus A and bus B (wbs-premix-m457-a …) and the master's A and B (wbs-premix-master-a, -b). As every routing point
//! here it is N channels: a bus is as wide as the widest input on it, a narrower input on its first channels.
//! Gains move on a 10 ms ramp, so a knob turned is never a click.
//!
//! GET  /api/premix   {mixers: {M457, M457.2}: {id, inputs: [{flow, label, sens_db, level_db, a, b, dbfs}] ×4,
//!                    out_a, out_b, a_dbfs, b_dbfs, channels, error}, master: {a, b}: {source: mix|ext, ext, ext_label,
//!                    level_db, dbfs, out_flow, out_label}, sens_range, level_range}
//! POST /api/premix   {id: "M457"|"M457.2", input: 1…4, flow?, sens_db?, level_db?, a?, b?}
//!                    {id: "M457A", ch: "a"|"b", source?: "mix"|"ext", ext?, level_db?}
//! Kept in premix.json beside the log.

mod plugin;
pub use plugin::plug;

use serde_json::{json, Map, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use wbs_mxl::{engine, MxlFlow};
use wbs_rackio::{lock, peaks, Reader, MAX_BLOCK, MAX_CHANNELS, RING_S};

/// The two pre-mixers in the rack.
pub const MIXERS: [&str; 2] = ["M457", "M457.2"];
pub const SENS_RANGE: [f64; 2] = [-15.0, 15.0];
pub const LEVEL_RANGE: [f64; 2] = [-60.0, 10.0];
const RATE: u32 = 48000;
/// the gain ramp, seconds
const RAMP_S: f64 = 0.01;

/// dB → gain; the level's bottom is off.
pub fn level_gain(db: f64) -> f64 {
    if db <= LEVEL_RANGE[0] { 0.0 } else { 10f64.powf(db.min(LEVEL_RANGE[1]) / 20.0) }
}
pub fn sens_gain(db: f64) -> f64 {
    10f64.powf(db.clamp(SENS_RANGE[0], SENS_RANGE[1]) / 20.0)
}

/// A bus's width: the widest input on it, at least one channel.
pub fn width(chans: impl Iterator<Item = usize>) -> usize {
    chans.max().unwrap_or(1).clamp(1, MAX_CHANNELS)
}

/// Add `src` × `g` into `dst` (a narrower source on the first channels, a wider one cut to the bus).
pub fn add_into(dst: &mut [Vec<f64>], src: &[Vec<f64>], g: &[f64]) {
    for (d, s) in dst.iter_mut().zip(src) {
        for ((o, v), k) in d.iter_mut().zip(s).zip(g) {
            *o += v * k;
        }
    }
}

pub fn out_id(mixer: &str, bus: &str) -> String {
    format!("wbs-premix-{}-{bus}", mixer.to_ascii_lowercase().replace('.', "-"))
}
pub fn master_id(bus: &str) -> String {
    format!("wbs-premix-master-{bus}")
}
fn own_flows() -> Vec<String> {
    let mut v: Vec<String> = MIXERS.iter().flat_map(|m| [out_id(m, "a"), out_id(m, "b")]).collect();
    v.extend(["a", "b"].map(master_id));
    v
}

#[derive(Clone)]
struct Input {
    flow: String,
    label: String,
    sens_db: f64,
    level_db: f64,
    a: bool,
    b: bool,
    peak: Vec<f32>,
    /// the gains now (ramping): onto A, onto B
    g: [f64; 2],
}

impl Input {
    fn new() -> Input {
        Input { flow: String::new(), label: String::new(), sens_db: 0.0, level_db: 0.0, a: true, b: false, peak: Vec::new(), g: [0.0; 2] }
    }
    fn target(&self) -> [f64; 2] {
        let k = sens_gain(self.sens_db) * level_gain(self.level_db);
        [if self.a { k } else { 0.0 }, if self.b { k } else { 0.0 }]
    }
}

struct Mixer {
    inputs: [Input; 4],
    peak: [Vec<f32>; 2],
    channels: usize,
    error: String,
}

#[derive(Clone)]
struct Chan {
    ext_source: bool,
    ext: String,
    ext_label: String,
    level_db: f64,
    peak: Vec<f32>,
    g: f64,
}

struct Rack {
    mixers: [Mixer; 2],
    master: [Chan; 2],
    /// the six transmitters: M457 A, B, M457.2 A, B, MASTER A, B
    outs: [Option<Arc<MxlFlow>>; 6],
}

fn rack() -> &'static Mutex<Rack> {
    static S: OnceLock<Mutex<Rack>> = OnceLock::new();
    S.get_or_init(|| {
        let mixer = || Mixer { inputs: std::array::from_fn(|_| Input::new()), peak: Default::default(), channels: 1, error: String::new() };
        let chan = || Chan { ext_source: false, ext: String::new(), ext_label: String::new(), level_db: 0.0, peak: Vec::new(), g: 0.0 };
        Mutex::new(Rack { mixers: [mixer(), mixer()], master: [chan(), chan()], outs: Default::default() })
    })
}

/// bumped on a change of any receiver: the worker opens them again
static REV: AtomicU64 = AtomicU64::new(0);

fn db(v: &[f32]) -> Vec<f64> {
    v.iter().map(|p| if *p > 1e-6 { (20.0 * p.log10() as f64 * 10.0).round() / 10.0 } else { -120.0 }).collect()
}

pub fn status() -> Value {
    let r = lock(rack());
    let mixers: Map<String, Value> = MIXERS
        .iter()
        .zip(&r.mixers)
        .map(|(id, m)| {
            let inputs: Vec<Value> = m
                .inputs
                .iter()
                .map(|i| json!({"flow": i.flow, "label": i.label, "sens_db": i.sens_db, "level_db": i.level_db, "a": i.a, "b": i.b, "dbfs": db(&i.peak)}))
                .collect();
            (id.to_string(), json!({"id": id, "inputs": inputs, "out_a": out_id(id, "a"), "out_b": out_id(id, "b"),
                "a_dbfs": db(&m.peak[0]), "b_dbfs": db(&m.peak[1]), "channels": m.channels, "error": m.error}))
        })
        .collect();
    let chan = |k: usize, bus: &str| {
        let c = &r.master[k];
        json!({"source": if c.ext_source { "ext" } else { "mix" }, "ext": c.ext, "ext_label": c.ext_label, "level_db": c.level_db,
            "dbfs": db(&c.peak), "out_flow": master_id(bus), "out_label": format!("M457A MASTER {}", bus.to_uppercase())})
    };
    json!({"mixers": mixers, "master": {"a": chan(0, "a"), "b": chan(1, "b")}, "sens_range": SENS_RANGE, "level_range": LEVEL_RANGE})
}

fn num(d: &Map<String, Value>, k: &str, r: [f64; 2]) -> Result<Option<f64>, String> {
    match d.get(k) {
        None => Ok(None),
        Some(v) => v.as_f64().map(|x| Some(x.clamp(r[0], r[1]))).ok_or_else(|| format!("{k} must be a number ({} … {})", r[0], r[1])),
    }
}

pub fn post(d: &Map<String, Value>) -> Result<Value, String> {
    let id = d.get("id").and_then(Value::as_str).ok_or("id is missing (M457, M457.2, M457A)")?;
    let own = own_flows();
    let flow_of = |k: &str| -> Result<Option<String>, String> {
        let Some(v) = d.get(k) else { return Ok(None) };
        let v = v.as_str().ok_or(format!("{k} must be a flow id or \"\""))?.trim().to_string();
        if own.contains(&v) {
            return Err(format!("{id} cannot take the rack's own output {v}"));
        }
        Ok(Some(v))
    };
    if id == "M457A" {
        let k = match d.get("ch").and_then(Value::as_str) { Some("a") => 0, Some("b") => 1, _ => return Err("ch must be a or b".into()) };
        let ext = flow_of("ext")?;
        let mut r = lock(rack());
        let c = &mut r.master[k];
        if let Some(s) = d.get("source") {
            c.ext_source = match s.as_str() { Some("mix") => false, Some("ext") => true, _ => return Err("source must be mix or ext".into()) };
        }
        if let Some(e) = ext {
            if c.ext != e {
                c.ext = e;
                c.ext_label.clear();
                REV.fetch_add(1, Ordering::AcqRel);
            }
        }
        if let Some(l) = num(d, "level_db", LEVEL_RANGE)? {
            c.level_db = l;
        }
    } else {
        let m = MIXERS.iter().position(|x| *x == id).ok_or_else(|| format!("no pre-mixer '{id}' (M457, M457.2, M457A)"))?;
        let n = d.get("input").and_then(Value::as_u64).filter(|n| (1..=4).contains(n)).ok_or("input must be 1 … 4")? as usize - 1;
        let flow = flow_of("flow")?;
        let mut r = lock(rack());
        let i = &mut r.mixers[m].inputs[n];
        if let Some(f) = flow {
            if i.flow != f {
                i.flow = f;
                i.label.clear();
                i.peak.clear();
                REV.fetch_add(1, Ordering::AcqRel);
            }
        }
        if let Some(s) = num(d, "sens_db", SENS_RANGE)? {
            i.sens_db = s;
        }
        if let Some(l) = num(d, "level_db", LEVEL_RANGE)? {
            i.level_db = l;
        }
        for (k, b) in [("a", &mut i.a), ("b", &mut i.b)] {
            if let Some(v) = d.get(k) {
                *b = wbs_pyshim::truthy(v);
            }
        }
    }
    save();
    Ok(status())
}

// ── the worker: one thread for the rack ──────────────────────────────────────────────────────────────────────────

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
    fn channels(&self) -> Option<usize> {
        self.r.as_ref().map(|r| r.channels())
    }
}

/// The receivers the rack wants: 8 inputs (M457 1-4, M457.2 1-4), then the master's two EXTERNALs.
fn wanted() -> Vec<String> {
    let r = lock(rack());
    r.mixers.iter().flat_map(|m| m.inputs.iter().map(|i| i.flow.clone())).chain(r.master.iter().map(|c| c.ext.clone())).collect()
}

fn ensure_out(slot: usize, ch: usize) -> Arc<MxlFlow> {
    let mut r = lock(rack());
    if let Some(f) = &r.outs[slot] {
        if f.channel_count == ch {
            return f.clone();
        }
        wbs_mxl::unregister_flow(&f.flow_id);
        f.close();
    }
    let (id, label) = match slot {
        0..=3 => {
            let (m, b) = (MIXERS[slot / 2], ["a", "b"][slot % 2]);
            (out_id(m, b), format!("{m} {}", b.to_uppercase()))
        }
        _ => {
            let b = ["a", "b"][slot - 4];
            (master_id(b), format!("M457A MASTER {}", b.to_uppercase()))
        }
    };
    let e = engine();
    let f = Arc::new(MxlFlow::new(&e.shm_base_dir(), &e.domain_id(), &id, &label, RATE, ch, RATE as usize * RING_S, 256, "rack"));
    wbs_mxl::register_flow(f.clone());
    wbs_log::info("premix", &format!("writing {id} ({ch} ch)"));
    r.outs[slot] = Some(f.clone());
    f
}

fn worker() {
    let mut rev = u64::MAX;
    let mut ins: Vec<In> = Vec::new();
    let mut tries = Instant::now() - Duration::from_secs(10);
    let mut quiet = Instant::now();
    let step = 1.0 - (-1.0 / (RAMP_S * RATE as f64)).exp();
    loop {
        let now_rev = REV.load(Ordering::Acquire);
        if now_rev != rev {
            rev = now_rev;
            let want = wanted();
            if ins.len() != want.len() {
                ins = want.iter().map(|s| In { src: s.clone(), r: None, cursor: 0 }).collect();
            }
            for (i, w) in ins.iter_mut().zip(&want) {
                if i.src != *w {
                    *i = In { src: w.clone(), r: None, cursor: 0 };
                }
            }
            tries = Instant::now() - Duration::from_secs(10);
        }
        if ins.iter().any(|i| !i.src.is_empty() && i.r.is_none()) && tries.elapsed() >= Duration::from_secs(1) {
            tries = Instant::now();
            let mut why: [Vec<String>; 3] = Default::default();
            for (k, i) in ins.iter_mut().enumerate() {
                if i.src.is_empty() || i.r.is_some() {
                    continue;
                }
                let name = if k < 8 { format!("INPUT {}", k % 4 + 1) } else { format!("EXTERNAL {}", ["A", "B"][k - 8]) };
                match Reader::open(&i.src) {
                    Some(rd) if (1..=MAX_CHANNELS).contains(&rd.channels()) => {
                        if rd.rate() != RATE {
                            why[(k / 4).min(2)].push(format!("{name}: {} Hz (the rack runs at 48 kHz)", rd.rate()));
                        }
                        i.cursor = rd.head().unwrap_or(0);
                        let label = rd.label();
                        let mut r = lock(rack());
                        if k < 8 { r.mixers[k / 4].inputs[k % 4].label = label } else { r.master[k - 8].ext_label = label }
                        drop(r);
                        i.r = Some(rd);
                    }
                    Some(rd) => why[(k / 4).min(2)].push(format!("{name}: {} channels (1 … {MAX_CHANNELS})", rd.channels())),
                    None => why[(k / 4).min(2)].push(format!("{name}: {} not found", i.src)),
                }
            }
            let mut r = lock(rack());
            for m in 0..2 {
                r.mixers[m].error = why[m].join("; ");
            }
            if !why[2].is_empty() {
                let e = why[2].join("; ");
                r.mixers[1].error = if r.mixers[1].error.is_empty() { e } else { format!("{}; {e}", r.mixers[1].error) };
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
            if lock(rack()).outs.iter().all(Option::is_none) {
                for s in 0..6 {
                    ensure_out(s, 1);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        let blocks: Vec<Vec<Vec<f64>>> = ins.iter_mut().map(|i| if i.r.is_some() { let a = i.avail().min(n); let mut b = i.take(a); for c in &mut b { c.resize(n, 0.0); } b } else { Vec::new() }).collect();
        let widths: Vec<Option<usize>> = ins.iter().map(In::channels).collect();
        // the buses' widths
        let (bus_w, master_w) = {
            let r = lock(rack());
            let bw: Vec<usize> = (0..4)
                .map(|s| {
                    let (m, b) = (s / 2, s % 2);
                    width((0..4).filter(|&k| { let i = &r.mixers[m].inputs[k]; if b == 0 { i.a } else { i.b } }).filter_map(|k| widths[m * 4 + k]))
                })
                .collect();
            let mw: Vec<usize> = (0..2).map(|b| if r.master[b].ext_source { widths[8 + b].unwrap_or(1) } else { bw[b].max(bw[2 + b]) }).collect();
            (bw, mw)
        };
        let outs: Vec<Arc<MxlFlow>> = (0..6).map(|s| ensure_out(s, if s < 4 { bus_w[s] } else { master_w[s - 4] })).collect();
        let mut buses: Vec<Vec<Vec<f64>>> = (0..6).map(|s| vec![vec![0.0; n]; if s < 4 { bus_w[s] } else { master_w[s - 4] }]).collect();
        {
            let mut r = lock(rack());
            for m in 0..2 {
                r.mixers[m].channels = bus_w[m * 2].max(bus_w[m * 2 + 1]);
                for k in 0..4 {
                    let blk = &blocks[m * 4 + k];
                    let inp = &mut r.mixers[m].inputs[k];
                    if blk.is_empty() {
                        inp.peak.clear();
                        continue;
                    }
                    let sens = sens_gain(inp.sens_db);
                    let pre: Vec<Vec<f32>> = blk.iter().map(|c| c.iter().map(|v| (v * sens) as f32).collect()).collect();
                    peaks(&pre, &mut inp.peak);
                    let t = inp.target();
                    for b in 0..2 {
                        let mut g = Vec::with_capacity(n);
                        let mut x = inp.g[b];
                        for _ in 0..n {
                            x += (t[b] - x) * step;
                            g.push(x);
                        }
                        inp.g[b] = x;
                        if t[b] > 0.0 || x > 1e-6 {
                            add_into(&mut buses[m * 2 + b], blk, &g);
                        }
                    }
                }
            }
            for b in 0..2 {
                let src: Vec<Vec<f64>> = if r.master[b].ext_source {
                    blocks[8 + b].clone()
                } else {
                    let mut s = vec![vec![0.0; n]; master_w[b]];
                    let ones = vec![1.0; n];
                    add_into(&mut s, &buses[b], &ones);
                    add_into(&mut s, &buses[2 + b], &ones);
                    s
                };
                let c = &mut r.master[b];
                let t = level_gain(c.level_db);
                let mut g = Vec::with_capacity(n);
                let mut x = c.g;
                for _ in 0..n {
                    x += (t - x) * step;
                    g.push(x);
                }
                c.g = x;
                add_into(&mut buses[4 + b], &src, &g);
            }
            for s in 0..4 {
                let f: Vec<Vec<f32>> = buses[s].iter().map(|c| c.iter().map(|v| *v as f32).collect()).collect();
                peaks(&f, &mut r.mixers[s / 2].peak[s % 2]);
            }
            for b in 0..2 {
                let f: Vec<Vec<f32>> = buses[4 + b].iter().map(|c| c.iter().map(|v| *v as f32).collect()).collect();
                peaks(&f, &mut r.master[b].peak);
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
    wbs_log::log_path().with_file_name("premix.json")
}

fn save() {
    let v = {
        let r = lock(rack());
        let mixers: Map<String, Value> = MIXERS
            .iter()
            .zip(&r.mixers)
            .map(|(id, m)| (id.to_string(), json!({"inputs": m.inputs.iter().map(|i| json!({"flow": i.flow, "sens_db": i.sens_db, "level_db": i.level_db, "a": i.a, "b": i.b})).collect::<Vec<_>>()})))
            .collect();
        let chan = |c: &Chan| json!({"source": if c.ext_source { "ext" } else { "mix" }, "ext": c.ext, "level_db": c.level_db});
        json!({"mixers": mixers, "master": {"a": chan(&r.master[0]), "b": chan(&r.master[1])}})
    };
    let f = file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Err(e) = std::fs::write(&f, serde_json::to_string_pretty(&v).unwrap_or_default()) {
        wbs_log::warn("premix", &format!("could not save {}: {e}", f.display()));
    }
}

fn restore() {
    let Ok(text) = std::fs::read_to_string(file()) else { return };
    let Ok(v) = serde_json::from_str::<Value>(&text) else { return };
    let mut r = lock(rack());
    let f = |v: &Value, k: &str, d: f64| v.get(k).and_then(Value::as_f64).unwrap_or(d);
    for (m, id) in MIXERS.iter().enumerate() {
        let Some(ins) = v.pointer(&format!("/mixers/{id}/inputs")).and_then(Value::as_array) else { continue };
        for (k, x) in ins.iter().take(4).enumerate() {
            let i = &mut r.mixers[m].inputs[k];
            i.flow = x.get("flow").and_then(Value::as_str).unwrap_or_default().to_string();
            i.sens_db = f(x, "sens_db", 0.0).clamp(SENS_RANGE[0], SENS_RANGE[1]);
            i.level_db = f(x, "level_db", 0.0).clamp(LEVEL_RANGE[0], LEVEL_RANGE[1]);
            i.a = x.get("a").and_then(Value::as_bool).unwrap_or(true);
            i.b = x.get("b").and_then(Value::as_bool).unwrap_or(false);
        }
    }
    for (b, k) in ["a", "b"].iter().enumerate() {
        let Some(x) = v.pointer(&format!("/master/{k}")) else { continue };
        let c = &mut r.master[b];
        c.ext_source = x.get("source").and_then(Value::as_str) == Some("ext");
        c.ext = x.get("ext").and_then(Value::as_str).unwrap_or_default().to_string();
        c.level_db = f(x, "level_db", 0.0).clamp(LEVEL_RANGE[0], LEVEL_RANGE[1]);
    }
}

static STARTED: OnceLock<()> = OnceLock::new();

/// The rack as it was saved, receiving again, its six transmitters on.
pub fn start() {
    if STARTED.set(()).is_err() {
        return;
    }
    restore();
    REV.fetch_add(1, Ordering::AcqRel);
    std::thread::Builder::new().name("premix".into()).spawn(worker).ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gain_law() {
        assert_eq!(level_gain(-60.0), 0.0, "the bottom is off");
        assert!((level_gain(0.0) - 1.0).abs() < 1e-12);
        assert!((20.0 * level_gain(10.0).log10() - 10.0).abs() < 1e-9, "10 dB in hand");
        assert!((20.0 * level_gain(99.0).log10() - 10.0).abs() < 1e-9, "no more than +10");
        assert!((20.0 * sens_gain(-15.0).log10() + 15.0).abs() < 1e-9);
        assert!((20.0 * sens_gain(40.0).log10() - 15.0).abs() < 1e-9, "the trim's 30 dB");
        let mut i = Input::new();
        i.sens_db = 6.0;
        i.level_db = -6.0;
        i.b = true;
        let t = i.target();
        assert!((t[0] - 1.0).abs() < 1e-9 && (t[1] - 1.0).abs() < 1e-9, "on both buses at unity");
        i.a = false;
        assert_eq!(i.target()[0], 0.0);
    }

    #[test]
    fn channel_widening() {
        assert_eq!(width(std::iter::empty()), 1, "a bus with nothing on it is mono");
        assert_eq!(width([2, 6, 1].into_iter()), 6, "as wide as the widest (5.1)");
        // a stereo input on a 5.1 bus: its first two channels
        let mut bus = vec![vec![0.0; 3]; 6];
        add_into(&mut bus, &[vec![1.0; 3], vec![0.5; 3]], &[1.0, 1.0, 0.5]);
        assert_eq!(bus[0], vec![1.0, 1.0, 0.5]);
        assert_eq!(bus[1], vec![0.5, 0.5, 0.25]);
        assert!(bus[2..].iter().all(|c| c.iter().all(|v| *v == 0.0)));
        // a wider input on a narrower bus is cut to the bus
        let mut mono = vec![vec![0.0; 1]];
        add_into(&mut mono, &[vec![1.0], vec![1.0]], &[1.0]);
        assert_eq!(mono, vec![vec![1.0]]);
    }

    #[test]
    fn the_flows() {
        assert_eq!(out_id("M457.2", "a"), "wbs-premix-m457-2-a");
        assert_eq!(master_id("b"), "wbs-premix-master-b");
        assert_eq!(own_flows().len(), 6);
    }
}
