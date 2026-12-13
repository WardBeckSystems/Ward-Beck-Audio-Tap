// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MXL writer: it copies the engine's flows into domain-wbs-mxl-sdk through the SDK, at the same TAI index.
//!
//! Why a separate file: the writer and its copy loop are one job, apart from the load of libmxl (sdk.rs) and the
//! reader (reader.rs). sdk.rs re-exports `start`, `writer_flows` and `writer_switched`. Users: lib.rs. Unix only.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use wbs_plugin::services;

use crate::sdk::instance;

/// The history of the MXL writer, in ns: 5 s. This gives a 10 s ring (libmxl keeps two times the history), as the
/// rings of the WBS engine. libmxl reads it from the domain's options.json
/// (urn:x-mxl:option:history_duration/v1.0), not from the instance.
///
/// Why: the copies must have the same ring length as the WBS flows.
const HISTORY_NS: u64 = 5_000_000_000;

/// One engine flow that the MXL writer copies: the ids, the SDK writer and the copy position.
/// Why: the copy loop keeps the state of each copy.
struct Copy {
    wbs_id: String,
    mxl_id: String,
    label: String,
    writer: mxl::SamplesWriter,
    rate: u32,
    wbs_len: usize,
    last_pos: usize,
    next_index: u64,
    frames: u64,
    error: String,
}

/// What the status shows of one copy. Why: the API reads it without the lock of the copy loop.
#[derive(Clone)]
struct CopyShown {
    wbs_id: String,
    mxl_id: String,
    label: String,
    frames: u64,
    error: String,
}

/// The copies as the status shows them. Why: the copy loop writes it, and the API reads it.
fn shown() -> &'static Mutex<Vec<CopyShown>> {
    static S: OnceLock<Mutex<Vec<CopyShown>>> = OnceLock::new();
    S.get_or_init(Default::default)
}

/// Gives the copies for the API: from, flow, label, frames, error. Why: GET /api/mxlsdk and the devices show them.
pub fn writer_flows() -> Value {
    let s = shown().lock().unwrap_or_else(|e| e.into_inner());
    Value::Array(
        s.iter()
            .map(|c| json!({"from": c.wbs_id, "flow": c.mxl_id, "label": c.label, "frames": c.frames, "error": c.error}))
            .collect(),
    )
}

/// Gives the MXL writer's flow id for a WBS flow: a fixed UUID made from the WBS id (FNV-1a), with "4d584c"
/// ("MXL") first.
///
/// Why: a copy keeps the same id after each restart, so that its readers find it again.
pub fn mxl_flow_id(wbs_id: &str) -> String {
    let h = |seed: u64| {
        wbs_id.bytes().fold(seed, |h, b| (h ^ b as u64).wrapping_mul(0x0000_0100_0000_01b3))
    };
    let (a, b) = (h(0xcbf2_9ce4_8422_2325), h(0x6c62_272e_07bb_0142));
    format!(
        "4d584c{:02x}-{:04x}-8{:03x}-{:04x}-{:012x}",
        (a >> 56) as u8,
        (a >> 40) as u16,
        (a >> 28) as u16 & 0x0fff,
        ((b >> 48) as u16 & 0x3fff) | 0x8000,
        b & 0xffff_ffff_ffff
    )
}

/// Clears the shown copies when the writer goes off. Why: the status must not show copies that stopped.
pub fn writer_switched(on: bool) {
    if !on {
        shown().lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

/// Starts the thread of the copy loop. Why: the host calls it at start, through lib.rs.
pub fn start() {
    let _ = std::thread::Builder::new().name("mxl-sdk-writer".into()).spawn(writer_loop);
}

/// Runs the copy loop: each 10 ms it copies the new audio. Each 2 s it looks for new and removed flows.
/// When the writer goes off, it releases the SDK writers.
///
/// Why: the copies follow the WBS flows within approx. 10 ms.
fn writer_loop() {
    let mut copies: Vec<Copy> = Vec::new();
    let mut last_scan = Instant::now() - Duration::from_secs(60);
    loop {
        std::thread::sleep(Duration::from_millis(10));
        if !crate::writer_on() {
            if !copies.is_empty() {
                copies.clear(); // This releases the writers. The flows stay until the garbage collection.
                if let Some(i) = instance(&sdk_domain()) {
                    let _ = i.garbage_collect_flows();
                }
            }
            continue;
        }
        if last_scan.elapsed() > Duration::from_secs(2) {
            last_scan = Instant::now();
            rescan(&mut copies);
        }
        for c in copies.iter_mut() {
            copy_new(c);
        }
        let mut s = shown().lock().unwrap_or_else(|e| e.into_inner());
        *s = copies
            .iter()
            .map(|c| CopyShown {
                wbs_id: c.wbs_id.clone(),
                mxl_id: c.mxl_id.clone(),
                label: c.label.clone(),
                frames: c.frames,
                error: c.error.clone(),
            })
            .collect();
    }
}

/// The head of each WBS flow at the last look, for the flows that are not copied yet.
/// Why: the writer copies only flows whose head moves.
fn idle_heads() -> &'static Mutex<HashMap<String, Option<usize>>> {
    static H: OnceLock<Mutex<HashMap<String, Option<usize>>>> = OnceLock::new();
    H.get_or_init(Default::default)
}

/// Gives the folder of the MXL writer's domain. Why: the writer makes its flows and options.json there.
fn sdk_domain() -> PathBuf {
    PathBuf::from(wbs_common::shm_base()).join(crate::SDK_DOMAIN_DIR)
}

/// Looks at the engine's own flows (the WBS writer's flows): it makes a copy for each new flow and removes the copy
/// of each flow that is gone.
///
/// Why: the selected flows change while the Tap runs.
fn rescan(copies: &mut Vec<Copy>) {
    let ids: Vec<String> = services::mxl().flow_ids().into_iter().filter(|id| crate::writer_copies(id)).collect();
    copies.retain(|c| ids.contains(&c.wbs_id));
    let dom = sdk_domain();
    let _ = std::fs::create_dir_all(&dom);
    let opts = dom.join("options.json");
    if !opts.exists() {
        let _ = std::fs::write(&opts, json!({"urn:x-mxl:option:history_duration/v1.0": HISTORY_NS}).to_string());
    }
    let Some(inst) = instance(&dom) else { return };
    // Copy a flow only when its WBS writer writes (its head moved since the last look). Do not copy idle flows.
    let mut heads = idle_heads().lock().unwrap_or_else(|e| e.into_inner());
    heads.retain(|k, _| ids.contains(k));
    for id in ids {
        if copies.iter().any(|c| c.wbs_id == id) {
            continue;
        }
        let head = services::mxl().write_head(&id);
        let moved = matches!((heads.insert(id.clone(), head), head), (Some(a), Some(b)) if a != Some(b));
        if !moved {
            continue;
        }
        let Some(fi) = services::mxl().flow_info(&id) else { continue };
        let mxl_id = mxl_flow_id(&id);
        let label = format!("{} · MXL", fi.label);
        let def = json!({
            "id": mxl_id,
            "description": format!("{} written by the MXL SDK writer (copy of WBS flow {id})", fi.label),
            "tags": {"urn:x-nmos:tag:grouphint/v1.0": ["Ward-Beck:MXL-SDK"]},
            "format": "urn:x-nmos:format:audio",
            "label": label,
            "parents": [],
            "media_type": "audio/float32",
            "sample_rate": {"numerator": fi.sample_rate, "denominator": 1},
            "channel_count": fi.channel_count,
            "bit_depth": 32,
        });
        match inst.create_flow_writer(&def.to_string(), None).and_then(|(w, _, _)| w.to_samples_writer()) {
            Ok(writer) => {
                let rate = mxl::Rational { numerator: fi.sample_rate as _, denominator: 1 };
                let now = inst.get_current_index(&rate);
                let pos = services::mxl().write_head(&id).unwrap_or(0);
                let l = fi.buffer_length.max(1) as u64;
                // The first index whose ring position is the WBS head's position. The copy keeps the TAI position of
                // the WBS flow.
                let next_index = now - ((now % l) + l - pos as u64 % l) % l;
                wbs_log::info("MXL", &format!("MXL writer: {} → {mxl_id}", fi.label));
                copies.push(Copy {
                    wbs_id: id,
                    mxl_id,
                    label,
                    writer,
                    rate: fi.sample_rate,
                    wbs_len: fi.buffer_length,
                    last_pos: pos,
                    next_index,
                    frames: 0,
                    error: String::new(),
                });
            }
            Err(e) => wbs_log::log_limited(
                wbs_log::Level::Warn,
                "MXL",
                &format!("mxl-sdk-create-{id}"),
                Duration::from_secs(60),
                &format!("MXL writer: cannot make a flow for {id} ({e})"),
            ),
        }
    }
}

/// Writes again, through libmxl at the same index, what the WBS writer wrote since the last look.
///
/// Why: this is the copy itself. A jump (more than half the ring or more than 1 s) starts again at the head.
fn copy_new(c: &mut Copy) {
    let Some(pos) = services::mxl().write_head(&c.wbs_id) else { return };
    let l = c.wbs_len.max(1);
    let delta = (pos + l - c.last_pos) % l;
    if delta == 0 {
        return;
    }
    if delta > l / 2 || delta > c.rate as usize {
        // A jump (the writer started again, or the copy is late): start again at the head.
        c.next_index += delta as u64;
        c.last_pos = pos;
        return;
    }
    let chans = services::mxl().read_planar(&c.wbs_id, c.last_pos, delta);
    c.next_index += delta as u64;
    c.last_pos = pos;
    match c.writer.open_samples(c.next_index, delta) {
        Ok(mut access) => {
            for (ch, src) in chans.iter().enumerate().take(access.channels()) {
                if let Ok((a, b)) = access.channel_data_mut(ch) {
                    let mut it = src.iter();
                    for dst in [a, b] {
                        for w in dst.chunks_exact_mut(4) {
                            w.copy_from_slice(&it.next().copied().unwrap_or(0.0).to_le_bytes());
                        }
                    }
                }
            }
            match access.commit() {
                Ok(()) => {
                    c.frames += delta as u64;
                    c.error.clear();
                }
                Err(e) => c.error = format!("commit: {e}"),
            }
        }
        Err(e) => c.error = format!("open: {e}"),
    }
}
