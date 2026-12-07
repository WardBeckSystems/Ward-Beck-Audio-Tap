// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! The STAGE (the XTM's MIX tab): a 3D set with sixteen positions on it, the M456 Dual Mixdown's job done as a
//! picture (user, 2026-12-06: "a STAGE that is a 3D SET that has a BUNCH OF POSITIONS ON IT … the 3d space is where
//! and how the mix is panned and how tall it is is how loud it is").
//!
//!   where a position stands   its pan: ACROSS the stage is left … right, DEPTH is front … back of the mix (upstage,
//!                             away from the viewer, is the FRONT speakers; downstage, at the viewer, the surrounds)
//!   how tall it stands        its level: −60 dB (off, flat on the floor) … +10 dB
//!
//! Every position is an MXL receiver (any flow, 1 … 64 channels, summed to mono at the position). Three M477 masters
//! (user, 2026-12-06: "needs 2 more M477") each make the same stage into their own mix and transmitter, wbs-stage-mix,
//! -2, -3, as wide as its FORMAT: 2.0 (L R), 4.0 (L R Ls Rs) or 5.1 (L R C LFE Ls Rs), at its MASTER LEVEL. The pan
//! keeps the power: a position's gains squared always add to one, wherever it stands. Gains move on a 10 ms ramp, so
//! a position dragged is never a click.
//!
//! GET  /api/stage   {positions: [{n, flow, label, x, y, level_db, on, dbfs}] ×16, masters: [{n, format, master_db,
//!                   channels, out_flow, out_label, out_dbfs}] ×3, error, level_range, formats}
//! POST /api/stage   {n: 1…16, flow?, x?: −1…1, y?: 0…1, level_db?, on?}   or   {master: 1…3, format?, master_db?}
//! Kept in stage.json beside the log.

mod plugin;
pub use plugin::plug;

use serde_json::{json, Map, Value};
use std::f64::consts::FRAC_PI_2;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use wbs_mxl::{engine, MxlFlow};
use wbs_rackio::{lock, peaks, Reader, MAX_BLOCK, MAX_CHANNELS, RING_S};

/// The positions on the set.
pub const POSITIONS: usize = 16;
pub const LEVEL_RANGE: [f64; 2] = [-60.0, 10.0];
pub const FORMATS: [&str; 3] = ["2.0", "4.0", "5.1"];
pub const MASTERS: usize = 3;
/// the masters' default formats: a stereo, a 5.1 and a quad mix of the one stage
const DEFAULT_FORMATS: [&str; MASTERS] = ["2.0", "5.1", "4.0"];

/// Master `m`'s transmitter (0-based): wbs-stage-mix, wbs-stage-mix-2, -3.
pub fn out_id(m: usize) -> String {
    if m == 0 { "wbs-stage-mix".into() } else { format!("wbs-stage-mix-{}", m + 1) }
}
pub fn out_label(m: usize) -> String {
    format!("M477 STAGE MASTER {}", m + 1)
}
const RATE: u32 = 48000;
/// the gain ramp, seconds
const RAMP_S: f64 = 0.01;

/// dB → gain; the level's bottom is off.
pub fn level_gain(db: f64) -> f64 {
    if db <= LEVEL_RANGE[0] { 0.0 } else { 10f64.powf(db.min(LEVEL_RANGE[1]) / 20.0) }
}

/// The mix's channels for a format.
pub fn channels_of(format: &str) -> usize {
    match format {
        "4.0" => 4,
        "5.1" => 6,
        _ => 2,
    }
}

/// Where a position stands → its gain on each of the format's channels; the squares add to one.
/// `x` across, −1 (left) … 1 (right); `y` depth, 0 (downstage: the surrounds) … 1 (upstage: the front).
pub fn pan(format: &str, x: f64, y: f64) -> Vec<f64> {
    let x = x.clamp(-1.0, 1.0);
    let y = y.clamp(0.0, 1.0);
    let u = (x + 1.0) / 2.0;
    let (l, r) = ((u * FRAC_PI_2).cos(), (u * FRAC_PI_2).sin());
    let (front, back) = ((y * FRAC_PI_2).sin(), (y * FRAC_PI_2).cos());
    match format {
        "4.0" => vec![l * front, r * front, l * back, r * back],
        "5.1" => {
            // the front across three speakers: L–C left of centre, C–R right of it
            let (fl, fc, fr) = if x < 0.0 {
                let t = (x + 1.0) * FRAC_PI_2;
                (t.cos(), t.sin(), 0.0)
            } else {
                let t = x * FRAC_PI_2;
                (0.0, t.cos(), t.sin())
            };
            vec![fl * front, fr * front, fc * front, 0.0, l * back, r * back]
        }
        _ => vec![l, r],
    }
}

/// Sixteen marks on the set: four on the riser upstage, six mid-stage, six downstage.
pub fn home(n: usize) -> (f64, f64) {
    const ROWS: [(f64, &[f64]); 3] = [
        (0.85, &[-0.6, -0.2, 0.2, 0.6]),
        (0.55, &[-0.75, -0.45, -0.15, 0.15, 0.45, 0.75]),
        (0.25, &[-0.75, -0.45, -0.15, 0.15, 0.45, 0.75]),
    ];
    let mut k = n;
    for (y, xs) in ROWS {
        if k < xs.len() {
            return (xs[k], y);
        }
        k -= xs.len();
    }
    (0.0, 0.5)
}

#[derive(Clone)]
struct Position {
    flow: String,
    label: String,
    x: f64,
    y: f64,
    level_db: f64,
    on: bool,
    peak: Vec<f32>,
    /// the gains now (ramping): per master, one per mix channel
    g: [Vec<f64>; MASTERS],
}

impl Position {
    fn new(n: usize) -> Position {
        let (x, y) = home(n);
        Position { flow: String::new(), label: String::new(), x, y, level_db: 0.0, on: true, peak: Vec::new(), g: Default::default() }
    }
    fn target(&self, format: &str) -> Vec<f64> {
        let k = if self.on { level_gain(self.level_db) } else { 0.0 };
        pan(format, self.x, self.y).into_iter().map(|g| g * k).collect()
    }
}

struct Master {
    format: String,
    master_db: f64,
    g: f64,
    peak: Vec<f32>,
    out: Option<Arc<MxlFlow>>,
}

struct Stage {
    positions: Vec<Position>,
    masters: [Master; MASTERS],
    error: String,
}

fn stage() -> &'static Mutex<Stage> {
    static S: OnceLock<Mutex<Stage>> = OnceLock::new();
    S.get_or_init(|| {
        Mutex::new(Stage {
            positions: (0..POSITIONS).map(Position::new).collect(),
            masters: std::array::from_fn(|m| Master { format: DEFAULT_FORMATS[m].into(), master_db: 0.0, g: 0.0, peak: Vec::new(), out: None }),
            error: String::new(),
        })
    })
}

/// bumped on a change of any receiver: the worker opens them again
static REV: AtomicU64 = AtomicU64::new(0);

fn db(v: &[f32]) -> Vec<f64> {
    v.iter().map(|p| if *p > 1e-6 { (20.0 * p.log10() as f64 * 10.0).round() / 10.0 } else { -120.0 }).collect()
}

pub fn status() -> Value {
    let s = lock(stage());
    let positions: Vec<Value> = s
        .positions
        .iter()
        .enumerate()
        .map(|(k, p)| json!({"n": k + 1, "flow": p.flow, "label": p.label, "x": p.x, "y": p.y, "level_db": p.level_db, "on": p.on, "dbfs": db(&p.peak)}))
        .collect();
    let masters: Vec<Value> = s
        .masters
        .iter()
        .enumerate()
        .map(|(m, x)| json!({"n": m + 1, "format": x.format, "master_db": x.master_db, "channels": channels_of(&x.format),
            "out_flow": out_id(m), "out_label": out_label(m), "out_dbfs": db(&x.peak)}))
        .collect();
    json!({"positions": positions, "masters": masters, "error": s.error, "level_range": LEVEL_RANGE, "formats": FORMATS})
}

fn num(d: &Map<String, Value>, k: &str, r: [f64; 2]) -> Result<Option<f64>, String> {
    match d.get(k) {
        None => Ok(None),
        Some(v) => v.as_f64().map(|x| Some(x.clamp(r[0], r[1]))).ok_or_else(|| format!("{k} must be a number ({} … {})", r[0], r[1])),
    }
}

pub fn post(d: &Map<String, Value>) -> Result<Value, String> {
    if let Some(n) = d.get("n") {
        let n = n.as_u64().filter(|n| (1..=POSITIONS as u64).contains(n)).ok_or(format!("n must be 1 … {POSITIONS}"))? as usize - 1;
        let flow = match d.get("flow") {
            None => None,
            Some(v) => {
                let v = v.as_str().ok_or("flow must be a flow id or \"\"")?.trim().to_string();
                if (0..MASTERS).any(|m| out_id(m) == v) {
                    return Err(format!("a position cannot take the stage's own mix {v}"));
                }
                Some(v)
            }
        };
        let mut s = lock(stage());
        let p = &mut s.positions[n];
        if let Some(f) = flow {
            if p.flow != f {
                p.flow = f;
                p.label.clear();
                p.peak.clear();
                REV.fetch_add(1, Ordering::AcqRel);
            }
        }
        if let Some(x) = num(d, "x", [-1.0, 1.0])? {
            p.x = x;
        }
        if let Some(y) = num(d, "y", [0.0, 1.0])? {
            p.y = y;
        }
        if let Some(l) = num(d, "level_db", LEVEL_RANGE)? {
            p.level_db = l;
        }
        if let Some(v) = d.get("on") {
            p.on = wbs_pyshim::truthy(v);
        }
    } else {
        let m = d.get("master").and_then(Value::as_u64).filter(|m| (1..=MASTERS as u64).contains(m)).ok_or(format!("n (1 … {POSITIONS}) or master (1 … {MASTERS}) is missing"))? as usize - 1;
        let mut s = lock(stage());
        let x = &mut s.masters[m];
        if let Some(f) = d.get("format") {
            let f = f.as_str().filter(|f| FORMATS.contains(f)).ok_or("format must be 2.0, 4.0 or 5.1")?;
            x.format = f.to_string();
        }
        if let Some(l) = num(d, "master_db", LEVEL_RANGE)? {
            x.master_db = l;
        }
    }
    save();
    Ok(status())
}

// ── the worker: one thread for the stage ─────────────────────────────────────────────────────────────────────────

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
    /// `n` samples, every channel summed to mono (the position is one point on the stage)
    fn take_mono(&mut self, n: usize) -> Vec<f64> {
        if self.r.is_none() {
            return Vec::new();
        }
        let a = self.avail().min(n);
        let Some(r) = &self.r else { return Vec::new() };
        let len = r.len().max(1);
        let c = r.read(self.cursor, a);
        self.cursor = (self.cursor + a) % len;
        let k = 1.0 / c.len().max(1) as f64;
        let mut m = vec![0.0; n];
        for ch in &c {
            for (o, v) in m.iter_mut().zip(ch) {
                *o += f64::from(*v) * k;
            }
        }
        m
    }
}

fn ensure_out(m: usize, ch: usize) -> Arc<MxlFlow> {
    let mut s = lock(stage());
    if let Some(f) = &s.masters[m].out {
        if f.channel_count == ch {
            return f.clone();
        }
        wbs_mxl::unregister_flow(&f.flow_id);
        f.close();
    }
    let e = engine();
    let (id, label) = (out_id(m), out_label(m));
    let f = Arc::new(MxlFlow::new(&e.shm_base_dir(), &e.domain_id(), &id, &label, RATE, ch, RATE as usize * RING_S, 256, "rack"));
    wbs_mxl::register_flow(f.clone());
    wbs_log::info("stage", &format!("writing {id} ({ch} ch)"));
    s.masters[m].out = Some(f.clone());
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
            let want: Vec<String> = lock(stage()).positions.iter().map(|p| p.flow.clone()).collect();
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
            let mut why = Vec::new();
            for (k, i) in ins.iter_mut().enumerate() {
                if i.src.is_empty() || i.r.is_some() {
                    continue;
                }
                match Reader::open(&i.src) {
                    Some(rd) if (1..=MAX_CHANNELS).contains(&rd.channels()) => {
                        if rd.rate() != RATE {
                            why.push(format!("POSITION {}: {} Hz (the stage runs at 48 kHz)", k + 1, rd.rate()));
                        }
                        i.cursor = rd.head().unwrap_or(0);
                        lock(stage()).positions[k].label = rd.label();
                        i.r = Some(rd);
                    }
                    Some(rd) => why.push(format!("POSITION {}: {} channels (1 … {MAX_CHANNELS})", k + 1, rd.channels())),
                    None => why.push(format!("POSITION {}: {} not found", k + 1, i.src)),
                }
            }
            lock(stage()).error = why.join("; ");
        }
        // the clock: the first position open, else the wall clock (silence)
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
        let formats: Vec<String> = lock(stage()).masters.iter().map(|x| x.format.clone()).collect();
        if n == 0 {
            if lock(stage()).masters.iter().any(|x| x.out.is_none()) {
                for (m, f) in formats.iter().enumerate() {
                    ensure_out(m, channels_of(f));
                }
            }
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        let blocks: Vec<Vec<f64>> = ins.iter_mut().map(|i| i.take_mono(n)).collect();
        let outs: Vec<Arc<MxlFlow>> = formats.iter().enumerate().map(|(m, f)| ensure_out(m, channels_of(f))).collect();
        let mut mixes: Vec<Vec<Vec<f64>>> = formats.iter().map(|f| vec![vec![0.0; n]; channels_of(f)]).collect();
        {
            let mut s = lock(stage());
            for (p, blk) in s.positions.iter_mut().zip(&blocks) {
                if blk.is_empty() {
                    p.peak.clear();
                    continue;
                }
                peaks(&[blk.iter().map(|v| *v as f32).collect::<Vec<f32>>()], &mut p.peak);
                for (m, (f, mix)) in formats.iter().zip(mixes.iter_mut()).enumerate() {
                    let t = p.target(f);
                    let g = &mut p.g[m];
                    g.resize(mix.len(), 0.0);
                    for (c, (bus, tg)) in mix.iter_mut().zip(&t).enumerate() {
                        let mut x = g[c];
                        if *tg == 0.0 && x < 1e-6 {
                            g[c] = 0.0;
                            continue;
                        }
                        for (o, v) in bus.iter_mut().zip(blk) {
                            x += (tg - x) * step;
                            *o += v * x;
                        }
                        g[c] = x;
                    }
                }
            }
            for (x, mix) in s.masters.iter_mut().zip(mixes.iter_mut()) {
                let t = level_gain(x.master_db);
                let mut g = x.g;
                for k in 0..n {
                    g += (t - g) * step;
                    for c in mix.iter_mut() {
                        c[k] *= g;
                    }
                }
                x.g = g;
                let f: Vec<Vec<f32>> = mix.iter().map(|c| c.iter().map(|v| *v as f32).collect()).collect();
                peaks(&f, &mut x.peak);
            }
        }
        for (out, mix) in outs.iter().zip(&mixes) {
            wbs_mxl::write_planar(out, mix);
        }
        std::thread::sleep(Duration::from_millis(2));
    }
}

// ── kept ─────────────────────────────────────────────────────────────────────────────────────────────────────────

fn file() -> PathBuf {
    wbs_log::log_path().with_file_name("stage.json")
}

fn save() {
    let v = {
        let s = lock(stage());
        json!({"masters": s.masters.iter().map(|x| json!({"format": x.format, "master_db": x.master_db})).collect::<Vec<_>>(),
            "positions": s.positions.iter().map(|p| json!({"flow": p.flow, "x": p.x, "y": p.y, "level_db": p.level_db, "on": p.on})).collect::<Vec<_>>()})
    };
    let f = file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Err(e) = std::fs::write(&f, serde_json::to_string_pretty(&v).unwrap_or_default()) {
        wbs_log::warn("stage", &format!("could not save {}: {e}", f.display()));
    }
}

fn restore() {
    let Ok(text) = std::fs::read_to_string(file()) else { return };
    let Ok(v) = serde_json::from_str::<Value>(&text) else { return };
    let mut s = lock(stage());
    let f = |v: &Value, k: &str, d: f64| v.get(k).and_then(Value::as_f64).unwrap_or(d);
    if let Some(ms) = v.get("masters").and_then(Value::as_array) {
        for (x, m) in s.masters.iter_mut().zip(ms) {
            if let Some(fmt) = m.get("format").and_then(Value::as_str).filter(|f| FORMATS.contains(f)) {
                x.format = fmt.to_string();
            }
            x.master_db = f(m, "master_db", 0.0).clamp(LEVEL_RANGE[0], LEVEL_RANGE[1]);
        }
    }
    if let Some(ps) = v.get("positions").and_then(Value::as_array) {
        for (k, x) in ps.iter().take(POSITIONS).enumerate() {
            let (hx, hy) = home(k);
            let p = &mut s.positions[k];
            p.flow = x.get("flow").and_then(Value::as_str).unwrap_or_default().to_string();
            p.x = f(x, "x", hx).clamp(-1.0, 1.0);
            p.y = f(x, "y", hy).clamp(0.0, 1.0);
            p.level_db = f(x, "level_db", 0.0).clamp(LEVEL_RANGE[0], LEVEL_RANGE[1]);
            p.on = x.get("on").and_then(Value::as_bool).unwrap_or(true);
        }
    }
}

static STARTED: OnceLock<()> = OnceLock::new();

/// The stage as it was saved, receiving again, its mix on.
pub fn start() {
    if STARTED.set(()).is_err() {
        return;
    }
    restore();
    REV.fetch_add(1, Ordering::AcqRel);
    std::thread::Builder::new().name("stage".into()).spawn(worker).ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn power(g: &[f64]) -> f64 {
        g.iter().map(|v| v * v).sum()
    }

    #[test]
    fn the_pan_keeps_the_power() {
        for f in FORMATS {
            for xi in -10..=10 {
                for yi in 0..=10 {
                    let g = pan(f, xi as f64 / 10.0, yi as f64 / 10.0);
                    assert_eq!(g.len(), channels_of(f));
                    assert!((power(&g) - 1.0).abs() < 1e-9, "{f} at {xi},{yi}: {}", power(&g));
                }
            }
        }
    }

    #[test]
    fn where_it_stands_is_where_it_sounds() {
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        let g = pan("2.0", -1.0, 0.5);
        assert!(near(g[0], 1.0) && near(g[1], 0.0), "hard left");
        let g = pan("2.0", 0.0, 0.0);
        assert!(near(g[0], g[1]), "centre is even");
        let g = pan("5.1", 0.0, 1.0);
        assert!(near(g[2], 1.0), "upstage centre is the centre speaker");
        assert_eq!(g[3], 0.0, "nothing to the LFE");
        let g = pan("5.1", 1.0, 0.0);
        assert!(near(g[5], 1.0), "downstage right is the right surround");
        let g = pan("4.0", -1.0, 1.0);
        assert!(near(g[0], 1.0), "upstage left is the left front");
    }

    #[test]
    fn how_tall_is_how_loud() {
        assert_eq!(level_gain(-60.0), 0.0, "flat on the floor is off");
        assert!((level_gain(0.0) - 1.0).abs() < 1e-12);
        assert!((20.0 * level_gain(99.0).log10() - 10.0).abs() < 1e-9, "no taller than +10");
        let mut p = Position::new(0);
        p.level_db = -6.0;
        let t = p.target("2.0");
        assert!((power(&t) - level_gain(-6.0).powi(2)).abs() < 1e-9);
        p.on = false;
        assert!(p.target("5.1").iter().all(|g| *g == 0.0));
    }

    #[test]
    fn three_masters_three_mixes() {
        assert_eq!(out_id(0), "wbs-stage-mix");
        assert_eq!(out_id(2), "wbs-stage-mix-3");
        let mut d = Map::new();
        d.insert("n".into(), json!(1));
        d.insert("flow".into(), json!("wbs-stage-mix-2"));
        assert!(post(&d).is_err(), "a position never takes the stage's own mix");
    }

    #[test]
    fn sixteen_marks() {
        let marks: Vec<(f64, f64)> = (0..POSITIONS).map(home).collect();
        assert!(marks.iter().all(|(x, y)| (-1.0..=1.0).contains(x) && (0.0..=1.0).contains(y)));
        for (i, a) in marks.iter().enumerate() {
            for b in &marks[i + 1..] {
                assert!(a != b, "every mark its own place");
            }
        }
    }
}
