// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! BPM: the tempo of any flow (MXL or receiver), measured over the last 5 s.
//!
//! - The crate mixes each watched flow to mono and makes an onset envelope: three bands, the rise of the log energy of
//!   each band, 200 times each second.
//! - Two times each second, it autocorrelates the last 5 s of the envelope over 60 … 200 BPM. A small preference for
//!   120 BPM selects between a tempo and its double or half.
//! - The beat phase comes from the same envelope, so a lamp can flash on the beat.
//! - It keeps one reading each second (two hours), so that the scope can time events by the tempo of that moment.
//!
//! ```text
//! GET  /api/bpm                   every watch, its tempo now and its history (?since=<ms>)
//! POST /api/bpm {"flow": "<id>"}  watch a flow
//! POST /api/bpm {"stop": "<id>"}  stop watching it
//! ```
//!
//! User request: a BPM module in the Tap (the tempo over 5 s and its history), shown in Logging.
//!
//! Files:
//! - lib.rs: the watches, their threads and the snapshot (this file).
//! - detector.rs: the tempo detector.
//! - plugin.rs: the host plugin and /api/bpm.

pub mod plugin;
pub use plugin::plug;

mod detector;
pub use detector::{Detector, Reading, WINDOW_S};

use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use wbs_plugin::services;

/// The number of readings kept for each flow (one each second: two hours). Why: the history must have a limit.
const KEEP: usize = 7200;
/// The time between two reads of the flow. Why: it keeps the CPU load of each watch low.
const TICK: Duration = Duration::from_millis(100);

/// Gives the Unix time in milliseconds. Why: the readings and the history carry this time.
fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Tells if `ms` milliseconds or more went by since `last` (no `last`: yes).
/// Why: the watch paces its reads with the monotonic clock; a step of the wall clock (NTP) must not stop or rush them.
fn due(last: Option<Instant>, now: Instant, ms: u64) -> bool {
    last.is_none_or(|l| now.saturating_duration_since(l) >= Duration::from_millis(ms))
}

/// One watched flow: its status, its last reading, its history (time, BPM, confidence) and its stop flag.
/// Why: the thread of the watch writes it; the routes read it.
struct Watch {
    flow: String,
    status: String,
    now: Option<(u64, Reading)>,
    history: VecDeque<(u64, f64, f64)>,
    stop: Arc<AtomicBool>,
}

/// Gives the list of watches. Why: one list for the whole Tap.
fn state() -> &'static Mutex<Vec<Watch>> {
    static S: OnceLock<Mutex<Vec<Watch>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

/// Locks the list of watches. Why: the watch threads and the routes share it.
fn lock() -> std::sync::MutexGuard<'static, Vec<Watch>> {
    state().lock().unwrap_or_else(|e| e.into_inner())
}

/// Runs `f` on the watch of `flow`, when it exists. Why: a watch thread updates only its own entry.
fn with(flow: &str, f: impl FnOnce(&mut Watch)) {
    if let Some(w) = lock().iter_mut().find(|w| w.flow == flow) {
        f(w);
    }
}

/// Gives GET /api/bpm: each watch with its tempo now and its history newer than `since_ms`.
/// Why: the BPM face and Logging poll it.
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

/// Gives each tempo detector as a device: one for each watched flow, with the flow that it reads and its last tempo.
///
/// Why: GET /api/plugins lists them. It only reads the watches under the lock, so it is fast.
pub fn devices() -> Vec<wbs_plugin::Device> {
    devices_of(&lock())
}

/// Makes the devices from a list of watches. Why: the unit test can give a fixed list.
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

/// Stops the watch of a flow. Gives false when the flow is not watched. Why: POST /api/bpm {"stop"} calls it.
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

/// Gives the new audio of `flow_id` since `since` (the receivers first, then MXL), as the /pcm route reads it.
/// Why: a watch reads any flow through the services, with no direct dependency on those plugins.
fn pcm(flow_id: &str, since: i64) -> Option<wbs_common::PcmChunk> {
    services::receivers().pcm(flow_id, since, 9600).unwrap_or_else(|| services::mxl().flow_pcm(flow_id, since, 9600))
}

/// Mixes planar little-endian Float32 (one channel after the other) to mono. Why: the detector takes mono audio.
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

/// Starts a watch of a flow on its own thread. A second watch of the same flow is not an error.
/// Why: POST /api/bpm {"flow"} calls it. An unknown flow gives `Err`.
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
            let (mut last_read, mut last_kept, mut idle) = (None::<Instant>, None::<Instant>, 0u32);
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
                // Pace with the monotonic clock; the wall clock is only the time stamp.
                let mono_now = Instant::now();
                if !due(last_read, mono_now, 500) {
                    continue;
                }
                last_read = Some(mono_now);
                let t = now_ms();
                let r = det.reading();
                let keep = due(last_kept, mono_now, 1000);
                if keep {
                    last_kept = Some(mono_now);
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

/// The unit tests of the devices and the mono mix.
#[cfg(test)]
mod tests {
    use super::*;

    /// Checks the pacing: due at first, not before the time, due after it, and no panic when `last` is after `now`.
    #[test]
    fn due_paces_without_panic() {
        let t0 = Instant::now();
        assert!(due(None, t0, 500));
        assert!(!due(Some(t0), t0 + Duration::from_millis(499), 500));
        assert!(due(Some(t0), t0 + Duration::from_millis(500), 500));
        let later = t0 + Duration::from_secs(10);
        assert!(!due(Some(later), t0, 500));
    }

    /// Checks that there is one device for each watched flow.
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

    /// Checks that `mono` mixes planar channels into one.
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
