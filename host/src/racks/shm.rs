// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MXL flows of the other processes, for a rack without the MXL engine: a finder (wbs_mxl::Locate) and a reader.
//!
//! Why: the audio between the racks already goes through the MXL rings in shared memory (/dev/shm/mxl). A rack module
//! (wbs_rackio::Reader) and a plugin (services::mxl().read_planar) read a flow of another rack straight from its ring:
//! no copy through the supervisor, no extra latency (docs/PROCESSES.md §4). In one process the engine (apps/mxl)
//! found these flows; in a rack without it, this file finds them by the same layout (the `data` header and the
//! `channels` ring, as wbs_mxl::ExtFlow reads them).
//!
//! Why a separate file: finding and reading flows in shared memory is one job.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use wbs_mxl::{ExtFlow, MxlFlow};

/// The time that a found flow stays in the cache. Why: the engine's finder keeps them 5 s too; a writer that restarts
/// can make a new ring.
const KEEP: Duration = Duration::from_secs(5);

/// Gives the flow folders under the MXL root (max. 4 domain levels): (folder, flow_def.json). Why: the finder and
/// `flow_ids` walk them.
fn flow_dirs(base: &Path) -> Vec<(PathBuf, serde_json::Value)> {
    let mut out = Vec::new();
    let mut queue: Vec<(PathBuf, usize)> = vec![(base.to_path_buf(), 0)];
    while let Some((dir, depth)) = queue.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            let p = e.path();
            if !p.is_dir() {
                continue;
            }
            let def = p.join("flow_def.json");
            if def.is_file() {
                if let Some(v) = std::fs::read(&def).ok().and_then(|b| serde_json::from_slice(&b).ok()) {
                    out.push((p, v));
                }
            } else if depth < 4 {
                queue.push((p, depth + 1));
            }
        }
    }
    out
}

/// The walk of `flow_dirs`, kept 1 s.
/// Why: a list of all flows asks for the facts of each one, and each look walked all folders: 400 flows read 160,000
/// files, half a second of one core each time (Ward-Beck-Audio-Tap#38). A flow that is not found is looked up again
/// after 1 s anyway, as the engine does (apps/mxl scan.rs).
fn flows_now(base: &Path) -> Arc<Vec<(PathBuf, serde_json::Value)>> {
    type Walk = (Instant, PathBuf, Arc<Vec<(PathBuf, serde_json::Value)>>);
    static WALK: Mutex<Option<Walk>> = Mutex::new(None);
    let mut w = WALK.lock().unwrap_or_else(|e| e.into_inner());
    match w.as_ref() {
        Some((t, b, v)) if t.elapsed() < Duration::from_secs(1) && b == base => v.clone(),
        _ => {
            let v = Arc::new(flow_dirs(base));
            *w = Some((Instant::now(), base.to_path_buf(), v.clone()));
            v
        }
    }
}

/// Tells if the flow folder `dir` with `def` is the flow `id` (by its flow_id, id or folder name).
/// Why: the writers name their folders `<id>` or `<id>.mxl-flow`.
fn is_flow(dir: &Path, def: &serde_json::Value, id: &str) -> bool {
    let folder = dir.file_name().and_then(|f| f.to_str()).unwrap_or("");
    folder == id || folder.strip_suffix(".mxl-flow") == Some(id) || ["flow_id", "id"].iter().any(|k| def[*k].as_str() == Some(id))
}

/// Opens the flow `id` from shared memory, if a writer has it: its facts from flow_def.json and the `data` header, or
/// from ring.header for a Ward-Beck ring of another rack (ExtFlow::native).
/// Why: the same reading as the engine's external_flow, for a rack without the engine.
pub fn find(id: &str) -> Option<ExtFlow> {
    static CACHE: OnceLock<Mutex<HashMap<String, (Instant, ExtFlow)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some((t, f)) = cache.lock().unwrap_or_else(|e| e.into_inner()).get(id) {
        let born = f.exists();
        if t.elapsed() < KEEP && (born || (t.elapsed() < Duration::from_secs(1) && f.listed())) {
            if !born {
                // A look for the facts may have found it first: a reader still asks for its ring.
                wbs_mxl::want_remote(id);
            }
            return Some(f.clone());
        }
    }
    let base = PathBuf::from(wbs_mxl::engine().shm_base_dir());
    let home = wbs_mxl::engine().domain_id();
    let mut hits: Vec<(PathBuf, serde_json::Value)> = flows_now(&base).iter().filter(|(d, v)| is_flow(d, v, id)).cloned().collect();
    // The copy in the home domain first.
    hits.sort_by_key(|(d, _)| !d.to_string_lossy().contains(&home));
    let (dir, def) = hits.into_iter().next()?;
    // A Ward-Beck ring of another rack.
    if !dir.join("data").exists() {
        let dom = dir.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or("").to_string();
        let f = match ExtFlow::native(id, def["label"].as_str().unwrap_or(id), &dom, dir.clone()) {
            Some(f) => f,
            None => {
                // Listed but unborn: ask its writer's process for its ring (rings on want across the processes), and
                // give its facts from the listing meanwhile (its reads give nothing until the ring is there).
                let f = ExtFlow::unborn(id, &def, &dom, dir)?;
                wbs_mxl::want_remote(id);
                f
            }
        };
        cache.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_string(), (Instant::now(), f.clone()));
        return Some(f);
    }
    let mut hdr = vec![0u8; 0x90];
    std::fs::File::open(dir.join("data")).ok()?.read_exact(&mut hdr).ok()?;
    let u32_at = |o: usize| u32::from_le_bytes([hdr[o], hdr[o + 1], hdr[o + 2], hdr[o + 3]]) as usize;
    let num = |v: &serde_json::Value| v.as_u64().or_else(|| v["numerator"].as_u64());
    let f = ExtFlow {
        flow_id: id.to_string(),
        label: def["label"].as_str().unwrap_or(id).to_string(),
        domain_id: dir.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()).unwrap_or("").to_string(),
        channel_count: num(&def["channel_count"]).map(|n| n as usize).unwrap_or_else(|| u32_at(0x88)).max(1),
        sample_rate: num(&def["sample_rate"]).unwrap_or(48000) as u32,
        quantum: u32_at(0x30).clamp(1, 48000),
        buffer_length: u32_at(0x8C),
        dir,
    };
    if f.buffer_length == 0 {
        return None;
    }
    cache.lock().unwrap_or_else(|e| e.into_inner()).insert(id.to_string(), (Instant::now(), f.clone()));
    Some(f)
}

/// Gives the ids of all flows in shared memory (each id one time). Why: a stand-in Mxl lists them (IS-07 SIG).
pub fn flow_ids() -> Vec<String> {
    let base = PathBuf::from(wbs_mxl::engine().shm_base_dir());
    let mut ids: Vec<String> = flows_now(&base).iter().filter_map(|(d, v)| v["flow_id"].as_str().or(v["id"].as_str()).map(String::from).or_else(|| d.file_name().and_then(|n| n.to_str()).map(|n| n.trim_end_matches(".mxl-flow").to_string()))).collect();
    ids.sort();
    ids.dedup();
    ids
}

/// The finder of a rack without the engine: its own registered flows, and every other flow from shared memory.
/// Why: wbs_mxl::engine() answers with it, so wbs_rackio::Reader finds the flows of the other racks.
struct ShmLocate;

impl wbs_mxl::Locate for ShmLocate {
    fn shm_base_dir(&self) -> String {
        wbs_common::shm_base()
    }
    fn domain_id(&self) -> String {
        wbs_mxl::ENGINE_DOMAIN_ID.to_string()
    }
    fn flow(&self, flow_id: &str) -> Option<Arc<MxlFlow>> {
        wbs_mxl::registered_flows().into_iter().find(|f| f.flow_id == flow_id)
    }
    fn external_flow(&self, flow_id: &str) -> Option<ExtFlow> {
        if self.flow(flow_id).is_some() {
            return None;
        }
        find(flow_id)
    }
    fn scan_all_domains(&self) -> serde_json::Value {
        serde_json::Value::Null
    }
    fn flow_ids(&self) -> Vec<String> {
        wbs_mxl::registered_flows().iter().map(|f| f.flow_id.clone()).collect()
    }
}

/// Gives the finder to wbs_mxl when no plugin of this rack gave one (the engine's rack gives its own first).
/// Why: child.rs calls it after the plug-in.
pub fn provide_home() {
    wbs_mxl::provide_home(Box::new(ShmLocate));
}
