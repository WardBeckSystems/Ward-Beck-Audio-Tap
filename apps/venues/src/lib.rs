// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! ARENA, STADIUM, STUDIO and GATHERING (the XTM's MIX tab; user, 2026-12-06: "like stage I would like arena",
//! "and stadium", "and studio", "GATHERING … a meeting room"): four more places to mix in, each like the STAGE (apps/stage): sixteen positions, each an MXL
//! receiver summed to mono; where a position stands is its pan, how tall it stands its level (−60 dB, off, flat on
//! the floor … +10 dB). What the floor means is the place's own (pan.rs):
//!
//!   ARENA     in the round, the listener at the centre: the angle is the direction all round the speakers, the
//!             distance from the centre how much it is only there (at the centre spot: every speaker)
//!   STADIUM   an oval bowl panned as the ARENA, and late by how far away it stands (sound crossing the field)
//!   STUDIO    the live room through the glass: across is left … right on the front speakers, depth how much of
//!             the room (room.rs) is heard with it
//!   STUDIO AUDIENCE  a television studio: the hosts on the set on the fronts, the audience on risers behind
//!             turning toward the surrounds and into the room the higher it sits
//!   GATHERING a meeting room: three presenters at the table on the fronts, the audience in rows behind turning
//!             toward the surrounds and into the room (room.rs) the further back it sits
//!
//! Each place one M477 MASTER: FORMAT 2.0 / 4.0 / 5.1 and MASTER LEVEL, its mix wbs-<place>-mix with its own AES67
//! transmitter. Gains move on a 10 ms ramp and a stadium's delay glides, so a position dragged is never a click.
//!
//! GET  /api/arena | /api/stadium | /api/studio | /api/gathering | /api/audience  {venue, positions: [{n, flow, label, x, y, level_db, on, dbfs,
//!                  delay_ms}] ×16, master: {format, master_db, channels, out_flow, out_label, out_dbfs}, error,
//!                  level_range, formats, y_range}
//! POST the same    {n: 1…16, flow?, x?, y?, level_db?, on?}   or   {master: 1, format?, master_db?}
//! Kept in venues.json beside the log.

mod pan;
mod plugin;
mod room;
pub use pan::{channels_of, delay_s, direction, room_send, Venue, VENUES};
pub use plugin::plug;

use serde_json::{json, Map, Value};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use wbs_mxl::{engine, MxlFlow};
use wbs_rackio::{lock, peaks, Reader, MAX_BLOCK, MAX_CHANNELS, RING_S};

pub const POSITIONS: usize = 16;
pub const LEVEL_RANGE: [f64; 2] = [-60.0, 10.0];
pub const FORMATS: [&str; 3] = ["2.0", "4.0", "5.1"];
const RATE: u32 = 48000;
const RAMP_S: f64 = 0.01;
/// how fast a stadium position's lateness follows it, seconds
const GLIDE_S: f64 = 0.15;
/// the longest a stadium hears late: the far end of the bowl and some
const DELAY_MAX: usize = (RATE as usize) / 4;

pub fn out_id(v: Venue) -> String {
    format!("wbs-{}-mix", v.key())
}
pub fn out_label(v: Venue) -> String {
    format!("M477 {} MASTER", v.name())
}

pub fn level_gain(db: f64) -> f64 {
    if db <= LEVEL_RANGE[0] { 0.0 } else { 10f64.powf(db.min(LEVEL_RANGE[1]) / 20.0) }
}

/// Sixteen marks in each place.
pub fn home(v: Venue, n: usize) -> (f64, f64) {
    let ring = |n: usize, count: usize, r: f64, turn: f64| {
        let a = (n as f64 / count as f64 + turn) * std::f64::consts::TAU;
        (r * a.sin(), r * a.cos())
    };
    match v {
        // a ring of six round the centre, ten round the rail
        Venue::Arena => if n < 6 { ring(n, 6, 0.4, 0.0) } else { ring(n - 6, 10, 0.8, 0.05) },
        // four in the middle of the field, six out on it, six in the stands' front rows
        Venue::Stadium => if n < 4 { ring(n, 4, 0.25, 0.125) } else if n < 10 { ring(n - 4, 6, 0.55, 0.0) } else { ring(n - 10, 6, 0.88, 1.0 / 12.0) },
        // the band in the live room: six close to the mics, six mid-room, four at the back wall
        Venue::Studio => {
            const ROWS: [(f64, &[f64]); 3] = [
                (0.2, &[-0.75, -0.45, -0.15, 0.15, 0.45, 0.75]),
                (0.5, &[-0.75, -0.45, -0.15, 0.15, 0.45, 0.75]),
                (0.82, &[-0.6, -0.2, 0.2, 0.6]),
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
        // four on the set, the audience on three tiers of risers, four a tier
        Venue::Audience => {
            const ROWS: [(f64, &[f64]); 4] = [
                (0.12, &[-0.45, -0.15, 0.15, 0.45]),
                (0.5, &[-0.6, -0.2, 0.2, 0.6]),
                (0.7, &[-0.6, -0.2, 0.2, 0.6]),
                (0.9, &[-0.6, -0.2, 0.2, 0.6]),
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
        // the three presenters at the table, the audience in rows of five, four, four
        Venue::Gathering => {
            const ROWS: [(f64, &[f64]); 4] = [
                (0.06, &[-0.4, 0.0, 0.4]),
                (0.42, &[-0.8, -0.4, 0.0, 0.4, 0.8]),
                (0.64, &[-0.6, -0.2, 0.2, 0.6]),
                (0.86, &[-0.6, -0.2, 0.2, 0.6]),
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
    }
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
    /// gains now (ramping), one per mix channel; the room send now
    g: Vec<f64>,
    room: f64,
    /// the stadium: the last DELAY_MAX samples heard, and how late now (samples, gliding)
    line: Vec<f64>,
    w: usize,
    late: f64,
}

impl Position {
    fn new(v: Venue, n: usize) -> Position {
        let (x, y) = home(v, n);
        Position { flow: String::new(), label: String::new(), x, y, level_db: 0.0, on: true, peak: Vec::new(), g: Vec::new(), room: 0.0, line: Vec::new(), w: 0, late: 0.0 }
    }
    fn gain(&self) -> f64 {
        if self.on { level_gain(self.level_db) } else { 0.0 }
    }
}

struct Master {
    format: String,
    master_db: f64,
    g: f64,
    peak: Vec<f32>,
    out: Option<Arc<MxlFlow>>,
}

struct Place {
    positions: Vec<Position>,
    master: Master,
    error: String,
}

fn idx(v: Venue) -> usize {
    VENUES.iter().position(|x| *x == v).unwrap_or(0)
}

fn place(v: Venue) -> &'static Mutex<Place> {
    static P: OnceLock<[Mutex<Place>; 5]> = OnceLock::new();
    &P.get_or_init(|| {
        VENUES.map(|v| {
            Mutex::new(Place {
                positions: (0..POSITIONS).map(|n| Position::new(v, n)).collect(),
                master: Master { format: if v.is_room() { "2.0".into() } else { "5.1".into() }, master_db: 0.0, g: 0.0, peak: Vec::new(), out: None },
                error: String::new(),
            })
        })
    })[idx(v)]
}

/// bumped on a change of any receiver in a place: its worker opens them again
static REV: [AtomicU64; 5] = [const { AtomicU64::new(0) }; 5];

fn db(v: &[f32]) -> Vec<f64> {
    v.iter().map(|p| if *p > 1e-6 { (20.0 * p.log10() as f64 * 10.0).round() / 10.0 } else { -120.0 }).collect()
}

pub fn status(v: Venue) -> Value {
    let s = lock(place(v));
    let positions: Vec<Value> = s
        .positions
        .iter()
        .enumerate()
        .map(|(k, p)| json!({"n": k + 1, "flow": p.flow, "label": p.label, "x": p.x, "y": p.y, "level_db": p.level_db, "on": p.on,
            "dbfs": db(&p.peak), "delay_ms": (delay_s(v, p.x, p.y) * 10_000.0).round() / 10.0}))
        .collect();
    let m = &s.master;
    json!({
        "venue": v.key(), "positions": positions,
        "master": {"format": m.format, "master_db": m.master_db, "channels": channels_of(&m.format), "out_flow": out_id(v), "out_label": out_label(v), "out_dbfs": db(&m.peak)},
        "error": s.error, "level_range": LEVEL_RANGE, "formats": FORMATS, "y_range": v.y_range(),
    })
}

fn num(d: &Map<String, Value>, k: &str, r: [f64; 2]) -> Result<Option<f64>, String> {
    match d.get(k) {
        None => Ok(None),
        Some(v) => v.as_f64().map(|x| Some(x.clamp(r[0], r[1]))).ok_or_else(|| format!("{k} must be a number ({} … {})", r[0], r[1])),
    }
}

pub fn post(v: Venue, d: &Map<String, Value>) -> Result<Value, String> {
    if let Some(n) = d.get("n") {
        let n = n.as_u64().filter(|n| (1..=POSITIONS as u64).contains(n)).ok_or(format!("n must be 1 … {POSITIONS}"))? as usize - 1;
        let flow = match d.get("flow") {
            None => None,
            Some(f) => {
                let f = f.as_str().ok_or("flow must be a flow id or \"\"")?.trim().to_string();
                if VENUES.iter().any(|x| out_id(*x) == f) || f.starts_with("wbs-stage-mix") {
                    return Err(format!("a position cannot take a place's own mix {f}"));
                }
                Some(f)
            }
        };
        let mut s = lock(place(v));
        let p = &mut s.positions[n];
        if let Some(f) = flow {
            if p.flow != f {
                p.flow = f;
                p.label.clear();
                p.peak.clear();
                REV[idx(v)].fetch_add(1, Ordering::AcqRel);
            }
        }
        let (mut x, mut y) = (p.x, p.y);
        if let Some(a) = num(d, "x", [-1.0, 1.0])? {
            x = a;
        }
        if let Some(b) = num(d, "y", v.y_range())? {
            y = b;
        }
        (p.x, p.y) = v.clamp(x, y);
        if let Some(l) = num(d, "level_db", LEVEL_RANGE)? {
            p.level_db = l;
        }
        if let Some(o) = d.get("on") {
            p.on = wbs_pyshim::truthy(o);
        }
    } else {
        d.get("master").and_then(Value::as_u64).filter(|m| *m == 1).ok_or(format!("n (1 … {POSITIONS}) or master (1) is missing"))?;
        let mut s = lock(place(v));
        if let Some(f) = d.get("format") {
            let f = f.as_str().filter(|f| FORMATS.contains(f)).ok_or("format must be 2.0, 4.0 or 5.1")?;
            s.master.format = f.to_string();
        }
        if let Some(l) = num(d, "master_db", LEVEL_RANGE)? {
            s.master.master_db = l;
        }
    }
    save();
    Ok(status(v))
}

// ── the workers: one thread a place ──────────────────────────────────────────────────────────────────────────────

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

fn ensure_out(v: Venue, ch: usize) -> Arc<MxlFlow> {
    let mut s = lock(place(v));
    if let Some(f) = &s.master.out {
        if f.channel_count == ch {
            return f.clone();
        }
        wbs_mxl::unregister_flow(&f.flow_id);
        f.close();
    }
    let e = engine();
    let (id, label) = (out_id(v), out_label(v));
    let f = Arc::new(MxlFlow::new(&e.shm_base_dir(), &e.domain_id(), &id, &label, RATE, ch, RATE as usize * RING_S, 256, "rack"));
    wbs_mxl::register_flow(f.clone());
    wbs_log::info("venues", &format!("writing {id} ({ch} ch)"));
    s.master.out = Some(f.clone());
    f
}

/// One block of a position, late by its glide (the stadium): written into its line, read back `late` samples ago.
fn delayed(p: &mut Position, blk: &[f64], target: f64, glide: f64) -> Vec<f64> {
    if p.line.len() != DELAY_MAX {
        p.line = vec![0.0; DELAY_MAX];
        p.w = 0;
        p.late = target;
    }
    let n = DELAY_MAX;
    blk.iter()
        .map(|x| {
            p.line[p.w] = *x;
            p.late += (target - p.late) * glide;
            let t = p.late.clamp(0.0, (n - 2) as f64);
            let (i, f) = (t.floor() as usize, t.fract());
            let a = p.line[(p.w + n - i) % n];
            let b = p.line[(p.w + n - i - 1) % n];
            p.w = (p.w + 1) % n;
            a + (b - a) * f
        })
        .collect()
}

fn worker(v: Venue) {
    let rev = &REV[idx(v)];
    let mut seen = u64::MAX;
    let mut ins: Vec<In> = Vec::new();
    let mut tries = Instant::now() - Duration::from_secs(10);
    let mut quiet = Instant::now();
    let step = 1.0 - (-1.0 / (RAMP_S * RATE as f64)).exp();
    let glide = 1.0 - (-1.0 / (GLIDE_S * RATE as f64)).exp();
    let mut room = room::Room::default();
    loop {
        let now_rev = rev.load(Ordering::Acquire);
        if now_rev != seen {
            seen = now_rev;
            let want: Vec<String> = lock(place(v)).positions.iter().map(|p| p.flow.clone()).collect();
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
                            why.push(format!("POSITION {}: {} Hz (the {} runs at 48 kHz)", k + 1, rd.rate(), v.name()));
                        }
                        i.cursor = rd.head().unwrap_or(0);
                        lock(place(v)).positions[k].label = rd.label();
                        i.r = Some(rd);
                    }
                    Some(rd) => why.push(format!("POSITION {}: {} channels (1 … {MAX_CHANNELS})", k + 1, rd.channels())),
                    None => why.push(format!("POSITION {}: {} not found", k + 1, i.src)),
                }
            }
            lock(place(v)).error = why.join("; ");
        }
        // the clock: the first position open, else the wall clock (silence; the room and the stadium still ring out)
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
        let format = lock(place(v)).master.format.clone();
        let ch = channels_of(&format);
        let out = ensure_out(v, ch);
        if n == 0 {
            std::thread::sleep(Duration::from_millis(5));
            continue;
        }
        let blocks: Vec<Vec<f64>> = ins.iter_mut().map(|i| i.take_mono(n)).collect();
        let mut mix = vec![vec![0.0; n]; ch];
        let mut send = vec![0.0; n];
        {
            let mut s = lock(place(v));
            for (p, blk) in s.positions.iter_mut().zip(&blocks) {
                if blk.is_empty() {
                    p.peak.clear();
                }
                let k = p.gain();
                let target: Vec<f64> = pan::pan(v, &format, p.x, p.y).into_iter().map(|g| g * k).collect();
                let rs = pan::room_send(v, p.y) * k;
                // a stadium position still rings out of its line after its source has gone quiet
                let silent = blk.is_empty() && (v != Venue::Stadium || p.line.is_empty());
                if silent {
                    continue;
                }
                let x0: Vec<f64> = if blk.is_empty() { vec![0.0; n] } else { blk.clone() };
                if !blk.is_empty() {
                    peaks(&[blk.iter().map(|x| *x as f32).collect::<Vec<f32>>()], &mut p.peak);
                }
                let src = if v == Venue::Stadium { delayed(p, &x0, delay_s(v, p.x, p.y) * RATE as f64, glide) } else { x0 };
                p.g.resize(ch, 0.0);
                for (c, (bus, tg)) in mix.iter_mut().zip(&target).enumerate() {
                    let mut x = p.g[c];
                    if *tg == 0.0 && x < 1e-6 {
                        p.g[c] = 0.0;
                        continue;
                    }
                    for (o, s) in bus.iter_mut().zip(&src) {
                        x += (tg - x) * step;
                        *o += s * x;
                    }
                    p.g[c] = x;
                }
                if v.is_room() {
                    let mut x = p.room;
                    for (o, s) in send.iter_mut().zip(&src) {
                        x += (rs - x) * step;
                        *o += s * x;
                    }
                    p.room = x;
                }
            }
            if v.is_room() {
                // the room all round: the fronts half, the surrounds whole (2.0: both sides whole)
                let (wl, wr) = room.run(&send);
                let put = |c: usize, w: &[f64], k: f64, mix: &mut Vec<Vec<f64>>| {
                    if let Some(bus) = mix.get_mut(c) {
                        bus.iter_mut().zip(w).for_each(|(o, x)| *o += x * k);
                    }
                };
                match ch {
                    2 => { put(0, &wl, 1.0, &mut mix); put(1, &wr, 1.0, &mut mix); }
                    4 => { put(0, &wl, 0.5, &mut mix); put(1, &wr, 0.5, &mut mix); put(2, &wl, 1.0, &mut mix); put(3, &wr, 1.0, &mut mix); }
                    _ => { put(0, &wl, 0.5, &mut mix); put(1, &wr, 0.5, &mut mix); put(4, &wl, 1.0, &mut mix); put(5, &wr, 1.0, &mut mix); }
                }
            }
            let t = level_gain(s.master.master_db);
            let mut g = s.master.g;
            for k in 0..n {
                g += (t - g) * step;
                for c in mix.iter_mut() {
                    c[k] *= g;
                }
            }
            s.master.g = g;
            let f: Vec<Vec<f32>> = mix.iter().map(|c| c.iter().map(|x| *x as f32).collect()).collect();
            peaks(&f, &mut s.master.peak);
        }
        wbs_mxl::write_planar(&out, &mix);
        std::thread::sleep(Duration::from_millis(2));
    }
}

// ── kept ─────────────────────────────────────────────────────────────────────────────────────────────────────────

fn file() -> PathBuf {
    wbs_log::log_path().with_file_name("venues.json")
}

fn save() {
    let mut all = Map::new();
    for v in VENUES {
        let s = lock(place(v));
        all.insert(v.key().into(), json!({
            "master": {"format": s.master.format, "master_db": s.master.master_db},
            "positions": s.positions.iter().map(|p| json!({"flow": p.flow, "x": p.x, "y": p.y, "level_db": p.level_db, "on": p.on})).collect::<Vec<_>>(),
        }));
    }
    let f = file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Err(e) = std::fs::write(&f, serde_json::to_string_pretty(&Value::Object(all)).unwrap_or_default()) {
        wbs_log::warn("venues", &format!("could not save {}: {e}", f.display()));
    }
}

fn restore() {
    let Ok(text) = std::fs::read_to_string(file()) else { return };
    let Ok(all) = serde_json::from_str::<Value>(&text) else { return };
    let f = |v: &Value, k: &str, d: f64| v.get(k).and_then(Value::as_f64).unwrap_or(d);
    for v in VENUES {
        let Some(x) = all.get(v.key()) else { continue };
        let mut s = lock(place(v));
        if let Some(m) = x.get("master") {
            if let Some(fmt) = m.get("format").and_then(Value::as_str).filter(|f| FORMATS.contains(f)) {
                s.master.format = fmt.to_string();
            }
            s.master.master_db = f(m, "master_db", 0.0).clamp(LEVEL_RANGE[0], LEVEL_RANGE[1]);
        }
        if let Some(ps) = x.get("positions").and_then(Value::as_array) {
            for (k, q) in ps.iter().take(POSITIONS).enumerate() {
                let (hx, hy) = home(v, k);
                let p = &mut s.positions[k];
                p.flow = q.get("flow").and_then(Value::as_str).unwrap_or_default().to_string();
                (p.x, p.y) = v.clamp(f(q, "x", hx), f(q, "y", hy));
                p.level_db = f(q, "level_db", 0.0).clamp(LEVEL_RANGE[0], LEVEL_RANGE[1]);
                p.on = q.get("on").and_then(Value::as_bool).unwrap_or(true);
            }
        }
    }
}

static STARTED: OnceLock<()> = OnceLock::new();

/// The places as they were saved, receiving again, their mixes on.
pub fn start() {
    if STARTED.set(()).is_err() {
        return;
    }
    restore();
    for v in VENUES {
        REV[idx(v)].fetch_add(1, Ordering::AcqRel);
        std::thread::Builder::new().name(format!("venue-{}", v.key())).spawn(move || worker(v)).ok();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sixteen_marks_each_place() {
        for v in VENUES {
            let marks: Vec<(f64, f64)> = (0..POSITIONS).map(|n| home(v, n)).collect();
            for (i, a) in marks.iter().enumerate() {
                assert_eq!(v.clamp(a.0, a.1), *a, "{v:?} mark {i} stands in the place");
                for b in &marks[i + 1..] {
                    assert!((a.0 - b.0).hypot(a.1 - b.1) > 0.05, "{v:?}: every mark its own place");
                }
            }
        }
    }

    #[test]
    fn own_mixes_refused() {
        let mut d = Map::new();
        d.insert("n".into(), json!(1));
        d.insert("flow".into(), json!("wbs-arena-mix"));
        assert!(post(Venue::Studio, &d).is_err());
        assert_eq!(out_id(Venue::Stadium), "wbs-stadium-mix");
    }

    #[test]
    fn the_line_is_late() {
        let mut p = Position::new(Venue::Stadium, 0);
        let mut x = vec![0.0; 2000];
        x[0] = 1.0;
        let y = delayed(&mut p, &x, 480.0, 1.0);
        assert!((y[480] - 1.0).abs() < 1e-9 && y[..480].iter().all(|v| *v == 0.0));
    }
}
