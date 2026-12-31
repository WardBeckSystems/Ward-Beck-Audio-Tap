// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MXL (Media eXchange Layer) data flows: ANC (Ancillary data) (urn:x-nmos:format:data, video/smpte291) written and read grain by grain through the SDK (Software Development Kit).
//!
//! Why: the M5040T ANC chat room writes each talker's lines as an MXL flow, and a seat can listen to an MXL data
//! flow (ANC.WBSps.ca#1: "ANC being written and created as MXL flows"). The ANC crate reaches this file through
//! `services::mxl_sdk()` (data_write, data_flows, data_read), so it does not depend on this crate.
//!
//! A grain holds the RFC 8331 payload from its Length field on: the SDK does not store bytes 0 to 13 (the RTP (Real-time Transport Protocol)
//! header and the extended sequence number; MXL-SDK docs/Architecture.md, Ancillary Data). The rest of the 4096-byte
//! grain is zero. The flows are at 100 grains a second (TC100, the ANC rack's rate) in their own domain,
//! domain-wbs-anc, with 2 seconds of history.
//!
//! Why a separate file: the data flows are one job, apart from the audio copies (writer.rs) and the audio reader
//! (reader.rs). Unix only.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::sdk::{domain_of, instance};
use crate::writer::mxl_flow_id;

/// The domain of the data flows, under the MXL root. Why: they must not mix with the engine's audio domains.
pub const DATA_DOMAIN_FOLDER: &str = "domain-wbs-anc";

/// The grain rate: 100 a second (TC100). Why: the ANC rack sends one ST 2110-40 frame each 10 milliseconds at most.
const RATE: mxl::Rational = mxl::Rational { numerator: 100, denominator: 1 };

/// The history of the data domain, in nanoseconds: 2 seconds, so 400 grains of 4 kilobytes in each ring (libmxl keeps twice the history).
/// Why: the readers poll each 100 milliseconds; 2 seconds is plenty and keeps the shared memory small.
const HISTORY_NANOSECONDS: u64 = 2_000_000_000;

/// The most grains one read gives. Why: a reader that was away does not read a whole ring at once.
const MAXIMUM_GRAINS_READ: u64 = 200;

/// One data flow that this Tap writes: its id, the SDK writer, the last index written and the grain count.
struct DataWriter {
    id: String,
    label: String,
    writer: mxl::GrainWriter,
    instance_handle: mxl::MxlInstance,
    last: u64,
    grains: u64,
}

/// The data writers, by key. Why: a flow is made at its first write and kept.
fn writers() -> &'static Mutex<HashMap<String, DataWriter>> {
    static WRITERS: OnceLock<Mutex<HashMap<String, DataWriter>>> = OnceLock::new();
    WRITERS.get_or_init(Default::default)
}

/// Gives the folder of the data domain under the MXL root. Why: the writers make their flows there.
fn data_domain() -> PathBuf {
    PathBuf::from(wbs_common::shared_memory_base()).join(DATA_DOMAIN_FOLDER)
}

/// Gives the flow definition of an ANC data flow (NMOS (Networked Media Open Specifications) Flow, as the SDK's lib/tests/data/data_flow.json).
/// Why: the writer makes its flow from it, and the test checks it.
fn flow_definition(id: &str, label: &str, key: &str) -> Value {
    json!({
        "id": id,
        "description": format!("{label}: ANC (RFC 8331) written by the Ward-Beck Tap through the MXL SDK ({key})"),
        "tags": {"urn:x-nmos:tag:grouphint/v1.0": ["Ward-Beck:ANC"]},
        "format": "urn:x-nmos:format:data",
        "label": label,
        "parents": [],
        "media_type": "video/smpte291",
        "grain_rate": {"numerator": RATE.numerator, "denominator": RATE.denominator},
    })
}

/// Writes one grain of the flow of `key` in the data domain. See `write_in`. Why: `services::MxlSdk::data_write`.
pub fn data_write(key: &str, label: &str, grain: &[u8]) -> Result<String, String> {
    write_in(&data_domain(), key, label, grain)
}

/// Writes one grain of the flow of `key` in the domain `domain`: the flow is made at the first write (its id made from
/// the key), the grain goes at the current index (or the next one after the last grain), the rest of the grain is
/// zero, and all its slices are committed. Gives the flow id.
///
/// Why: the chat room writes one grain for each frame that it sends or hears. The test writes in a domain of its own.
pub(crate) fn write_in(domain: &Path, key: &str, label: &str, grain: &[u8]) -> Result<String, String> {
    let mut writers_by_key = writers().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let writer_key = format!("{}|{key}", domain.display());
    if !writers_by_key.contains_key(&writer_key) {
        let _ = std::fs::create_dir_all(domain);
        let options = domain.join("options.json");
        if !options.exists() {
            let _ = std::fs::write(&options, json!({"urn:x-mxl:option:history_duration/v1.0": HISTORY_NANOSECONDS}).to_string());
        }
        let instance_handle = instance(domain).ok_or_else(|| format!("NO SDK: {}", crate::sdk::load_error()))?;
        let id = mxl_flow_id(&format!("anc-data:{key}"));
        let definition = flow_definition(&id, label, key);
        let writer = instance_handle
            .create_flow_writer(&definition.to_string(), None)
            .and_then(|(flow_writer, _, _)| flow_writer.to_grain_writer())
            .map_err(|error| format!("cannot make the data flow {id}: {error}"))?;
        wbs_log::information("MXL", &format!("MXL data flow: {label} → {id} ({})", domain.display()));
        writers_by_key.insert(writer_key.clone(), DataWriter { id, label: label.to_string(), writer, instance_handle, last: 0, grains: 0 });
    }
    let data_writer = writers_by_key.get_mut(&writer_key).ok_or("no writer")?;
    let index = data_writer.instance_handle.get_current_index(&RATE).max(data_writer.last + 1);
    let mut access = data_writer.writer.open_grain(index).map_err(|error| format!("open grain {index}: {error}"))?;
    let payload = access.payload_mut();
    let used_bytes = grain.len().min(payload.len());
    payload[..used_bytes].copy_from_slice(&grain[..used_bytes]);
    payload[used_bytes..].fill(0);
    let slices = access.total_slices();
    access.commit(slices).map_err(|error| format!("commit grain {index}: {error}"))?;
    data_writer.last = index;
    data_writer.grains += 1;
    Ok(data_writer.id.clone())
}

/// Gives the data flows that this Tap writes: key, flow, label, grains. Why: GET /api/mxlsdk shows them.
pub fn written() -> Value {
    let writers_by_key = writers().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut entries: Vec<Value> = writers_by_key
        .iter()
        .map(|(key, data_writer)| json!({"key": key.rsplit('|').next().unwrap_or(key), "flow": data_writer.id, "label": data_writer.label, "grains": data_writer.grains}))
        .collect();
    entries.sort_by(|first, second| first["key"].as_str().cmp(&second["key"].as_str()));
    Value::Array(entries)
}

/// Gives the ANC data flows (media_type video/smpte291) under the MXL root, at most three levels down:
/// [{id, label, domain}]. It reads only the flow_def.json files. Why: `services::MxlSdk::data_flows`.
pub fn data_flows() -> Vec<Value> {
    flows_under(Path::new(&wbs_common::shared_memory_base()))
}

/// Gives the ANC data flows under `root` (see `data_flows`). Why: the test looks in a folder of its own.
pub(crate) fn flows_under(root: &Path) -> Vec<Value> {
    let mut flows = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    for _depth in 0..3 {
        let mut next = Vec::new();
        for folder in folders {
            let Ok(entries) = std::fs::read_dir(&folder) else { continue };
            for entry in entries.flatten() {
                let path = entry.path();
                if !path.is_dir() {
                    continue;
                }
                if path.extension().is_some_and(|extension| extension == "mxl-flow") {
                    let Some(definition) = std::fs::read(path.join("flow_def.json")).ok().and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok()) else { continue };
                    if definition["media_type"] != "video/smpte291" {
                        continue;
                    }
                    let id = definition["id"].as_str().map(String::from).unwrap_or_else(|| path.file_stem().unwrap_or_default().to_string_lossy().into_owned());
                    let domain = folder.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                    flows.push(json!({"id": id, "label": definition["label"].as_str().unwrap_or(&id), "domain": domain}));
                } else {
                    next.push(path);
                }
            }
        }
        folders = next;
    }
    flows.sort_by(|first, second| first["label"].as_str().cmp(&second["label"].as_str()));
    flows
}

/// One open grain reader and when it was opened. Why: a reader opens once and reads many times.
struct DataReader {
    reader: mxl::GrainReader,
    opened: Instant,
}

/// The open grain readers, by flow id. Why: see DataReader.
fn readers() -> &'static Mutex<HashMap<String, DataReader>> {
    static READERS: OnceLock<Mutex<HashMap<String, DataReader>>> = OnceLock::new();
    READERS.get_or_init(Default::default)
}

/// Gives the bytes of a grain that its RFC 8331 header uses: the 6 header bytes (Length, ANC_Count, F) and Length
/// bytes of ANC packets. Why: a read gives only these, not the zeros to 4096 bytes (a call between the Tap's
/// processes carries them as text).
fn used(grain: &[u8]) -> usize {
    (6 + u16::from_be_bytes([grain[0], grain[1]]) as usize).min(grain.len())
}

/// Reads the grains of a data flow after `after`. See `read_in`. Why: `services::MxlSdk::data_read`.
pub fn data_read(flow_id: &str, after: u64) -> Result<(u64, Vec<Vec<u8>>), String> {
    let domain = domain_of(flow_id).ok_or_else(|| format!("no MXL flow {flow_id} on this machine"))?;
    read_in(&domain, flow_id, after)
}

/// Reads the grains of the data flow `flow_id` in domain `domain` with an index after `after`, up to the head (at most
/// 200), each cut to the bytes that its header uses. `after` = 0: none, only the head index. An index whose ring slot holds another grain (not written, or
/// already written over) gives nothing. A grain marked invalid gives nothing. A reader opens again after an error or
/// after 30 seconds, so a flow made again is found.
///
/// Why: a chat seat polls its talker's MXL flow each 100 milliseconds.
pub(crate) fn read_in(domain: &Path, flow_id: &str, after: u64) -> Result<(u64, Vec<Vec<u8>>), String> {
    let mut readers_by_flow = readers().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if readers_by_flow.get(flow_id).is_none_or(|data_reader| data_reader.opened.elapsed() > Duration::from_secs(30)) {
        readers_by_flow.remove(flow_id);
        let instance_handle = instance(domain).ok_or_else(|| format!("NO SDK: {}", crate::sdk::load_error()))?;
        let reader = instance_handle
            .create_flow_reader(flow_id)
            .and_then(|data_reader| data_reader.to_grain_reader())
            .map_err(|error| format!("cannot read the data flow {flow_id}: {error}"))?;
        readers_by_flow.insert(flow_id.to_string(), DataReader { reader, opened: Instant::now() });
    }
    let data_reader = readers_by_flow.get(flow_id).ok_or("no reader")?;
    let head = match data_reader.reader.get_runtime_info() {
        Ok(index) => index.headIndex,
        Err(error) => {
            readers_by_flow.remove(flow_id);
            return Err(format!("data flow {flow_id}: {error}"));
        }
    };
    if after == 0 || head <= after {
        return Ok((head.max(after), Vec::new()));
    }
    let first = (after + 1).max(head.saturating_sub(MAXIMUM_GRAINS_READ - 1));
    let mut grains = Vec::new();
    for index in first..=head {
        if let Ok(grain) = data_reader.reader.get_grain_non_blocking(index) {
            if grain.index == index && grain.flags & 1 == 0 && grain.payload.len() >= 6 {
                grains.push(grain.payload[..used(grain.payload)].to_vec());
            }
        }
    }
    Ok((head, grains))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Writes ANC grains into a data flow in a domain of the test's own and reads them back through the SDK.
    /// It skips (passes) when libmxl does not load: build it with linux/build-mxl-sdk.sh, and give its path in
    /// WBS_MXL_SO (WBS_MXL_SO=$PWD/MXL-SDK/build/Linux-Clang-Release/lib/libmxl.so cargo test -p wbs-mxl-sdk).
    #[test]
    fn an_anc_grain_written_is_read_back() {
        if crate::sdk::api().is_none() {
            eprintln!("libmxl not loaded: skipped ({})", crate::sdk::load_error());
            return;
        }
        let root = std::env::temp_dir().join(format!("wbs-mxl-data-test-{}", std::process::id()));
        let domain = root.join("domain-test");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&domain).unwrap();
        // An RFC 8331 payload from the Length field: length 8, one packet, field 0, then 8 bytes of packet.
        let first_grain = [0u8, 8, 1, 0, 0, 0, 0x11, 0x22, 0x33, 0x44, 0x55, 0x66, 0x77, 0x88];
        let id = write_in(&domain, "test-room:me", "M5040T TEST", &first_grain).unwrap();
        assert_eq!(id, mxl_flow_id("anc-data:test-room:me"), "a fixed id from the key");
        let definition: Value = serde_json::from_slice(&std::fs::read(domain.join(format!("{id}.mxl-flow")).join("flow_def.json")).unwrap()).unwrap();
        assert_eq!((definition["format"].as_str(), definition["media_type"].as_str()), (Some("urn:x-nmos:format:data"), Some("video/smpte291")));
        let listed = flows_under(&root);
        assert_eq!(listed.len(), 1);
        assert_eq!((listed[0]["id"].as_str(), listed[0]["label"].as_str(), listed[0]["domain"].as_str()), (Some(id.as_str()), Some("M5040T TEST"), Some("domain-test")));
        // The first read gives only the head; the next reads give the grains after it.
        let (head, none) = read_in(&domain, &id, 0).unwrap();
        assert!(head > 0 && none.is_empty());
        let mut second_grain = first_grain;
        second_grain[6] = 0x99;
        assert_eq!(write_in(&domain, "test-room:me", "M5040T TEST", &second_grain).unwrap(), id, "the same flow");
        write_in(&domain, "test-room:me", "M5040T TEST", &first_grain).unwrap();
        let (second_head, got) = read_in(&domain, &id, head).unwrap();
        assert!(second_head > head);
        assert_eq!(got.len(), 2, "two grains after the head");
        assert_eq!(got[0], second_grain, "the grain as written, cut to its Length");
        assert_eq!(got[1], first_grain);
        assert!(read_in(&domain, &id, second_head).unwrap().1.is_empty(), "nothing new");
        writers().lock().unwrap().retain(|key, _| !key.starts_with(&domain.display().to_string()));
        readers().lock().unwrap().remove(&id);
        let _ = std::fs::remove_dir_all(&root);
    }
}
