// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Watermark: the Nielsen watermark on any flow or HLS stream. The decoders are in the Watermark/ submodule, crate
//! wbs-watermark.
//!
//! A *watch* is one input to the decoder:
//! - A **flow**: any MXL flow or receiver flow, read through the services as /api/mxl/flow/<id>/pcm. Its channels 1
//!   and 2 go to the PCM decoder (the licensed Nielsen library, when one is installed). Any source of the XTM pickers
//!   is such a flow (flow.rs says which). A watch runs only while a decoder of the XTM has it as its source.
//! - An **HLS** stream (a playlist URL): the watch reads each new segment for Nielsen ID3 tags.
//!
//! ```text
//! GET  /api/watermark                       the decoder, every watch, what was found (?since=<ms>)
//! POST /api/watermark {"flow": "<id>"}      watch a flow
//! POST /api/watermark {"hls": "<url>"}      watch an HLS stream
//! POST /api/watermark {"stop": "<watch id>"} end a watch
//! ```
//!
//! User request: the Tap finds the Nielsen watermark (ID3 and the licensed PCM slot) on any flow or stream.
//!
//! Files:
//! - lib.rs: the watches, the finds, the snapshot and the devices (this file).
//! - flow.rs: the flow watch (PCM decoder).
//! - hls_watch.rs: the HLS watch (ID3 tags).
//! - plugin.rs: the host plugin and /api/watermark.

pub mod plugin;
pub use plugin::plug;

mod flow;
mod hls_watch;
pub use flow::watch_flow;
pub use hls_watch::watch_hls;

use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use wbs_watermark::Detection;

/// The number of detections kept (newest last). Why: the list of finds must have a limit.
const KEEP: usize = 500;
/// The time between two reads of a flow. Why: it keeps the CPU load of each flow watch low.
const TICK: Duration = Duration::from_millis(100);
/// The largest playlist or segment that the HLS watch reads, in bytes. Why: a bad server must not fill the memory.
const MAX_BYTES: u64 = 64 << 20;

/// One watch: its ID ("flow:<id>" or "hls:<url>"), kind, source, status, count of finds and stop flag.
/// Why: the thread of the watch writes the status and the count; the routes read them.
struct Watch {
    id: String,
    kind: &'static str,
    source: String,
    status: Arc<Mutex<String>>,
    found: Arc<Mutex<u64>>,
    stop: Arc<AtomicBool>,
}

/// The watches and the last detections (with the ID of the watch). Why: one state for the whole Tap.
#[derive(Default)]
struct State {
    watches: Vec<Watch>,
    found: VecDeque<(String, Detection)>,
}

/// Gives the state. Why: the watch threads and the routes share it.
fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(Default::default)
}

/// Locks the state. Why: the watch threads and the routes run on different threads.
fn lock() -> std::sync::MutexGuard<'static, State> {
    state().lock().unwrap_or_else(|e| e.into_inner())
}

/// Adds detections to the list of finds and to the count of the watch, and logs each one.
/// Why: the flow and HLS watches call it for each find.
fn record(watch: &str, found: &Arc<Mutex<u64>>, ds: Vec<Detection>) {
    if ds.is_empty() {
        return;
    }
    *found.lock().unwrap_or_else(|e| e.into_inner()) += ds.len() as u64;
    let mut s = lock();
    for d in ds {
        wbs_log::info("watermark", &format!("{watch}: {} {}", d.system, d.code));
        s.found.push_back((watch.to_string(), d));
    }
    while s.found.len() > KEEP {
        s.found.pop_front();
    }
}

/// Sets the status text of a watch. Why: the face shows what each watch does now.
fn set(status: &Mutex<String>, s: impl Into<String>) {
    *status.lock().unwrap_or_else(|e| e.into_inner()) = s.into();
}

/// Gives the PCM decoder: what is installed, and where the Tap looks for it.
/// Why: the face tells the user if the licensed decoder is missing.
pub fn decoder_json() -> Value {
    let paths: Vec<String> = wbs_watermark::pcm::search_paths().iter().map(|p| p.display().to_string()).collect();
    match wbs_watermark::pcm::decoder() {
        Ok((name, path)) => json!({"pcm": true, "name": name, "path": path, "search": paths}),
        Err(why) => json!({"pcm": false, "why": why, "search": paths}),
    }
}

/// Gives GET /api/watermark: the decoder, each watch and the detections newer than `since_ms`.
/// Why: the watermark face polls it.
pub fn snapshot(since_ms: u64) -> Value {
    let s = lock();
    let watches: Vec<Value> = s
        .watches
        .iter()
        .map(|w| {
            json!({
                "id": w.id, "kind": w.kind, "source": w.source,
                "status": *w.status.lock().unwrap_or_else(|e| e.into_inner()),
                "found": *w.found.lock().unwrap_or_else(|e| e.into_inner()),
            })
        })
        .collect();
    let found: Vec<Value> = s
        .found
        .iter()
        .filter(|(_, d)| d.at_ms > since_ms)
        .map(|(w, d)| {
            let mut v: Value = serde_json::from_str(&d.to_json()).unwrap_or(Value::Null);
            v["watch"] = json!(w);
            v
        })
        .collect();
    json!({"decoder": decoder_json(), "watches": watches, "found": found, "now_ms": wbs_watermark::now_ms()})
}

/// Gives each watch as a device: one decoder for each flow or HLS stream, what it reads and how many marks it found.
/// The encoder is the Watermark plugin in a DAW, not an instance of the Tap.
///
/// Why: GET /api/plugins lists them. It only reads the watches under the lock, so it is fast.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let s = lock();
    s.watches
        .iter()
        .map(|w| {
            let status = w.status.lock().unwrap_or_else(|e| e.into_inner()).clone();
            wbs_plugin::Device {
                id: w.id.clone(),
                label: format!("WATERMARK {}", w.source),
                kind: "watermark-decoder".into(),
                on: !w.stop.load(Ordering::Relaxed),
                writes: Vec::new(),
                reads: if w.kind == "flow" { vec![w.source.clone()] } else { Vec::new() },
                endpoints: vec![format!("/api/watermark#{}", w.id)],
                extra: json!({"input": w.kind, "source": w.source, "status": status,
                              "found": *w.found.lock().unwrap_or_else(|e| e.into_inner())}),
            }
        })
        .collect()
}

/// Adds a watch and gives its ID and its shared status, count and stop flag. A second watch of the same source
/// gives `Err`. Why: the flow and HLS watches call it before they start their thread.
fn add(kind: &'static str, source: &str) -> Result<(String, Arc<Mutex<String>>, Arc<Mutex<u64>>, Arc<AtomicBool>), String> {
    let id = format!("{kind}:{source}");
    let mut s = lock();
    if s.watches.iter().any(|w| w.id == id) {
        return Err(format!("already watching {source}"));
    }
    let w = Watch {
        id: id.clone(),
        kind,
        source: source.to_string(),
        status: Arc::new(Mutex::new("starting".into())),
        found: Arc::new(Mutex::new(0)),
        stop: Arc::new(AtomicBool::new(false)),
    };
    let out = (id, w.status.clone(), w.found.clone(), w.stop.clone());
    s.watches.push(w);
    Ok(out)
}

/// Ends a watch. Gives false when there is no such watch. Why: POST /api/watermark {"stop"} calls it.
pub fn stop(id: &str) -> bool {
    let mut s = lock();
    let before = s.watches.len();
    s.watches.retain(|w| {
        let hit = w.id == id;
        if hit {
            w.stop.store(true, Ordering::SeqCst);
        }
        !hit
    });
    s.watches.len() != before
}

/// One test at a time on the shared state. Why: the tests of lib.rs and flow.rs add watches to the one state.
#[cfg(test)]
pub(crate) static TEST_STATE: Mutex<()> = Mutex::new(());

/// The unit test of the watches, the snapshot and the devices.
#[cfg(test)]
mod tests {
    use super::*;

    /// Checks that a watch shows as a device, that its finds show in the snapshot, and that it stops.
    #[test]
    fn watches_listed_as_devices_and_stopped() {
        let _one = TEST_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let (id, ..) = add("hls", "http://example.invalid/x.m3u8").unwrap();
        assert!(add("hls", "http://example.invalid/x.m3u8").is_err());
        record(&id, &Arc::new(Mutex::new(0)), wbs_watermark::nielsen_in_tag(&wbs_watermark::id3::build_priv_tag("www.nielsen.com", b"/a/b"), None, 42));
        let s = snapshot(0);
        assert_eq!(s["watches"][0]["id"], id);
        let d = devices();
        assert_eq!((d[0].id.as_str(), d[0].kind.as_str(), d[0].extra["found"].as_u64()), (id.as_str(), "watermark-decoder", Some(0)));
        assert!(d[0].reads.is_empty(), "an HLS watch reads no flow");
        assert_eq!(s["found"][0]["fields"], json!(["a", "b"]));
        assert_eq!(s["found"][0]["watch"], id);
        assert!(snapshot(42)["found"].as_array().unwrap().is_empty());
        assert!(stop(&id));
        assert!(!stop(&id));
    }
}
