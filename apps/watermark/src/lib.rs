// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Watermark: the Nielsen watermark on any flow or HLS stream (decoders: the Watermark/ submodule,
//! crate wbs-watermark).
//!
//! A *watch* is one input to the decoder:
//! - a **flow** (any MXL flow or receiver flow, read through the services like /api/mxl/flow/<id>/pcm):
//!   its audio goes to the PCM decoder, Nielsen's licensed library when one is installed;
//! - an **HLS** stream (a playlist URL): every new segment is read for Nielsen ID3 tags.
//!
//! GET  /api/watermark                       the decoder, every watch, what was found (?since=<ms>)
//! POST /api/watermark {"flow": "<id>"}      watch a flow
//! POST /api/watermark {"hls": "<url>"}      watch an HLS stream
//! POST /api/watermark {"stop": "<watch id>"} end a watch

pub mod plugin;
pub use plugin::plug;

use serde_json::{json, Value};
use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;
use wbs_plugin::services;
use wbs_watermark::{hls, Detection, PcmDecoder};

/// Detections kept (newest last).
const KEEP: usize = 500;
/// The flow reader's tick.
const TICK: Duration = Duration::from_millis(100);
/// Largest playlist / segment read.
const MAX_BYTES: u64 = 64 << 20;

struct Watch {
    id: String,
    kind: &'static str,
    source: String,
    status: Arc<Mutex<String>>,
    found: Arc<Mutex<u64>>,
    stop: Arc<AtomicBool>,
}

#[derive(Default)]
struct State {
    watches: Vec<Watch>,
    found: VecDeque<(String, Detection)>,
}

fn state() -> &'static Mutex<State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(Default::default)
}

fn lock() -> std::sync::MutexGuard<'static, State> {
    state().lock().unwrap_or_else(|e| e.into_inner())
}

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

fn set(status: &Mutex<String>, s: impl Into<String>) {
    *status.lock().unwrap_or_else(|e| e.into_inner()) = s.into();
}

/// The decoder: what is installed, and where it is looked for.
pub fn decoder_json() -> Value {
    let paths: Vec<String> = wbs_watermark::pcm::search_paths().iter().map(|p| p.display().to_string()).collect();
    match wbs_watermark::pcm::decoder() {
        Ok((name, path)) => json!({"pcm": true, "name": name, "path": path, "search": paths}),
        Err(why) => json!({"pcm": false, "why": why, "search": paths}),
    }
}

/// Everything, for GET /api/watermark (detections newer than `since_ms`).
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

/// Every watch as a device (GET /api/plugins): one decoder per flow or HLS stream, what it reads and how many marks it
/// found. (The encoder is the Watermark plugin in a DAW, not an instance of the Tap.) Cheap: the watches under the lock.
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

/// End a watch.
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

/// New audio of `flow_id` since `since` (receivers first, then MXL), as the /pcm route reads it.
fn pcm(flow_id: &str, since: i64) -> Option<wbs_common::PcmChunk> {
    services::receivers().pcm(flow_id, since, 9600).unwrap_or_else(|| services::mxl().flow_pcm(flow_id, since, 9600))
}

/// Planar little-endian Float32 (channel after channel) into channels.
fn planar(c: &wbs_common::PcmChunk) -> Vec<Vec<f32>> {
    let n = c.frames;
    (0..c.channels)
        .map(|ch| {
            let start = ch * n * 4;
            c.payload
                .get(start..start + n * 4)
                .map(|b| b.chunks_exact(4).map(|x| f32::from_le_bytes([x[0], x[1], x[2], x[3]])).collect())
                .unwrap_or_default()
        })
        .collect()
}

/// Watch a flow: its audio to the PCM decoder.
pub fn watch_flow(flow_id: &str) -> Result<String, String> {
    let first = pcm(flow_id, -1).ok_or_else(|| format!("no flow {flow_id}"))?;
    let (id, status, found, stop_flag) = add("flow", flow_id)?;
    let flow = flow_id.to_string();
    let wid = id.clone();
    std::thread::Builder::new()
        .name("wbs-watermark-flow".into())
        .spawn(move || {
            let mut dec = PcmDecoder::new(first.sample_rate, first.channels);
            if !dec.active() {
                set(&status, dec.status.clone());
                return; // nothing can be found without a decoder; the watch stays listed with why
            }
            let mut cursor = first.cursor;
            let mut idle = 0u32;
            while !stop_flag.load(Ordering::SeqCst) && !wbs_common::shutdown_flag().load(Ordering::SeqCst) {
                std::thread::sleep(TICK);
                let Some(c) = pcm(&flow, cursor) else {
                    set(&status, "flow gone");
                    idle += 1;
                    continue;
                };
                cursor = c.cursor;
                if c.frames == 0 {
                    idle += 1;
                    if idle == 50 {
                        set(&status, "no audio");
                    }
                    continue;
                }
                idle = 0;
                if c.sample_rate != dec.sample_rate() || c.channels != dec.channels() {
                    dec = PcmDecoder::new(c.sample_rate, c.channels);
                }
                let ch = planar(&c);
                let refs: Vec<&[f32]> = ch.iter().map(Vec::as_slice).collect();
                let ds = dec.push_planar(&refs, wbs_watermark::now_ms());
                set(&status, format!("{} · {} ch {} Hz · {:.0} s", dec.status, c.channels, c.sample_rate, dec.seconds_in()));
                record(&wid, &found, ds);
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(id)
}

fn get(url: &str) -> Result<Vec<u8>, String> {
    let r = ureq::get(url).timeout(Duration::from_secs(15)).call().map_err(|e| e.to_string())?;
    let mut buf = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(r.into_reader(), MAX_BYTES), &mut buf).map_err(|e| e.to_string())?;
    Ok(buf)
}

/// Watch an HLS stream: every new segment read for Nielsen ID3 tags.
pub fn watch_hls(url: &str) -> Result<String, String> {
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return Err("an HLS playlist URL (http:// or https://)".into());
    }
    let (id, status, found, stop_flag) = add("hls", url)?;
    let base = url.to_string();
    let wid = id.clone();
    std::thread::Builder::new()
        .name("wbs-watermark-hls".into())
        .spawn(move || {
            let mut playlist = base.clone();
            let mut seen: HashSet<u64> = HashSet::new();
            let mut segments = 0u64;
            while !stop_flag.load(Ordering::SeqCst) && !wbs_common::shutdown_flag().load(Ordering::SeqCst) {
                let wait = match get(&playlist).map(|b| String::from_utf8_lossy(&b).into_owned()) {
                    Err(e) => {
                        set(&status, format!("playlist: {e}"));
                        10.0
                    }
                    Ok(text) => {
                        if let Some(v) = hls::variants(&playlist, &text).into_iter().next() {
                            playlist = v; // a master playlist: follow its lowest-bandwidth variant
                            continue;
                        }
                        let m = hls::media(&playlist, &text);
                        // A live stream: start at the newest segment; a VOD: read them all.
                        let skip_to = if seen.is_empty() && !m.ended { m.segments.len().saturating_sub(1) } else { 0 };
                        for (i, seg) in m.segments.iter().enumerate().skip(skip_to) {
                            let seq = m.sequence + i as u64;
                            if !seen.insert(seq) || stop_flag.load(Ordering::SeqCst) {
                                continue;
                            }
                            match get(seg) {
                                Ok(bytes) => {
                                    segments += 1;
                                    record(&wid, &found, wbs_watermark::nielsen_in_segment(&bytes, wbs_watermark::now_ms()));
                                }
                                Err(e) => set(&status, format!("segment {seq}: {e}")),
                            }
                        }
                        let n = *found.lock().unwrap_or_else(|e| e.into_inner());
                        set(&status, format!("ID3 · {segments} segments read · {n} found{}", if m.ended { " · ended" } else { "" }));
                        if m.ended {
                            break;
                        }
                        (m.target_s / 2.0).clamp(1.0, 10.0)
                    }
                };
                std::thread::sleep(Duration::from_secs_f64(wait));
            }
        })
        .map_err(|e| e.to_string())?;
    Ok(id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn planar_le_float() {
        let mut payload = Vec::new();
        for v in [1.0f32, 2.0, 3.0, 4.0, 5.0, 6.0] {
            payload.extend(v.to_le_bytes());
        }
        let c = wbs_common::PcmChunk { payload, cursor: 0, channels: 2, sample_rate: 48000, frames: 3 };
        assert_eq!(planar(&c), vec![vec![1.0, 2.0, 3.0], vec![4.0, 5.0, 6.0]]);
    }

    #[test]
    fn watches_listed_as_devices_and_stopped() {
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

    #[test]
    fn hls_needs_a_url() {
        assert!(watch_hls("file:///etc/passwd").is_err());
    }
}
