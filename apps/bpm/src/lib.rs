// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! BPM: the tempo of any flow (MXL or receiver), measured over the last 5 seconds.
//!
//! Each watched flow is mixed to mono and turned into an onset envelope (three bands, the rise of
//! each band's log energy, 200 times a second). Twice a second the last 5 s of that envelope is
//! autocorrelated over 60 … 200 BPM; a gentle preference for 120 BPM picks between a tempo and its
//! double or half. The beat's phase comes from the same envelope, so a lamp can flash on the beat.
//! One reading a second is kept (two hours), so the scope can time things by the tempo of their own
//! moment.
//!
//! GET  /api/bpm                   every watch, its tempo now and its history (?since=<ms>)
//! POST /api/bpm {"flow": "<id>"}  watch a flow
//! POST /api/bpm {"stop": "<id>"}  stop watching it

pub mod plugin;
pub use plugin::plug;

use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use wbs_plugin::services;

/// The window the tempo is measured over.
pub const WINDOW_S: f64 = 5.0;
/// Onset envelope rate (frames a second).
const ENV_HZ: f64 = 200.0;
/// The tempo range searched.
const MIN_BPM: f64 = 60.0;
const MAX_BPM: f64 = 200.0;
/// Readings kept per flow (one a second: two hours).
const KEEP: usize = 7200;
/// The flow reader's tick.
const TICK: Duration = Duration::from_millis(100);

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

// ---------------------------------------------------------------------------
// The detector
// ---------------------------------------------------------------------------

/// One-pole filter state.
#[derive(Default, Clone, Copy)]
struct OnePole(f32);
impl OnePole {
    fn run(&mut self, x: f32, a: f32) -> f32 {
        self.0 += a * (x - self.0);
        self.0
    }
}

/// A tempo reading.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    /// Beats a minute.
    pub bpm: f64,
    /// 0 … 1: how clearly the window repeats at that tempo.
    pub confidence: f64,
    /// Seconds from the newest envelope frame back to the last beat.
    pub beat_ago_s: f64,
}

/// Mono audio in, tempo out.
pub struct Detector {
    sample_rate: u32,
    hop: usize,
    a_lo: f32,
    a_hi: f32,
    lo: OnePole,
    mid_lp: OnePole,
    acc: [f32; 3],
    n: usize,
    last: [f32; 3],
    env: VecDeque<f32>,
    /// Mean square of the window's audio (silence has no tempo).
    power: VecDeque<f32>,
}

impl Detector {
    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(8000) as f32;
        let a = |fc: f32| 1.0 - (-2.0 * std::f32::consts::PI * fc / sr).exp();
        Detector {
            sample_rate,
            hop: (sample_rate as f64 / ENV_HZ).round().max(1.0) as usize,
            a_lo: a(150.0),
            a_hi: a(2500.0),
            lo: OnePole::default(),
            mid_lp: OnePole::default(),
            acc: [0.0; 3],
            n: 0,
            last: [0.0; 3],
            env: VecDeque::new(),
            power: VecDeque::new(),
        }
    }

    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    fn cap(&self) -> usize {
        (WINDOW_S * ENV_HZ) as usize
    }

    /// Seconds of envelope held (up to the window).
    pub fn seconds_in(&self) -> f64 {
        self.env.len() as f64 / ENV_HZ
    }

    /// Push mono samples.
    pub fn push(&mut self, mono: &[f32]) {
        for &x in mono {
            let lo = self.lo.run(x, self.a_lo);
            let below_hi = self.mid_lp.run(x, self.a_hi);
            let (mid, hi) = (below_hi - lo, x - below_hi);
            self.acc[0] += lo * lo;
            self.acc[1] += mid * mid;
            self.acc[2] += hi * hi;
            self.n += 1;
            if self.n == self.hop {
                let mut flux = 0.0;
                let mut p = 0.0;
                for b in 0..3 {
                    let e = self.acc[b] / self.hop as f32;
                    p += e;
                    let l = (1.0 + 1000.0 * e).ln();
                    flux += (l - self.last[b]).max(0.0);
                    self.last[b] = l;
                    self.acc[b] = 0.0;
                }
                self.n = 0;
                self.env.push_back(flux);
                self.power.push_back(p);
                while self.env.len() > self.cap() {
                    self.env.pop_front();
                    self.power.pop_front();
                }
            }
        }
    }

    /// The tempo of the last 5 seconds, or None (not enough audio, silence, or nothing repeats).
    pub fn reading(&self) -> Option<Reading> {
        let n = self.env.len();
        if n < self.cap() * 3 / 5 {
            return None; // 3 s at least
        }
        let p = self.power.iter().sum::<f32>() / n as f32;
        if p < 1e-7 {
            return None; // below about −70 dBFS
        }
        let mean = self.env.iter().sum::<f32>() / n as f32;
        let e: Vec<f64> = self.env.iter().map(|&v| (v - mean) as f64).collect();
        let ac = |lag: usize| -> f64 { (lag..n).map(|i| e[i] * e[i - lag]).sum::<f64>() / (n - lag) as f64 };
        let zero = ac(0);
        if zero <= 0.0 {
            return None;
        }
        let lag_min = (60.0 * ENV_HZ / MAX_BPM).floor() as usize;
        let lag_max = (60.0 * ENV_HZ / MIN_BPM).ceil() as usize;
        let acs: Vec<f64> = (0..=lag_max * 2 + 1).map(|l| if l < n { ac(l) } else { 0.0 }).collect();
        let mut best = (0usize, f64::MIN);
        for lag in lag_min..=lag_max {
            let bpm = 60.0 * ENV_HZ / lag as f64;
            // a tempo is supported by its own period and its bar-halves; prefer the 120 BPM octave
            let score = acs[lag] + 0.5 * acs[(lag * 2).min(acs.len() - 1)];
            let prior = (-0.5 * ((bpm / 120.0).log2() / 0.6).powi(2)).exp();
            let s = score * prior;
            if s > best.1 {
                best = (lag, s);
            }
        }
        let lag = best.0;
        if lag == 0 || acs[lag] <= 0.0 {
            return None;
        }
        // parabolic peak between whole lags
        let (a, b, c) = (acs[lag - 1], acs[lag], acs[(lag + 1).min(acs.len() - 1)]);
        let d = a - 2.0 * b + c;
        let frac = if d.abs() > 1e-12 { (0.5 * (a - c) / d).clamp(-0.5, 0.5) } else { 0.0 };
        let period = lag as f64 + frac;
        let bpm = 60.0 * ENV_HZ / period;
        let confidence = (acs[lag] / zero).clamp(0.0, 1.0);
        // phase: the comb at that period that sums the most onset energy; its newest tooth is the last beat
        let pl = period.round().max(1.0) as usize;
        let mut ph = (0usize, f64::MIN);
        for off in 0..pl {
            let mut s = 0.0;
            let mut k = 0.0;
            loop {
                let back = (off as f64 + k * period).round() as usize;
                if back >= n {
                    break;
                }
                s += e[n - 1 - back];
                k += 1.0;
            }
            if s > ph.1 {
                ph = (off, s);
            }
        }
        Some(Reading { bpm, confidence, beat_ago_s: ph.0 as f64 / ENV_HZ })
    }
}

// ---------------------------------------------------------------------------
// The watches
// ---------------------------------------------------------------------------

struct Watch {
    flow: String,
    status: String,
    now: Option<(u64, Reading)>,
    history: VecDeque<(u64, f64, f64)>,
    stop: Arc<AtomicBool>,
}

fn state() -> &'static Mutex<Vec<Watch>> {
    static S: OnceLock<Mutex<Vec<Watch>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

fn lock() -> std::sync::MutexGuard<'static, Vec<Watch>> {
    state().lock().unwrap_or_else(|e| e.into_inner())
}

fn with(flow: &str, f: impl FnOnce(&mut Watch)) {
    if let Some(w) = lock().iter_mut().find(|w| w.flow == flow) {
        f(w);
    }
}

/// Everything, for GET /api/bpm (history newer than `since_ms`).
pub fn snapshot(since_ms: u64) -> Value {
    let watches: Vec<Value> = lock()
        .iter()
        .map(|w| {
            let now = w.now.map(|(at, r)| {
                json!({"at_ms": at, "bpm": (r.bpm * 10.0).round() / 10.0, "confidence": (r.confidence * 100.0).round() / 100.0,
                       "beat_ms": at.saturating_sub((r.beat_ago_s * 1000.0) as u64)})
            });
            let history: Vec<Value> = w
                .history
                .iter()
                .filter(|(at, ..)| *at > since_ms)
                .map(|(at, bpm, c)| json!([at, (bpm * 10.0).round() / 10.0, (c * 100.0).round() / 100.0]))
                .collect();
            json!({"flow": w.flow, "status": w.status, "now": now, "history": history})
        })
        .collect();
    json!({"window_s": WINDOW_S, "watches": watches, "now_ms": now_ms()})
}

/// Every tempo detector as a device (GET /api/plugins): one per watched flow, the flow it reads and its last tempo.
/// Cheap: the watches under the lock.
pub fn devices() -> Vec<wbs_plugin::Device> {
    devices_of(&lock())
}

fn devices_of(ws: &[Watch]) -> Vec<wbs_plugin::Device> {
    ws.iter()
        .map(|w| wbs_plugin::Device {
            id: w.flow.clone(),
            label: format!("BPM {}", w.flow),
            kind: "tempo-detector".into(),
            on: !w.stop.load(Ordering::Relaxed),
            writes: Vec::new(),
            reads: vec![w.flow.clone()],
            endpoints: vec![format!("/api/bpm#{}", w.flow)],
            extra: json!({"status": w.status, "bpm": w.now.map(|(_, r)| (r.bpm * 10.0).round() / 10.0)}),
        })
        .collect()
}

/// Stop watching a flow.
pub fn stop(flow: &str) -> bool {
    let mut s = lock();
    let before = s.len();
    s.retain(|w| {
        let hit = w.flow == flow;
        if hit {
            w.stop.store(true, Ordering::SeqCst);
        }
        !hit
    });
    s.len() != before
}

/// New audio of `flow_id` since `since` (receivers first, then MXL), as the /pcm route reads it.
fn pcm(flow_id: &str, since: i64) -> Option<wbs_common::PcmChunk> {
    services::receivers().pcm(flow_id, since, 9600).unwrap_or_else(|| services::mxl().flow_pcm(flow_id, since, 9600))
}

/// Planar little-endian Float32 (channel after channel), mixed to mono.
fn mono(c: &wbs_common::PcmChunk) -> Vec<f32> {
    let n = c.frames;
    let mut out = vec![0.0f32; n];
    if c.channels == 0 {
        return out;
    }
    for ch in 0..c.channels {
        if let Some(b) = c.payload.get(ch * n * 4..(ch + 1) * n * 4) {
            for (o, x) in out.iter_mut().zip(b.chunks_exact(4)) {
                *o += f32::from_le_bytes([x[0], x[1], x[2], x[3]]);
            }
        }
    }
    let g = 1.0 / c.channels as f32;
    out.iter_mut().for_each(|v| *v *= g);
    out
}

/// Watch a flow (watching it again is not an error).
pub fn watch(flow_id: &str) -> Result<String, String> {
    if lock().iter().any(|w| w.flow == flow_id) {
        return Ok(flow_id.to_string());
    }
    let first = pcm(flow_id, -1).ok_or_else(|| format!("no flow {flow_id}"))?;
    let stop_flag = Arc::new(AtomicBool::new(false));
    lock().push(Watch {
        flow: flow_id.to_string(),
        status: "listening".into(),
        now: None,
        history: VecDeque::new(),
        stop: stop_flag.clone(),
    });
    let flow = flow_id.to_string();
    std::thread::Builder::new()
        .name("wbs-bpm".into())
        .spawn(move || {
            let mut det = Detector::new(first.sample_rate);
            let mut cursor = first.cursor;
            let (mut last_read, mut last_kept, mut idle) = (0u64, 0u64, 0u32);
            while !stop_flag.load(Ordering::SeqCst) && !wbs_common::shutdown_flag().load(Ordering::SeqCst) {
                std::thread::sleep(TICK);
                let Some(c) = pcm(&flow, cursor) else {
                    with(&flow, |w| { w.status = "flow gone".into(); w.now = None; });
                    continue;
                };
                cursor = c.cursor;
                if c.frames == 0 {
                    idle += 1;
                    if idle == 30 {
                        with(&flow, |w| { w.status = "no audio".into(); w.now = None; });
                    }
                    continue;
                }
                idle = 0;
                if c.sample_rate != det.sample_rate() {
                    det = Detector::new(c.sample_rate);
                }
                det.push(&mono(&c));
                let t = now_ms();
                if t - last_read < 500 {
                    continue;
                }
                last_read = t;
                let r = det.reading();
                let keep = t - last_kept >= 1000;
                if keep {
                    last_kept = t;
                }
                with(&flow, |w| {
                    w.status = match r {
                        Some(_) => format!("{} ch {} Hz", c.channels, c.sample_rate),
                        None if det.seconds_in() < WINDOW_S * 0.6 => "filling".into(),
                        None => "no beat".into(),
                    };
                    w.now = r.map(|r| (t, r));
                    if let (true, Some(r)) = (keep, r) {
                        w.history.push_back((t, r.bpm, r.confidence));
                        while w.history.len() > KEEP {
                            w.history.pop_front();
                        }
                    }
                });
            }
        })
        .map_err(|e| e.to_string())?;
    wbs_log::info("bpm", &format!("watching {flow_id}"));
    Ok(flow_id.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A kick track at `bpm` for `secs`, with off-beat hats from 90 BPM up (below that, hats between
    /// the kicks are eighth notes at double the tempo, and the detector rightly hears the double).
    fn clicks(bpm: f64, secs: f64, sr: u32) -> Vec<f32> {
        let hats = if bpm >= 90.0 { 0.3 } else { 0.0 };
        let n = (secs * sr as f64) as usize;
        let beat = 60.0 / bpm * sr as f64;
        let mut seed = 1u32;
        (0..n)
            .map(|i| {
                let pos = (i as f64) % beat;
                let half = (i as f64 + beat / 2.0) % beat;
                let kick = if pos < 0.08 * sr as f64 { (-pos / (0.02 * sr as f64)).exp() * (2.0 * std::f64::consts::PI * 60.0 * pos / sr as f64).sin() } else { 0.0 };
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let noise = (seed >> 9) as f64 / (1u32 << 23) as f64 - 1.0;
                let hat = if half < 0.03 * sr as f64 { hats * (-half / (0.005 * sr as f64)).exp() * noise } else { 0.0 };
                (0.8 * kick + hat) as f32
            })
            .collect()
    }

    fn tempo(bpm: f64) -> Reading {
        let mut d = Detector::new(48000);
        for block in clicks(bpm, 8.0, 48000).chunks(480) {
            d.push(block);
        }
        d.reading().expect("a tempo")
    }

    #[test]
    fn devices_one_per_watched_flow() {
        let w = Watch { flow: "wbs-router-out-1".into(), status: "listening".into(), now: Some((1, Reading { bpm: 120.04, confidence: 0.9, beat_ago_s: 0.1 })),
                        history: VecDeque::new(), stop: Arc::new(AtomicBool::new(false)) };
        let d = devices_of(&[w]);
        assert_eq!((d[0].id.as_str(), d[0].kind.as_str(), d[0].reads[0].as_str()), ("wbs-router-out-1", "tempo-detector", "wbs-router-out-1"));
        assert!(d[0].on);
        assert_eq!(d[0].extra["bpm"], 120.0);
        assert_eq!(d[0].endpoints, ["/api/bpm#wbs-router-out-1"]);
    }

    #[test]
    fn finds_common_tempos() {
        for bpm in [72.0, 90.0, 120.0, 128.0, 140.0, 160.0] {
            let r = tempo(bpm);
            assert!((r.bpm - bpm).abs() < 1.5, "{bpm} read as {}", r.bpm);
            assert!(r.confidence > 0.2, "{bpm} confidence {}", r.confidence);
        }
    }

    #[test]
    fn silence_has_no_tempo() {
        let mut d = Detector::new(48000);
        d.push(&vec![0.0; 48000 * 6]);
        assert!(d.reading().is_none());
    }

    #[test]
    fn needs_three_seconds() {
        let mut d = Detector::new(48000);
        d.push(&clicks(120.0, 2.0, 48000));
        assert!(d.reading().is_none());
    }

    #[test]
    fn mono_mixes_planar() {
        let mut payload = Vec::new();
        for v in [1.0f32, 3.0, 3.0, 5.0] {
            payload.extend(v.to_le_bytes());
        }
        let c = wbs_common::PcmChunk { payload, cursor: 0, channels: 2, sample_rate: 48000, frames: 2 };
        assert_eq!(mono(&c), vec![2.0, 4.0]);
    }
}
