// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MXL (Media eXchange Layer) writer: it copies the engine's flows into domain-wbs-mxl-sdk through the SDK (Software Development Kit), at the same TAI (International Atomic Time) index.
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

/// The history of the MXL writer, in nanoseconds: 5 seconds. This gives a 10 seconds ring (libmxl keeps two times the history), as the
/// rings of the WBS (Ward-Beck Systems) engine. libmxl reads it from the domain's options.json
/// (urn:x-mxl:option:history_duration/v1.0), not from the instance.
///
/// Why: the copies keep as much audio as the WBS flows. libmxl makes its rings a little longer (whole pages of memory).
const HISTORY_NANOSECONDS: u64 = 5_000_000_000;

/// One engine flow that the MXL writer copies: the ids, the SDK writer and the copy position.
/// Why: the copy loop keeps the state of each copy.
struct Copy {
    wbs_id: String,
    mxl_id: String,
    label: String,
    writer: mxl::SamplesWriter,
    rate: u32,
    wbs_buffer_length: usize,
    last_position: usize,
    next_index: u64,
    frames: u64,
    error: String,
}

/// What the status shows of one copy. Why: the API (Application Programming Interface) reads it without the lock of the copy loop.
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
    static SHOWN: OnceLock<Mutex<Vec<CopyShown>>> = OnceLock::new();
    SHOWN.get_or_init(Default::default)
}

/// Gives the copies for the API: from, flow, label, frames, error. Why: GET /api/mxlsdk and the devices show them.
pub fn writer_flows() -> Value {
    let shown_copies = shown().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    Value::Array(
        shown_copies.iter()
            .map(|copy| json!({"from": copy.wbs_id, "flow": copy.mxl_id, "label": copy.label, "frames": copy.frames, "error": copy.error}))
            .collect(),
    )
}

/// Gives the MXL writer's flow id for a WBS flow: a fixed UUID (Universally Unique Identifier) made from the WBS id (FNV-1a), with "4d584c"
/// ("MXL") first.
///
/// Why: a copy keeps the same id after each restart, so that its readers find it again.
pub fn mxl_flow_id(wbs_id: &str) -> String {
    let hash_with_seed = |seed: u64| {
        wbs_id.bytes().fold(seed, |hash, byte| (hash ^ byte as u64).wrapping_mul(0x0000_0100_0000_01b3))
    };
    let (first_hash, second_hash) = (hash_with_seed(0xcbf2_9ce4_8422_2325), hash_with_seed(0x6c62_272e_07bb_0142));
    format!(
        "4d584c{:02x}-{:04x}-8{:03x}-{:04x}-{:012x}",
        (first_hash >> 56) as u8,
        (first_hash >> 40) as u16,
        (first_hash >> 28) as u16 & 0x0fff,
        ((second_hash >> 48) as u16 & 0x3fff) | 0x8000,
        second_hash & 0xffff_ffff_ffff
    )
}

/// Clears the shown copies when the writer goes off. Why: the status must not show copies that stopped.
pub fn writer_switched(on: bool) {
    if !on {
        shown().lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clear();
    }
}

/// Starts the thread of the copy loop. Why: the host calls it at start, through lib.rs.
pub fn start() {
    let _ = std::thread::Builder::new().name("mxl-sdk-writer".into()).spawn(writer_loop);
}

/// Runs the copy loop: each 10 milliseconds it copies the new audio. Each 2 seconds it looks for new and removed flows.
/// When the writer goes off, it releases the SDK writers.
///
/// Why: the copies follow the WBS flows within about 10 milliseconds.
fn writer_loop() {
    let mut copies: Vec<Copy> = Vec::new();
    let mut last_scan = Instant::now() - Duration::from_secs(60);
    loop {
        std::thread::sleep(Duration::from_millis(10));
        if !crate::writer_on() {
            if !copies.is_empty() {
                copies.clear(); // This releases the writers. The flows stay until the garbage collection.
                if let Some(instance_handle) = instance(&sdk_domain()) {
                    let _ = instance_handle.garbage_collect_flows();
                }
            }
            continue;
        }
        if last_scan.elapsed() > Duration::from_secs(2) {
            last_scan = Instant::now();
            rescan(&mut copies);
        }
        for copy in copies.iter_mut() {
            copy_new(copy);
        }
        let mut shown_copies = shown().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        *shown_copies = copies
            .iter()
            .map(|copy| CopyShown {
                wbs_id: copy.wbs_id.clone(),
                mxl_id: copy.mxl_id.clone(),
                label: copy.label.clone(),
                frames: copy.frames,
                error: copy.error.clone(),
            })
            .collect();
    }
}

/// The head of each WBS flow at the last look, for the flows that are not copied yet.
/// Why: the writer copies only flows whose head moves.
fn idle_heads() -> &'static Mutex<HashMap<String, Option<usize>>> {
    static IDLE_HEADS: OnceLock<Mutex<HashMap<String, Option<usize>>>> = OnceLock::new();
    IDLE_HEADS.get_or_init(Default::default)
}

/// Gives the folder of the MXL writer's domain. Why: the writer makes its flows and options.json there.
fn sdk_domain() -> PathBuf {
    PathBuf::from(wbs_common::shared_memory_base()).join(crate::SDK_DOMAIN_FOLDER)
}

/// Looks at the engine's own flows (the WBS writer's flows): it makes a copy for each new flow and removes the copy
/// of each flow that is gone.
///
/// Why: the selected flows change while the Tap runs.
fn rescan(copies: &mut Vec<Copy>) {
    let ids: Vec<String> = services::mxl().flow_ids().into_iter().filter(|id| crate::writer_copies(id)).collect();
    copies.retain(|copy| ids.contains(&copy.wbs_id));
    let domain = sdk_domain();
    let _ = std::fs::create_dir_all(&domain);
    let options = domain.join("options.json");
    if !options.exists() {
        let _ = std::fs::write(&options, json!({"urn:x-mxl:option:history_duration/v1.0": HISTORY_NANOSECONDS}).to_string());
    }
    let Some(instance_handle) = instance(&domain) else { return };
    // Copy a flow only when its WBS writer writes (its head moved since the last look). Do not copy idle flows.
    let mut heads = idle_heads().lock().unwrap_or_else(|error| error.into_inner());
    heads.retain(|key, _| ids.contains(key));
    for id in ids {
        if copies.iter().any(|copy| copy.wbs_id == id) {
            continue;
        }
        let head = services::mxl().write_head(&id);
        let moved = matches!((heads.insert(id.clone(), head), head), (Some(previous), Some(current)) if previous != Some(current));
        if !moved {
            continue;
        }
        let Some(flow_details) = services::mxl().flow_information(&id) else { continue };
        let mxl_id = mxl_flow_id(&id);
        let label = format!("{} · MXL", flow_details.label);
        let definition = json!({
            "id": mxl_id,
            "description": format!("{} written by the MXL SDK writer (copy of WBS flow {id})", flow_details.label),
            "tags": {"urn:x-nmos:tag:grouphint/v1.0": ["Ward-Beck:MXL-SDK"]},
            "format": "urn:x-nmos:format:audio",
            "label": label,
            "parents": [],
            "media_type": "audio/float32",
            "sample_rate": {"numerator": flow_details.sample_rate, "denominator": 1},
            "channel_count": flow_details.channel_count,
            "bit_depth": 32,
        });
        match instance_handle.create_flow_writer(&definition.to_string(), None).and_then(|(flow_writer, _, _)| flow_writer.to_samples_writer()) {
            Ok(writer) => {
                let rate = mxl::Rational { numerator: flow_details.sample_rate as _, denominator: 1 };
                let now = instance_handle.get_current_index(&rate);
                let position = services::mxl().write_head(&id).unwrap_or(0);
                let ring_length = flow_details.buffer_length.max(1) as u64;
                // The first index whose ring position is the WBS head's position. The copy keeps the TAI position of
                // the WBS flow.
                let next_index = now - ((now % ring_length) + ring_length - position as u64 % ring_length) % ring_length;
                wbs_log::information("MXL", &format!("MXL writer: {} → {mxl_id}", flow_details.label));
                copies.push(Copy {
                    wbs_id: id,
                    mxl_id,
                    label,
                    writer,
                    rate: flow_details.sample_rate,
                    wbs_buffer_length: flow_details.buffer_length,
                    last_position: position,
                    next_index,
                    frames: 0,
                    error: String::new(),
                });
            }
            Err(error) => wbs_log::log_limited(
                wbs_log::Level::Warn,
                "MXL",
                &format!("mxl-sdk-create-{id}"),
                Duration::from_secs(60),
                &format!("MXL writer: cannot make a flow for {id} ({error})"),
            ),
        }
    }
}

/// Gives the samples that an index lost to the media clock (`now`) in whole turns of the ring of its source.
///
/// Why: a ring position does not tell how many times the ring went round. After a source was off for more than its
/// ring, the copy went on that many seconds in the past, where no reader of the present looks. A source that is a
/// little ahead of the clock (up to an eighth of the ring) counts as on it.
fn turns_lost(now: u64, next_index: u64, ring_length: usize) -> u64 {
    let ring_length = ring_length as u64;
    (now.saturating_sub(next_index) + ring_length / 8) / ring_length * ring_length
}

/// Writes again, through libmxl at the same index, what the WBS writer wrote since the last look.
///
/// Why: this is the copy itself. A jump (more than half the ring or more than 1 seconds) starts again at the head.
fn copy_new(copy: &mut Copy) {
    let Some(position) = services::mxl().write_head(&copy.wbs_id) else { return };
    let ring_length = copy.wbs_buffer_length.max(1);
    let delta = (position + ring_length - copy.last_position) % ring_length;
    if delta == 0 {
        return;
    }
    let now = (u128::from(wbs_common::current_tai_nanoseconds()) * u128::from(copy.rate) / 1_000_000_000) as u64;
    copy.next_index += turns_lost(now, copy.next_index + delta as u64, ring_length);
    if delta > ring_length / 2 || delta > copy.rate as usize {
        // A jump (the writer started again, or the copy is late): start again at the head.
        copy.next_index += delta as u64;
        copy.last_position = position;
        return;
    }
    let channels = services::mxl().read_planar(&copy.wbs_id, copy.last_position, delta);
    copy.next_index += delta as u64;
    copy.last_position = position;
    match copy.writer.open_samples(copy.next_index, delta) {
        Ok(mut access) => {
            for (channel, source) in channels.iter().enumerate().take(access.channels()) {
                if let Ok((first_part, second_part)) = access.channel_data_mut(channel) {
                    let mut samples = source.iter();
                    for destination in [first_part, second_part] {
                        for sample_bytes in destination.chunks_exact_mut(4) {
                            sample_bytes.copy_from_slice(&samples.next().copied().unwrap_or(0.0).to_le_bytes());
                        }
                    }
                }
            }
            match access.commit() {
                Ok(()) => {
                    copy.frames += delta as u64;
                    copy.error.clear();
                }
                Err(error) => copy.error = format!("commit: {error}"),
            }
        }
        Err(error) => copy.error = format!("open: {error}"),
    }
}

#[cfg(test)]
mod tests {
    use super::turns_lost;

    #[test]
    fn an_index_comes_back_to_the_clock_by_whole_turns() {
        let now = 1_000_000;
        assert_eq!(turns_lost(now, now - 480, 48_000), 0, "a source that runs");
        assert_eq!(turns_lost(now, now + 480, 48_000), 0, "a little ahead of the clock");
        assert_eq!(turns_lost(now, now - 96_480, 48_000), 96_000, "off for two turns");
        assert_eq!(turns_lost(now, now - 95_520, 48_000), 96_000, "off for two turns, a little ahead of the clock");
        assert_eq!(turns_lost(now, now - 24_000, 48_000), 0, "half a turn is a source that is late");
    }
}
