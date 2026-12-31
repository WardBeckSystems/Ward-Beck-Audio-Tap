// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Watermark: the Nielsen watermark on any flow or HLS (HTTP (HyperText Transfer Protocol) Live Streaming) stream. The decoders are in the Watermark/ submodule, crate
//! wbs-watermark.
//!
//! A *watch* is one input to the decoder:
//! - A **flow**: any MXL (Media eXchange Layer) flow or receiver flow, read through the services as /api/mxl/flow/<id>/pcm. Its channels 1
//!   and 2 go to the PCM (Pulse-Code Modulation) decoder (the licensed Nielsen library, when one is installed). Any source of the XTM (Ward-Beck XTM console) pickers
//!   is such a flow (flow.rs says which). A watch runs only while a decoder of the XTM has it as its source.
//! - An **HLS** stream (a playlist URL (Uniform Resource Locator)): the watch reads each new segment for Nielsen ID3 tags.
//!
//! ```text
//! GET  /api/watermark                       the decoder, every watch, what was found (?since=<milliseconds>)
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
/// The time between two reads of a flow. Why: it keeps the CPU (Central Processing Unit) load of each flow watch low.
const TICK: Duration = Duration::from_millis(100);
/// The largest playlist or segment that the HLS watch reads, in bytes. Why: a bad server must not fill the memory.
const MAXIMUM_BYTES: u64 = 64 << 20;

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
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(Default::default)
}

/// Locks the state. Why: the watch threads and the routes run on different threads.
fn lock() -> std::sync::MutexGuard<'static, State> {
    state().lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Adds detections to the list of finds and to the count of the watch, and logs each one.
/// Why: the flow and HLS watches call it for each find.
fn record(watch: &str, found: &Arc<Mutex<u64>>, detections: Vec<Detection>) {
    if detections.is_empty() {
        return;
    }
    *found.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) += detections.len() as u64;
    let mut state = lock();
    for detection in detections {
        wbs_log::information("watermark", &format!("{watch}: {} {}", detection.system, detection.code));
        state.found.push_back((watch.to_string(), detection));
    }
    while state.found.len() > KEEP {
        state.found.pop_front();
    }
}

/// Sets the status text of a watch. Why: the face shows what each watch does now.
fn set(status: &Mutex<String>, text: impl Into<String>) {
    *status.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = text.into();
}

/// Gives the PCM decoder: what is installed, and where the Tap looks for it.
/// Why: the face tells the user if the licensed decoder is missing.
pub fn decoder_json() -> Value {
    let paths: Vec<String> = wbs_watermark::pcm::search_paths().iter().map(|path| path.display().to_string()).collect();
    match wbs_watermark::pcm::decoder() {
        Ok((name, path)) => json!({"pcm": true, "name": name, "path": path, "search": paths}),
        Err(why) => json!({"pcm": false, "why": why, "search": paths}),
    }
}

/// Gives GET /api/watermark: the decoder, each watch and the detections newer than `since_milliseconds`.
/// Why: the watermark face polls it.
pub fn snapshot(since_milliseconds: u64) -> Value {
    let state = lock();
    let watches: Vec<Value> = state
        .watches
        .iter()
        .map(|watch| {
            json!({
                "id": watch.id, "kind": watch.kind, "source": watch.source,
                "status": *watch.status.lock().unwrap_or_else(|poisoned| poisoned.into_inner()),
                "found": *watch.found.lock().unwrap_or_else(|poisoned| poisoned.into_inner()),
            })
        })
        .collect();
    let found: Vec<Value> = state
        .found
        .iter()
        .filter(|(_, detection)| detection.at_milliseconds > since_milliseconds)
        .map(|(watch, detection)| {
            let mut value: Value = serde_json::from_str(&detection.to_json()).unwrap_or(Value::Null);
            value["watch"] = json!(watch);
            value
        })
        .collect();
    json!({"decoder": decoder_json(), "watches": watches, "found": found, "now_ms": wbs_watermark::now_milliseconds()})
}

/// Gives each watch as a device: one decoder for each flow or HLS stream, what it reads and how many marks it found.
/// The encoder is the Watermark plugin in a DAW (Digital Audio Workstation), not an instance of the Tap.
///
/// Why: GET /api/plugins lists them. It only reads the watches under the lock, so it is fast.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let state = lock();
    state.watches
        .iter()
        .map(|watch| {
            let status = watch.status.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
            wbs_plugin::Device {
                id: watch.id.clone(),
                label: format!("WATERMARK {}", watch.source),
                kind: "watermark-decoder".into(),
                on: !watch.stop.load(Ordering::Relaxed),
                writes: Vec::new(),
                reads: if watch.kind == "flow" { vec![watch.source.clone()] } else { Vec::new() },
                endpoints: vec![format!("/api/watermark#{}", watch.id)],
                extra: json!({"input": watch.kind, "source": watch.source, "status": status,
                              "found": *watch.found.lock().unwrap_or_else(|poisoned| poisoned.into_inner())}),
            }
        })
        .collect()
}

/// Adds a watch and gives its ID and its shared status, count and stop flag. A second watch of the same source
/// gives `Err`. Why: the flow and HLS watches call it before they start their thread.
fn add(kind: &'static str, source: &str) -> Result<(String, Arc<Mutex<String>>, Arc<Mutex<u64>>, Arc<AtomicBool>), String> {
    let id = format!("{kind}:{source}");
    let mut state = lock();
    if state.watches.iter().any(|watch| watch.id == id) {
        return Err(format!("already watching {source}"));
    }
    let watch = Watch {
        id: id.clone(),
        kind,
        source: source.to_string(),
        status: Arc::new(Mutex::new("starting".into())),
        found: Arc::new(Mutex::new(0)),
        stop: Arc::new(AtomicBool::new(false)),
    };
    let out = (id, watch.status.clone(), watch.found.clone(), watch.stop.clone());
    state.watches.push(watch);
    Ok(out)
}

/// Ends a watch. Gives false when there is no such watch. Why: POST /api/watermark {"stop"} calls it.
pub fn stop(id: &str) -> bool {
    let mut state = lock();
    let before = state.watches.len();
    state.watches.retain(|watch| {
        let hit = watch.id == id;
        if hit {
            watch.stop.store(true, Ordering::SeqCst);
        }
        !hit
    });
    state.watches.len() != before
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
        let _one = TEST_STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let (id, ..) = add("hls", "http://example.invalid/x.m3u8").unwrap();
        assert!(add("hls", "http://example.invalid/x.m3u8").is_err());
        record(&id, &Arc::new(Mutex::new(0)), wbs_watermark::nielsen_in_tag(&wbs_watermark::id3::build_priv_tag("www.nielsen.com", b"/a/b"), None, 42));
        let first_snapshot = snapshot(0);
        assert_eq!(first_snapshot["watches"][0]["id"], id);
        let device_list = devices();
        assert_eq!((device_list[0].id.as_str(), device_list[0].kind.as_str(), device_list[0].extra["found"].as_u64()), (id.as_str(), "watermark-decoder", Some(0)));
        assert!(device_list[0].reads.is_empty(), "an HLS watch reads no flow");
        assert_eq!(first_snapshot["found"][0]["fields"], json!(["a", "b"]));
        assert_eq!(first_snapshot["found"][0]["watch"], id);
        assert!(snapshot(42)["found"].as_array().unwrap().is_empty());
        assert!(stop(&id));
        assert!(!stop(&id));
    }
}
