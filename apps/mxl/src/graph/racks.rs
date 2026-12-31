// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The flows of the other processes on the signal map, when the Tap runs one process per rack (WBS_PROCESSES=racks).
//!
//! Why a separate file: in one process the engine holds every flow and its meter. In a split Tap the engine's process
//! holds only its own; the flows of the other racks are only rings in the home domain folder of the shared memory. Reading
//! them there (and their hops through the other processes) is a different job from the map itself (graph.rs). Users:
//! graph.rs (`graph` adds these flows to the rings reply before it builds the map). XTM (Ward-Beck XTM console) #107.
//!
//! - A folder of the home domain that this process does not write is a flow of another process when:
//!   - its ring was written in the last `FRESH_NANOSECONDS` (a writer is there), or
//!   - a process gives its hop (`wbs_plugin::path::hop`, which asks the other racks).
//! - Any other folder is a ring left by a process that is gone: it is not on the map (one process does not show it
//!   either). It is not asked for again for `GONE_FOR` (each ask walks every rack).
//! - Its level is the peak and RMS (root mean square) of the last `TAIL` frames of its ring, read from the shared memory (no copy, no
//!   birth: reading the map does not make the ring of an unborn flow).
//! - The asks end at `DEADLINE`: a rack that hangs (stopped, overloaded) must not hang the map. A flow whose ask is
//!   still out is on the map when its ring is written now, without its hop this time; the ask goes on, and its answer
//!   stays in the host for the next read.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use wbs_plugin::path::Hop;
use wbs_mxl::{unpack_header, ExternalFlow, HEADER_MAGIC, HEADER_SIZE};

/// A ring written this recently (TAI (International Atomic Time) nanoseconds) has a writer now. Why: a ring left by a gone process keeps its last time.
const FRESH_NANOSECONDS: u64 = 10_000_000_000;
/// The frames at the end of the ring that give the level (50 milliseconds at 48 kilohertz). Why: the bars and the faults need a level
/// now, not a waveform; a short read keeps the map cheap with some hundred flows.
const TAIL: usize = 2400;
/// How long a folder with no writer and no hop stays off the map before it is asked for again.
/// Why: a hop that no rack gives costs one ask to each rack.
const GONE_FOR: Duration = Duration::from_secs(30);
/// The threads that ask the hops of the other processes at once. Why: each ask is a call to the supervisor; at one
/// at a time some hundred flows take seconds.
const ASKERS: usize = 8;
/// The longest wait for the hops of the other processes. Why: see the file comment.
const DEADLINE: Duration = Duration::from_secs(4);

/// The folders found with no writer and no hop, and when. Why: see `GONE_FOR`.
static GONE: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);

/// One folder of the home domain: its id, its listing (flow_def.json) and its folder.
struct Folder {
    id: String,
    definition: Value,
    path: PathBuf,
}

/// The flows of the other processes and the hops that came back in time. Why: graph.rs builds the map with them.
#[derive(Default)]
pub(crate) struct Others {
    /// the flows in the form of the rings reply (`flow_id`, `label`, `channel_count`, `write_seq`,
    /// `channels: [{peak_db, rms_db}]`, `rack: "other"`)
    pub flows: Vec<Value>,
    /// the hop of each of these flows (None: no hop, or its ask is still out)
    pub hops: HashMap<String, Option<Hop>>,
}

/// Gives the flows of the other processes and their hops. `own` are the flows that this process already gave.
/// Empty in one process.
///
/// Why: graph.rs adds them, so that the map in racks mode has the same nodes as in one process.
pub(crate) fn other_flows(own: &[Value]) -> Others {
    if wbs_plugin::process::rack().is_none() {
        return Others::default();
    }
    let home = crate::engine().master_flow().flow_folder().to_string();
    let Some(home) = Path::new(&home).parent() else { return Others::default() };
    let own: Vec<&str> = own.iter().filter_map(|folder| folder["flow_id"].as_str()).collect();
    let now = wbs_common::current_tai_nanoseconds();
    let gone_now: Vec<String> = {
        let mut gone = GONE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let gone = gone.get_or_insert_with(HashMap::new);
        gone.retain(|_, found_at| found_at.elapsed() < GONE_FOR);
        gone.keys().cloned().collect()
    };
    let folders: Vec<Folder> = folders(home).into_iter().filter(|folder| !own.contains(&folder.id.as_str()) && !gone_now.contains(&folder.id)).collect();
    let fresh: Vec<bool> = folders.iter().map(|folder| read_header(&folder.path).is_some_and(|header| now.saturating_sub(header.tai_timestamp_nanoseconds) < FRESH_NANOSECONDS)).collect();
    // Ask the hops on a few threads, each folder once; what is not back at the deadline stays out (file comment).
    let folders = Arc::new(folders);
    let (sender, receiver) = mpsc::channel::<(usize, Option<Hop>)>();
    let next = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    for _ in 0..ASKERS.min(folders.len()) {
        let (folders, sender, next) = (folders.clone(), sender.clone(), next.clone());
        let _ = std::thread::Builder::new().name("graph-hops".into()).spawn(move || loop {
            let folder_index = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let Some(folder) = folders.get(folder_index) else { return };
            if sender.send((folder_index, wbs_plugin::path::hop(&folder.id))).is_err() {
                return;
            }
        });
    }
    drop(sender);
    let mut hops: Vec<Option<Option<Hop>>> = vec![None; folders.len()];
    let end = Instant::now() + DEADLINE;
    while let Some(left) = end.checked_duration_since(Instant::now()) {
        match receiver.recv_timeout(left) {
            Ok((folder_index, header)) => hops[folder_index] = Some(header),
            Err(_) => break,
        }
    }
    let mut others = Others::default();
    let mut gone = GONE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let gone = gone.get_or_insert_with(HashMap::new);
    for (folder_index, folder) in folders.iter().enumerate() {
        let answered = hops[folder_index].is_some();
        let hop = hops[folder_index].take().flatten();
        if !fresh[folder_index] && hop.is_none() {
            // no writer and no hop: gone; an ask still out says nothing yet
            if answered {
                gone.insert(folder.id.clone(), Instant::now());
            }
            continue;
        }
        others.flows.push(flow_of(folder, now));
        others.hops.insert(folder.id.clone(), hop);
    }
    others
}

/// Gives each folder of `home` that has a flow_def.json with a flow id, sorted by id.
/// Why: `other_flows` walks them.
fn folders(home: &Path) -> Vec<Folder> {
    let Ok(entries) = std::fs::read_dir(home) else { return Vec::new() };
    let mut found: Vec<Folder> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            let definition: Value = serde_json::from_slice(&std::fs::read(path.join("flow_def.json")).ok()?).ok()?;
            let id = definition["flow_id"].as_str()?.to_string();
            Some(Folder { id, definition, path })
        })
        .collect();
    found.sort_by(|first, second| first.id.cmp(&second.id));
    found
}

/// Gives the flow of folder `folder` in the form of the rings reply. `now` is the TAI time in nanoseconds.
///
/// Why: `other_flows` calls it for each folder that is a flow (see the file comment).
fn flow_of(folder: &Folder, now: u64) -> Value {
    let header = read_header(&folder.path);
    let fresh = header.as_ref().is_some_and(|ring_header| now.saturating_sub(ring_header.tai_timestamp_nanoseconds) < FRESH_NANOSECONDS);
    let channel_count = folder.definition["channel_count"].as_u64().unwrap_or(1).max(1) as usize;
    let levels = header.as_ref().filter(|_| fresh).and_then(|_| levels(folder)).unwrap_or_else(|| vec![(-120.0, -120.0); channel_count]);
    json!({
        "flow_id": folder.id,
        "label": folder.definition.get("label").cloned().unwrap_or(json!(folder.id)),
        "channel_count": channel_count,
        "write_seq": header.map_or(0, |ring_header| ring_header.write_sequence),
        "channels": levels.iter().map(|(peak, rms)| json!({"peak_db": peak, "rms_db": rms})).collect::<Vec<_>>(),
        "rack": "other",
    })
}

/// Reads the ring.header of the folder `path`. None: no ring (an unborn flow) or not a Ward-Beck ring.
/// Why: the header tells if a writer is there (its time) and gives the write_seq for the stall test (faults.rs).
fn read_header(path: &Path) -> Option<wbs_mxl::RingHeader> {
    use std::io::Read;
    let mut bytes = [0u8; HEADER_SIZE];
    std::fs::File::open(path.join("ring.header")).ok()?.read_exact(&mut bytes).ok()?;
    let header = unpack_header(&bytes);
    (header.magic == HEADER_MAGIC && header.buffer_length > 0).then_some(header)
}

/// Gives the peak and the RMS (in dBFS, decibels relative to full scale) of each channel over the last `TAIL` frames
/// of the ring of `folder`.
/// Why: the map shows the level of each node, and the faults (faults.rs) compare levels up and down the path.
fn levels(folder: &Folder) -> Option<Vec<(f64, f64)>> {
    let label = folder.definition["label"].as_str().unwrap_or(&folder.id);
    let external = ExternalFlow::native(&folder.id, label, "", folder.path.clone())?;
    let head = wbs_mxl::facts_only(|| external.write_head())?;
    let frame_count = TAIL.min(external.buffer_length);
    let start = (head + external.buffer_length - frame_count) % external.buffer_length.max(1);
    // A look only: the map of the signal path keeps no writer at work (Ward-Beck-Audio-Tap#38).
    wbs_mxl::facts_only(|| Some(external.read_planar(start, frame_count).iter().map(|channel| peak_rms(channel)).collect()))
}

/// Gives the peak and the RMS of `samples` in dBFS (-120 for silence). Why: the same scale as the engine's meters.
fn peak_rms(samples: &[f32]) -> (f64, f64) {
    let decibels_of = |value: f64| if value > 1e-6 { (20.0 * value.log10()).max(-120.0) } else { -120.0 };
    let peak = samples.iter().fold(0.0f32, |maximum, value| maximum.max(value.abs())) as f64;
    let rms = if samples.is_empty() { 0.0 } else { (samples.iter().map(|value| (*value as f64) * (*value as f64)).sum::<f64>() / samples.len() as f64).sqrt() };
    (decibels_of(peak), decibels_of(rms))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A full-scale square is 0 dBFS peak and RMS; silence is -120.
    #[test]
    fn peak_and_rms_in_dbfs() {
        let square: Vec<f32> = (0..480).map(|sample_index| if sample_index % 2 == 0 { 1.0 } else { -1.0 }).collect();
        let (peak, rms) = peak_rms(&square);
        assert!(peak.abs() < 1e-9 && rms.abs() < 1e-9, "{peak} {rms}");
        assert_eq!(peak_rms(&[0.0; 64]), (-120.0, -120.0));
        let (peak, _) = peak_rms(&[0.5; 8]);
        assert!((peak + 6.0206).abs() < 1e-3, "{peak}");
    }

    /// A folder's flow has its level and write_seq from its ring; the folders come sorted by id.
    #[test]
    fn a_folder_gives_its_flow_with_level() {
        let base = std::env::temp_dir().join(format!("wbs-graph-racks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let now = wbs_common::current_tai_nanoseconds();
        let make = |id: &str, tai: u64| -> Folder {
            let path = base.join(id);
            std::fs::create_dir_all(&path).unwrap();
            let definition = json!({"flow_id": id, "label": id.to_uppercase(), "channel_count": 1});
            std::fs::write(path.join("flow_def.json"), definition.to_string()).unwrap();
            std::fs::write(path.join("ring.header"), wbs_mxl::pack_header(100, 7, tai, 0, 0, 256, 48000, 1, 4800)).unwrap();
            let data: Vec<u8> = (0..4800).flat_map(|_| 0.5f32.to_le_bytes()).collect();
            std::fs::write(path.join("ring.data"), data).unwrap();
            Folder { id: id.into(), definition, path }
        };
        let live = flow_of(&make("wbs-graph-racks-live", now), now);
        assert_eq!((live["write_seq"].as_u64(), live["label"].as_str()), (Some(7), Some("WBS-GRAPH-RACKS-LIVE")));
        assert!((live["channels"][0]["peak_db"].as_f64().unwrap() + 6.02).abs() < 0.01, "{live}");
        assert!(!base.join("wbs-graph-racks-live/read.stamp").exists(), "the map is no reader: it keeps no writer at work");
        let old = flow_of(&make("wbs-graph-racks-gone", now - 3600 * 1_000_000_000), now);
        assert_eq!(old["channels"][0]["peak_db"], -120.0, "an old ring has no level now");
        assert_eq!(folders(&base).iter().map(|folder| folder.id.as_str()).collect::<Vec<_>>(), ["wbs-graph-racks-gone", "wbs-graph-racks-live"]);
        let _ = std::fs::remove_dir_all(&base);
    }
}
