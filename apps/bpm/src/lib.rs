// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! BPM: the tempo of any flow (MXL (Media eXchange Layer) or receiver), measured over the last 5 s.
//!
//! - The crate mixes each watched flow to mono and makes an onset envelope: three bands, the rise of the log energy of
//!   each band, 200 times each second.
//! - Two times each second, it autocorrelates the last 5 s of the envelope over 60 … 200 BPM. A small preference for
//!   120 BPM selects between a tempo and its double or half.
//! - The beat phase comes from the same envelope, so a lamp can flash on the beat.
//! - It keeps one reading each second (two hours), so that the scope can time events by the tempo of that moment.
//!
//! ```text
//! GET  /api/bpm                   every watch, its tempo now and its history (?since=<milliseconds>)
//! POST /api/bpm {"flow": "<id>"}  watch a flow
//! POST /api/bpm {"stop": "<id>"}  stop watching it
//! ```
//!
//! User request: a BPM module in the Tap (the tempo over 5 s and its history), shown in Logging.
//!
//! Files:
//! - lib.rs: the watches, their threads and the snapshot (this file).
//! - The tempo detector is utils/music-analysis/src/detector.rs: the tempo of a finished file uses it too.
//! - plugin.rs: the host plugin and /api/bpm.

pub mod plugin;
pub use plugin::plug;

pub use wbs_music_analysis::detector::{Detector, Reading, WINDOW_SECONDS};

use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use wbs_plugin::services;

/// The number of readings kept for each flow (one each second: two hours). Why: the history must have a limit.
const KEEP: usize = 7200;
/// The time between two reads of the flow. Why: it keeps the CPU (Central Processing Unit) load of each watch low.
const TICK: Duration = Duration::from_millis(100);

/// Gives the Unix time in milliseconds. Why: the readings and the history carry this time.
fn now_milliseconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|since_epoch| since_epoch.as_millis() as u64).unwrap_or(0)
}

/// Tells if `ms` milliseconds or more went by since `last` (no `last`: yes).
/// Why: the watch paces its reads with the monotonic clock; a step of the wall clock (NTP (Network Time Protocol)) must not stop or rush them.
fn due(last: Option<Instant>, now: Instant, milliseconds: u64) -> bool {
    last.is_none_or(|last_time| now.saturating_duration_since(last_time) >= Duration::from_millis(milliseconds))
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
    static WATCHES: OnceLock<Mutex<Vec<Watch>>> = OnceLock::new();
    WATCHES.get_or_init(Default::default)
}

/// Locks the list of watches. Why: the watch threads and the routes share it.
fn lock() -> std::sync::MutexGuard<'static, Vec<Watch>> {
    state().lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Runs `f` on the watch of `flow`, when it exists. Why: a watch thread updates only its own entry.
fn with(flow: &str, update: impl FnOnce(&mut Watch)) {
    if let Some(watch) = lock().iter_mut().find(|watch| watch.flow == flow) {
        update(watch);
    }
}

/// Gives GET /api/bpm: each watch with its tempo now and its history newer than `since_ms`.
/// Why: the BPM face and Logging poll it.
pub fn snapshot(since_milliseconds: u64) -> Value {
    let watches: Vec<Value> = lock()
        .iter()
        .map(|watch| {
            let now = watch.now.map(|(at, reading)| {
                json!({"at_ms": at, "bpm": (reading.bpm * 10.0).round() / 10.0, "confidence": (reading.confidence * 100.0).round() / 100.0,
                       "beat_ms": at.saturating_sub((reading.beat_ago_seconds * 1000.0) as u64)})
            });
            let history: Vec<Value> = watch
                .history
                .iter()
                .filter(|(at, ..)| *at > since_milliseconds)
                .map(|(at, bpm, confidence)| json!([at, (bpm * 10.0).round() / 10.0, (confidence * 100.0).round() / 100.0]))
                .collect();
            json!({"flow": watch.flow, "status": watch.status, "now": now, "history": history})
        })
        .collect();
    json!({"window_s": WINDOW_SECONDS, "watches": watches, "now_ms": now_milliseconds()})
}

/// Gives each tempo detector as a device: one for each watched flow, with the flow that it reads and its last tempo.
///
/// Why: GET /api/plugins lists them. It only reads the watches under the lock, so it is fast.
pub fn devices() -> Vec<wbs_plugin::Device> {
    devices_of(&lock())
}

/// Makes the devices from a list of watches. Why: the unit test can give a fixed list.
fn devices_of(watches: &[Watch]) -> Vec<wbs_plugin::Device> {
    watches.iter()
        .map(|watch| wbs_plugin::Device {
            id: watch.flow.clone(),
            label: format!("BPM {}", watch.flow),
            kind: "tempo-detector".into(),
            on: !watch.stop.load(Ordering::Relaxed),
            writes: Vec::new(),
            reads: vec![watch.flow.clone()],
            endpoints: vec![format!("/api/bpm#{}", watch.flow)],
            extra: json!({"status": watch.status, "bpm": watch.now.map(|(_, reading)| (reading.bpm * 10.0).round() / 10.0)}),
        })
        .collect()
}

/// Stops the watch of a flow. Gives false when the flow is not watched. Why: POST /api/bpm {"stop"} calls it.
pub fn stop(flow: &str) -> bool {
    let mut watches = lock();
    let before = watches.len();
    watches.retain(|watch| {
        let hit = watch.flow == flow;
        if hit {
            watch.stop.store(true, Ordering::SeqCst);
        }
        !hit
    });
    watches.len() != before
}

/// Gives the new audio of `flow_id` since `since` (the receivers first, then MXL), as the /pcm route reads it.
/// Why: a watch reads any flow through the services, with no direct dependency on those plugins.
fn pcm(flow_id: &str, since: i64) -> Option<wbs_common::PcmChunk> {
    services::receivers().pcm(flow_id, since, 9600).unwrap_or_else(|| services::mxl().flow_pcm(flow_id, since, 9600))
}

/// Mixes planar little-endian Float32 (one channel after the other) to mono. Why: the detector takes mono audio.
fn mono(chunk: &wbs_common::PcmChunk) -> Vec<f32> {
    let frame_count = chunk.frames;
    let mut out = vec![0.0f32; frame_count];
    if chunk.channels == 0 {
        return out;
    }
    for channel in 0..chunk.channels {
        if let Some(channel_bytes) = chunk.payload.get(channel * frame_count * 4..(channel + 1) * frame_count * 4) {
            for (mixed, sample_bytes) in out.iter_mut().zip(channel_bytes.chunks_exact(4)) {
                *mixed += f32::from_le_bytes([sample_bytes[0], sample_bytes[1], sample_bytes[2], sample_bytes[3]]);
            }
        }
    }
    let scale = 1.0 / chunk.channels as f32;
    out.iter_mut().for_each(|value| *value *= scale);
    out
}

/// Starts a watch of a flow on its own thread. A second watch of the same flow is not an error.
/// Why: POST /api/bpm {"flow"} calls it. An unknown flow gives `Err`.
pub fn watch(flow_id: &str) -> Result<String, String> {
    if lock().iter().any(|watch| watch.flow == flow_id) {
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
            let mut detector = Detector::new(first.sample_rate);
            let mut cursor = first.cursor;
            let (mut last_read, mut last_kept, mut idle) = (None::<Instant>, None::<Instant>, 0u32);
            while !stop_flag.load(Ordering::SeqCst) && !wbs_common::shutdown_flag().load(Ordering::SeqCst) {
                std::thread::sleep(TICK);
                let Some(chunk) = pcm(&flow, cursor) else {
                    with(&flow, |watch| { watch.status = "flow gone".into(); watch.now = None; });
                    continue;
                };
                cursor = chunk.cursor;
                if chunk.frames == 0 {
                    idle += 1;
                    if idle == 30 {
                        with(&flow, |watch| { watch.status = "no audio".into(); watch.now = None; });
                    }
                    continue;
                }
                idle = 0;
                if chunk.sample_rate != detector.sample_rate() {
                    detector = Detector::new(chunk.sample_rate);
                }
                detector.push(&mono(&chunk));
                // Pace with the monotonic clock; the wall clock is only the time stamp.
                let mono_now = Instant::now();
                if !due(last_read, mono_now, 500) {
                    continue;
                }
                last_read = Some(mono_now);
                let time = now_milliseconds();
                let reading = detector.reading();
                let keep = due(last_kept, mono_now, 1000);
                if keep {
                    last_kept = Some(mono_now);
                }
                with(&flow, |watch| {
                    watch.status = match reading {
                        Some(_) => format!("{} ch {} Hz", chunk.channels, chunk.sample_rate),
                        None if detector.seconds_in() < WINDOW_SECONDS * 0.6 => "filling".into(),
                        None => "no beat".into(),
                    };
                    watch.now = reading.map(|reading| (time, reading));
                    if let (true, Some(reading)) = (keep, reading) {
                        watch.history.push_back((time, reading.bpm, reading.confidence));
                        while watch.history.len() > KEEP {
                            watch.history.pop_front();
                        }
                    }
                });
            }
        })
        .map_err(|error| error.to_string())?;
    wbs_log::information("bpm", &format!("watching {flow_id}"));
    Ok(flow_id.to_string())
}

/// The unit tests of the devices and the mono mix.
#[cfg(test)]
mod tests {
    use super::*;

    /// Checks the pacing: due at first, not before the time, due after it, and no panic when `last` is after `now`.
    #[test]
    fn due_paces_without_panic() {
        let start = Instant::now();
        assert!(due(None, start, 500));
        assert!(!due(Some(start), start + Duration::from_millis(499), 500));
        assert!(due(Some(start), start + Duration::from_millis(500), 500));
        let later = start + Duration::from_secs(10);
        assert!(!due(Some(later), start, 500));
    }

    /// Checks that there is one device for each watched flow.
    #[test]
    fn devices_one_per_watched_flow() {
        let watch = Watch { flow: "wbs-router-out-1".into(), status: "listening".into(), now: Some((1, Reading { bpm: 120.04, confidence: 0.9, beat_ago_seconds: 0.1 })),
                        history: VecDeque::new(), stop: Arc::new(AtomicBool::new(false)) };
        let devices = devices_of(&[watch]);
        assert_eq!((devices[0].id.as_str(), devices[0].kind.as_str(), devices[0].reads[0].as_str()), ("wbs-router-out-1", "tempo-detector", "wbs-router-out-1"));
        assert!(devices[0].on);
        assert_eq!(devices[0].extra["bpm"], 120.0);
        assert_eq!(devices[0].endpoints, ["/api/bpm#wbs-router-out-1"]);
    }

    /// Checks that `mono` mixes planar channels into one.
    #[test]
    fn mono_mixes_planar() {
        let mut payload = Vec::new();
        for value in [1.0f32, 3.0, 3.0, 5.0] {
            payload.extend(value.to_le_bytes());
        }
        let chunk = wbs_common::PcmChunk { payload, cursor: 0, channels: 2, sample_rate: 48000, frames: 2 };
        assert_eq!(mono(&chunk), vec![2.0, 4.0]);
    }
}
