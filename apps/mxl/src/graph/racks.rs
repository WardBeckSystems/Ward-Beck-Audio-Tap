// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The flows of the other processes on the signal map, when the Tap runs one process per rack (WBS_PROCESSES=racks).
//!
//! Why a separate file: in one process the engine holds every flow and its meter. In a split Tap the engine's process
//! holds only its own; the flows of the other racks are only rings in the home domain folder of the shared memory. Reading
//! them there (and their hops through the other processes) is a different job from the map itself (graph.rs). Users:
//! graph.rs (`graph` adds these flows to the rings reply before it builds the map). XTM #107.
//!
//! - A folder of the home domain that this process does not write is a flow of another process when:
//!   - its ring was written in the last `FRESH_NS` (a writer is there), or
//!   - a process gives its hop (`wbs_plugin::path::hop`, which asks the other racks).
//! - Any other folder is a ring left by a process that is gone: it is not on the map (one process does not show it
//!   either). It is not asked for again for `GONE_FOR` (each ask walks every rack).
//! - Its level is the peak and RMS of the last `TAIL` frames of its ring, read from the shared memory (no copy, no
//!   birth: reading the map does not make the ring of an unborn flow).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use wbs_mxl::{unpack_header, ExtFlow, HEADER_MAGIC, HEADER_SIZE};

/// A ring written this recently (TAI ns) has a writer now. Why: a ring left by a gone process keeps its last time.
const FRESH_NS: u64 = 10_000_000_000;
/// The frames at the end of the ring that give the level (50 ms at 48 kHz). Why: the bars and the faults need a level
/// now, not a waveform; a short read keeps the map cheap with some hundred flows.
const TAIL: usize = 2400;
/// How long a folder with no writer and no hop stays off the map before it is asked for again.
/// Why: a hop that no rack gives costs one ask to each rack.
const GONE_FOR: Duration = Duration::from_secs(30);
/// The threads that ask the hops of the other processes at once. Why: each ask is a call to the supervisor; at one
/// at a time some hundred flows take seconds.
const ASKERS: usize = 8;

/// The folders found with no writer and no hop, and when. Why: see `GONE_FOR`.
static GONE: Mutex<Option<HashMap<String, Instant>>> = Mutex::new(None);

/// One folder of the home domain: its id, its listing (flow_def.json) and its folder.
struct Folder {
    id: String,
    def: Value,
    dir: PathBuf,
}

/// Gives the flows of the other processes in the form of the rings reply (`flow_id`, `label`, `channel_count`,
/// `write_seq`, `channels: [{peak_db, rms_db}]`, `rack: "other"`). `own` are the ids that this process already gave.
/// Empty in one process.
///
/// Why: graph.rs adds them, so that the map in racks mode has the same nodes as in one process.
pub(crate) fn other_flows(own: &[Value]) -> Vec<Value> {
    if wbs_plugin::process::rack().is_none() {
        return Vec::new();
    }
    let home = crate::engine().master_flow().flow_dir().to_string();
    let Some(home) = Path::new(&home).parent() else { return Vec::new() };
    let own: Vec<&str> = own.iter().filter_map(|f| f["flow_id"].as_str()).collect();
    let now = wbs_common::current_tai_ns();
    let gone_now: Vec<String> = {
        let mut g = GONE.lock().unwrap_or_else(|e| e.into_inner());
        let g = g.get_or_insert_with(HashMap::new);
        g.retain(|_, t| t.elapsed() < GONE_FOR);
        g.keys().cloned().collect()
    };
    let folders: Vec<Folder> = folders(home).into_iter().filter(|f| !own.contains(&f.id.as_str()) && !gone_now.contains(&f.id)).collect();
    // Ask the hops at once on a few threads: the answers stay 2 s in the host (racks/remote.rs), so `build` gets them
    // again at no cost.
    let mut out: Vec<Option<Value>> = Vec::with_capacity(folders.len());
    std::thread::scope(|s| {
        let chunk = folders.len().div_ceil(ASKERS).max(1);
        let jobs: Vec<_> = folders.chunks(chunk).map(|part| s.spawn(move || part.iter().map(|f| flow_of(f, now)).collect::<Vec<_>>())).collect();
        for j in jobs {
            out.extend(j.join().unwrap_or_default());
        }
    });
    let mut g = GONE.lock().unwrap_or_else(|e| e.into_inner());
    let g = g.get_or_insert_with(HashMap::new);
    folders
        .iter()
        .zip(out)
        .filter_map(|(f, v)| {
            if v.is_none() {
                g.insert(f.id.clone(), Instant::now());
            }
            v
        })
        .collect()
}

/// Gives each folder of `home` that has a flow_def.json with a flow id, sorted by id.
/// Why: `other_flows` walks them.
fn folders(home: &Path) -> Vec<Folder> {
    let Ok(rd) = std::fs::read_dir(home) else { return Vec::new() };
    let mut v: Vec<Folder> = rd
        .flatten()
        .filter_map(|e| {
            let dir = e.path();
            let def: Value = serde_json::from_slice(&std::fs::read(dir.join("flow_def.json")).ok()?).ok()?;
            let id = def["flow_id"].as_str()?.to_string();
            Some(Folder { id, def, dir })
        })
        .collect();
    v.sort_by(|a, b| a.id.cmp(&b.id));
    v
}

/// Gives the flow of folder `f` in the form of the rings reply, or None when no process writes it (see the file
/// comment). `now` is the TAI time in ns.
///
/// Why: `other_flows` calls it for each folder.
fn flow_of(f: &Folder, now: u64) -> Option<Value> {
    let header = read_header(&f.dir);
    let fresh = header.as_ref().is_some_and(|h| now.saturating_sub(h.tai_timestamp_ns) < FRESH_NS);
    if !fresh && wbs_plugin::path::hop(&f.id).is_none() {
        return None;
    }
    let chans = f.def["channel_count"].as_u64().unwrap_or(1).max(1) as usize;
    let levels = header.as_ref().filter(|_| fresh).and_then(|_| levels(f)).unwrap_or_else(|| vec![(-120.0, -120.0); chans]);
    Some(json!({
        "flow_id": f.id,
        "label": f.def.get("label").cloned().unwrap_or(json!(f.id)),
        "channel_count": chans,
        "write_seq": header.map_or(0, |h| h.write_seq),
        "channels": levels.iter().map(|(p, r)| json!({"peak_db": p, "rms_db": r})).collect::<Vec<_>>(),
        "rack": "other",
    }))
}

/// Reads the ring.header of the folder `dir`. None: no ring (an unborn flow) or not a Ward-Beck ring.
/// Why: the header tells if a writer is there (its time) and gives the write_seq for the stall test (faults.rs).
fn read_header(dir: &Path) -> Option<wbs_mxl::RingHeader> {
    use std::io::Read;
    let mut b = [0u8; HEADER_SIZE];
    std::fs::File::open(dir.join("ring.header")).ok()?.read_exact(&mut b).ok()?;
    let h = unpack_header(&b);
    (h.magic == HEADER_MAGIC && h.buffer_length > 0).then_some(h)
}

/// Gives the peak and the RMS (dBFS) of each channel over the last `TAIL` frames of the ring of `f`.
/// Why: the map shows the level of each node, and the faults (faults.rs) compare levels up and down the path.
fn levels(f: &Folder) -> Option<Vec<(f64, f64)>> {
    let label = f.def["label"].as_str().unwrap_or(&f.id);
    let ext = ExtFlow::native(&f.id, label, "", f.dir.clone())?;
    let head = ext.write_head()?;
    let n = TAIL.min(ext.buffer_length);
    let start = (head + ext.buffer_length - n) % ext.buffer_length.max(1);
    Some(ext.read_planar(start, n).iter().map(|ch| peak_rms(ch)).collect())
}

/// Gives the peak and the RMS of `x` in dBFS (-120 for silence). Why: the same scale as the engine's meters.
fn peak_rms(x: &[f32]) -> (f64, f64) {
    let db = |v: f64| if v > 1e-6 { (20.0 * v.log10()).max(-120.0) } else { -120.0 };
    let peak = x.iter().fold(0.0f32, |m, v| m.max(v.abs())) as f64;
    let rms = if x.is_empty() { 0.0 } else { (x.iter().map(|v| (*v as f64) * (*v as f64)).sum::<f64>() / x.len() as f64).sqrt() };
    (db(peak), db(rms))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A full-scale square is 0 dBFS peak and RMS; silence is -120.
    #[test]
    fn peak_and_rms_in_dbfs() {
        let sq: Vec<f32> = (0..480).map(|i| if i % 2 == 0 { 1.0 } else { -1.0 }).collect();
        let (p, r) = peak_rms(&sq);
        assert!(p.abs() < 1e-9 && r.abs() < 1e-9, "{p} {r}");
        assert_eq!(peak_rms(&[0.0; 64]), (-120.0, -120.0));
        let (p, _) = peak_rms(&[0.5; 8]);
        assert!((p + 6.0206).abs() < 1e-3, "{p}");
    }

    /// A folder whose ring was written now is a flow of another process, with its level and write_seq; a folder with
    /// an old ring and no hop is a ring left by a gone process, not a flow.
    #[test]
    fn fresh_rings_are_flows_and_old_rings_are_not() {
        let base = std::env::temp_dir().join(format!("wbs-graph-racks-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let now = wbs_common::current_tai_ns();
        let make = |id: &str, tai: u64| -> Folder {
            let dir = base.join(id);
            std::fs::create_dir_all(&dir).unwrap();
            let def = json!({"flow_id": id, "label": id.to_uppercase(), "channel_count": 1});
            std::fs::write(dir.join("flow_def.json"), def.to_string()).unwrap();
            std::fs::write(dir.join("ring.header"), wbs_mxl::pack_header(100, 7, tai, 0, 0, 256, 48000, 1, 4800)).unwrap();
            let data: Vec<u8> = (0..4800).flat_map(|_| 0.5f32.to_le_bytes()).collect();
            std::fs::write(dir.join("ring.data"), data).unwrap();
            Folder { id: id.into(), def, dir }
        };
        let live = flow_of(&make("wbs-graph-racks-live", now), now).expect("a fresh ring is a flow");
        assert_eq!((live["write_seq"].as_u64(), live["label"].as_str()), (Some(7), Some("WBS-GRAPH-RACKS-LIVE")));
        assert!((live["channels"][0]["peak_db"].as_f64().unwrap() + 6.02).abs() < 0.01, "{live}");
        assert!(flow_of(&make("wbs-graph-racks-gone", now - 3600 * 1_000_000_000), now).is_none());
        assert_eq!(folders(&base).iter().map(|f| f.id.as_str()).collect::<Vec<_>>(), ["wbs-graph-racks-gone", "wbs-graph-racks-live"]);
        let _ = std::fs::remove_dir_all(&base);
    }
}
