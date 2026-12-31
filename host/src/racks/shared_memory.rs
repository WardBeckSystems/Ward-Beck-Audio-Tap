// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MXL (Media eXchange Layer) flows of the other processes, for a rack without the MXL engine: a finder (wbs_mxl::Locate) and a reader.
//!
//! Why: the audio between the racks already goes through the MXL rings in shared memory (/dev/shm/mxl). A rack module
//! (wbs_rackio::Reader) and a plugin (services::mxl().read_planar) read a flow of another rack straight from its ring:
//! no copy through the supervisor, no extra latency (docs/PROCESSES.md §4). In one process the engine (apps/mxl)
//! found these flows; in a rack without it, this file finds them by the same layout (the `data` header and the
//! `channels` ring, as wbs_mxl::ExternalFlow reads them).
//!
//! Why a separate file: finding and reading flows in shared memory is one job.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use wbs_mxl::{ExternalFlow, MxlFlow};

/// The time that a found flow stays in the cache. Why: the engine's finder keeps them 5 seconds too; a writer that restarts
/// can make a new ring.
const KEEP: Duration = Duration::from_secs(5);

/// Gives the flow folders under the MXL root (at most 4 domain levels): (folder, flow_def.json). Why: the finder and
/// `flow_ids` walk them.
fn flow_folders(base: &Path) -> Vec<(PathBuf, serde_json::Value)> {
    let mut out = Vec::new();
    let mut queue: Vec<(PathBuf, usize)> = vec![(base.to_path_buf(), 0)];
    while let Some((folder, depth)) = queue.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let definition_file = path.join("flow_def.json");
            if definition_file.is_file() {
                if let Some(definition) = std::fs::read(&definition_file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()) {
                    out.push((path, definition));
                }
            } else if depth < 4 {
                queue.push((path, depth + 1));
            }
        }
    }
    out
}

/// The walk of `flow_folders`, kept 1 second.
/// Why: a list of all flows asks for the facts of each one, and each look walked all folders: 400 flows read 160,000
/// files, half a second of one core each time (Ward-Beck-Audio-Tap#38). A flow that is not found is looked up again
/// after 1 second anyway, as the engine does (apps/mxl scan.rs).
fn flows_now(base: &Path) -> Arc<Vec<(PathBuf, serde_json::Value)>> {
    type Walk = (Instant, PathBuf, Arc<Vec<(PathBuf, serde_json::Value)>>);
    static WALK: Mutex<Option<Walk>> = Mutex::new(None);
    let mut walk = WALK.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    match walk.as_ref() {
        Some((walked_at, walked_base, flows)) if walked_at.elapsed() < Duration::from_secs(1) && walked_base == base => flows.clone(),
        _ => {
            let flows = Arc::new(flow_folders(base));
            *walk = Some((Instant::now(), base.to_path_buf(), flows.clone()));
            flows
        }
    }
}

/// Tells if the flow folder `folder` with `definition` is the flow `id` (by its flow_id, id or folder name).
/// Why: the writers name their folders `<id>` or `<id>.mxl-flow`.
fn is_flow(folder: &Path, definition: &serde_json::Value, id: &str) -> bool {
    let folder_name = folder.file_name().and_then(|name| name.to_str()).unwrap_or("");
    folder_name == id || folder_name.strip_suffix(".mxl-flow") == Some(id) || ["flow_id", "id"].iter().any(|key| definition[*key].as_str() == Some(id))
}

/// Opens the flow `id` from shared memory, if a writer has it: its facts from flow_def.json and the `data` header, or
/// from ring.header for a Ward-Beck ring of another rack (ExternalFlow::native).
/// Why: the same reading as the engine's external_flow, for a rack without the engine.
pub fn find(id: &str) -> Option<ExternalFlow> {
    static CACHE: OnceLock<Mutex<HashMap<String, (Instant, ExternalFlow)>>> = OnceLock::new();
    let cache = CACHE.get_or_init(Default::default);
    if let Some((found_at, flow)) = cache.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).get(id) {
        let born = flow.exists();
        if found_at.elapsed() < KEEP && (born || (found_at.elapsed() < Duration::from_secs(1) && flow.listed())) {
            if !born {
                // A look for the facts may have found it first: a reader still asks for its ring.
                wbs_mxl::want_remote(id);
            }
            return Some(flow.clone());
        }
    }
    let base = PathBuf::from(wbs_mxl::engine().shared_memory_base_folder());
    let home = wbs_mxl::engine().domain_id();
    let mut hits: Vec<(PathBuf, serde_json::Value)> = flows_now(&base).iter().filter(|(folder, definition)| is_flow(folder, definition, id)).cloned().collect();
    // The copy in the home domain first.
    hits.sort_by_key(|(folder, _)| !folder.to_string_lossy().contains(&home));
    let (folder, definition) = hits.into_iter().next()?;
    // A Ward-Beck ring of another rack.
    if !folder.join("data").exists() {
        let domain = folder.parent().and_then(|parent| parent.file_name()).and_then(|name| name.to_str()).unwrap_or("").to_string();
        let flow = match ExternalFlow::native(id, definition["label"].as_str().unwrap_or(id), &domain, folder.clone()) {
            Some(native) => native,
            None => {
                // Listed but unborn: ask its writer's process for its ring (rings on want across the processes), and
                // give its facts from the listing meanwhile (its reads give nothing until the ring is there).
                let unborn = ExternalFlow::unborn(id, &definition, &domain, folder)?;
                wbs_mxl::want_remote(id);
                unborn
            }
        };
        cache.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).insert(id.to_string(), (Instant::now(), flow.clone()));
        return Some(flow);
    }
    let mut header = vec![0u8; 0x90];
    std::fs::File::open(folder.join("data")).ok()?.read_exact(&mut header).ok()?;
    let word_at = |offset: usize| u32::from_le_bytes([header[offset], header[offset + 1], header[offset + 2], header[offset + 3]]) as usize;
    let number = |field: &serde_json::Value| field.as_u64().or_else(|| field["numerator"].as_u64());
    let flow = ExternalFlow {
        flow_id: id.to_string(),
        label: definition["label"].as_str().unwrap_or(id).to_string(),
        domain_id: folder.parent().and_then(|parent| parent.file_name()).and_then(|name| name.to_str()).unwrap_or("").to_string(),
        channel_count: number(&definition["channel_count"]).map(|count| count as usize).unwrap_or_else(|| word_at(0x88)).max(1),
        sample_rate: number(&definition["sample_rate"]).unwrap_or(48000) as u32,
        quantum: word_at(0x30).clamp(1, 48000),
        buffer_length: word_at(0x8C),
        folder,
    };
    if flow.buffer_length == 0 {
        return None;
    }
    cache.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).insert(id.to_string(), (Instant::now(), flow.clone()));
    Some(flow)
}

/// Gives the ids of all flows in shared memory (each id one time). Why: a stand-in Mxl lists them (the IS-07 signal
/// list).
pub fn flow_ids() -> Vec<String> {
    let base = PathBuf::from(wbs_mxl::engine().shared_memory_base_folder());
    let mut ids: Vec<String> = flows_now(&base).iter().filter_map(|(folder, definition)| definition["flow_id"].as_str().or(definition["id"].as_str()).map(String::from).or_else(|| folder.file_name().and_then(|name| name.to_str()).map(|name| name.trim_end_matches(".mxl-flow").to_string()))).collect();
    ids.sort();
    ids.dedup();
    ids
}

/// The finder of a rack without the engine: its own registered flows, and every other flow from shared memory.
/// Why: wbs_mxl::engine() answers with it, so wbs_rackio::Reader finds the flows of the other racks.
struct SharedMemoryLocate;

impl wbs_mxl::Locate for SharedMemoryLocate {
    fn shared_memory_base_folder(&self) -> String {
        wbs_common::shared_memory_base()
    }
    fn domain_id(&self) -> String {
        wbs_mxl::ENGINE_DOMAIN_ID.to_string()
    }
    fn flow(&self, flow_id: &str) -> Option<Arc<MxlFlow>> {
        wbs_mxl::registered_flows().into_iter().find(|flow| flow.flow_id == flow_id)
    }
    fn external_flow(&self, flow_id: &str) -> Option<ExternalFlow> {
        if self.flow(flow_id).is_some() {
            return None;
        }
        find(flow_id)
    }
    fn scan_all_domains(&self) -> serde_json::Value {
        serde_json::Value::Null
    }
    fn flow_ids(&self) -> Vec<String> {
        wbs_mxl::registered_flows().iter().map(|flow| flow.flow_id.clone()).collect()
    }
}

/// Gives the finder to wbs_mxl when no plugin of this rack gave one (the engine's rack gives its own first).
/// Why: child.rs calls it after the plug-in.
pub fn provide_home() {
    wbs_mxl::provide_home(Box::new(SharedMemoryLocate));
}
