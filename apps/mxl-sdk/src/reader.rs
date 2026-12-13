// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MXL reader: an SDK samples reader for each flow, and the compare of the two readers.
//!
//! Why a separate file: the reader is one job, apart from the load of libmxl (sdk.rs) and the writer (writer.rs).
//! sdk.rs re-exports `reader` and `compare`. Users: lib.rs (the `services::MxlSdk` service and GET
//! /api/mxlsdk/compare). Unix only.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use wbs_plugin::services::{self, FlowInfo};

use crate::sdk::{api, domain_of, instance};

/// The MXL reader of one flow: the SDK samples reader, the flow's facts, and when it was opened.
///
/// Why: the engine reads the flows of other writers through it when the MXL reader is in use.
pub struct Reader {
    samples: Mutex<mxl::SamplesReader>,
    info: FlowInfo,
    opened: Instant,
}

impl Reader {
    /// Gives the flow's facts. Why: the engine sizes its reads with them.
    pub fn info(&self) -> FlowInfo {
        self.info.clone()
    }

    /// Gives the flow's head: the index after the last committed sample (libmxl's headIndex).
    ///
    /// Why: the compare shows it, and `write_head` makes the ring position from it.
    pub fn head_index(&self) -> Option<u64> {
        let r = self.samples.lock().unwrap_or_else(|e| e.into_inner());
        r.get_runtime_info().ok().map(|i| i.headIndex)
    }

    /// Gives the head as a ring position (headIndex modulo the ring length), as the WBS reader gives it.
    ///
    /// Why: the engine reads both readers with the same ring positions.
    pub fn write_head(&self) -> Option<usize> {
        Some((self.head_index()? % self.info.buffer_length as u64) as usize)
    }

    /// Reads `count` samples of each channel from ring position `start`. The ring position becomes an index (the
    /// head's index less its distance back to `start`). The read uses mxlFlowReaderGetSamplesNonBlocking.
    /// Samples that libmxl does not give (too old, not written yet) are silence, as in the WBS reader.
    ///
    /// Why: the engine reads both readers with the same call (ring position and count).
    pub fn read_planar(&self, start: usize, count: usize) -> Vec<Vec<f32>> {
        let n = self.info.channel_count;
        let l = self.info.buffer_length as u64;
        let silent = || vec![vec![0.0f32; count]; n];
        let r = self.samples.lock().unwrap_or_else(|e| e.into_inner());
        let Ok(rt) = r.get_runtime_info() else { return silent() };
        let head = rt.headIndex;
        let back = ((head % l) + l - (start as u64 % l)) % l;
        let Some(first) = head.checked_sub(back) else { return silent() };
        let end = (first + count as u64).min(head);
        let got = end.saturating_sub(first) as usize;
        if got == 0 {
            return silent();
        }
        match r.get_samples_non_blocking(end, got) {
            Ok(data) => (0..n)
                .map(|ch| {
                    let mut out = Vec::with_capacity(count);
                    if let Ok((a, b)) = data.channel_data(ch) {
                        for bytes in [a, b] {
                            out.extend(bytes.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])));
                        }
                    }
                    out.resize(count, 0.0);
                    out
                })
                .collect(),
            Err(_) => silent(),
        }
    }
}

/// The open MXL readers, by flow id. Why: a reader opens one time and is used for many reads.
fn readers() -> &'static Mutex<HashMap<String, Arc<Reader>>> {
    static R: OnceLock<Mutex<HashMap<String, Arc<Reader>>>> = OnceLock::new();
    R.get_or_init(Default::default)
}

/// Gives the MXL reader of a flow. It opens the reader at the first use. After 5 s it opens the reader again.
///
/// Why: a flow that its writer made again gets a new reader within 5 s.
pub fn reader(flow_id: &str) -> Option<Arc<Reader>> {
    {
        let m = readers().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(r) = m.get(flow_id) {
            if r.opened.elapsed() < Duration::from_secs(5) {
                return Some(r.clone());
            }
        }
    }
    let r = open_reader(flow_id).map(Arc::new);
    let mut m = readers().lock().unwrap_or_else(|e| e.into_inner());
    match &r {
        Some(r) => {
            m.insert(flow_id.to_string(), r.clone());
        }
        None => {
            m.remove(flow_id);
        }
    }
    r
}

/// Opens the SDK reader of a flow and reads its facts. The label comes from flow_def.json (else the id).
///
/// Why: `reader` calls it at the first use and after 5 s.
fn open_reader(flow_id: &str) -> Option<Reader> {
    let dom = domain_of(flow_id)?;
    let inst = instance(&dom)?;
    let fr = inst.create_flow_reader(flow_id).ok()?;
    let info = fr.get_info().ok()?;
    let cont = *info.config.continuous().ok()?;
    let rate = info.config.common().grain_or_sample_rate();
    let label = std::fs::read_to_string(dom.join(format!("{flow_id}.mxl-flow")).join("flow_def.json"))
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.get("label").and_then(|l| l.as_str()).map(str::to_string))
        .unwrap_or_else(|| flow_id.to_string());
    let samples = fr.to_samples_reader().ok()?;
    Some(Reader {
        samples: Mutex::new(samples),
        info: FlowInfo {
            flow_id: flow_id.to_string(),
            label,
            domain_id: dom.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            channel_count: cont.channelCount as usize,
            sample_rate: (rate.numerator / rate.denominator.max(1)) as u32,
            quantum: info.config.common().max_commit_batch_size_hint().max(1) as usize,
            buffer_length: cont.bufferLength as usize,
        },
        opened: Instant::now(),
    })
}

/// Reads the same samples through both readers and gives the difference (equal samples, max. difference, match).
///
/// Why: the user tests the MXL reader against the WBS reader (GET /api/mxlsdk/compare).
pub fn compare(flow_id: &str, count: usize) -> Value {
    let wbs = services::mxl();
    let Some(r) = reader(flow_id) else {
        return json!({"flow": flow_id, "error": format!("the MXL reader cannot open it ({})",
            if api().is_some() { "not an MXL flow on this machine" } else { "NO SDK" })});
    };
    let Some(wi) = wbs.flow_info(flow_id) else {
        return json!({"flow": flow_id, "error": "the WBS reader cannot open it"});
    };
    // Read through the WBS reader itself (whichever reader is in use). Then read through the MXL reader at the
    // same ring position.
    let wbs_head = wbs.wbs_write_head(flow_id);
    let mxl_head = r.write_head();
    let Some(head) = wbs_head.or(mxl_head) else { return json!({"flow": flow_id, "error": "no head"}) };
    let l = wi.buffer_length.max(1);
    let start = (head + l - count.min(l)) % l;
    let a = wbs.wbs_read_planar(flow_id, start, count);
    let b = r.read_planar(start, count);
    let mut max_diff = 0.0f32;
    let mut equal = 0usize;
    let mut total = 0usize;
    for (ca, cb) in a.iter().zip(b.iter()) {
        for (x, y) in ca.iter().zip(cb.iter()) {
            let d = (x - y).abs();
            max_diff = max_diff.max(d);
            equal += usize::from(d == 0.0);
            total += 1;
        }
    }
    let peak = |v: &Vec<Vec<f32>>| v.iter().flatten().fold(0.0f32, |m, x| m.max(x.abs()));
    json!({
        "flow": flow_id,
        "count": count,
        "start": start,
        "in_play": if crate::reader_in_play() { "MXL" } else { "WBS" },
        "wbs": {"head": wbs_head, "channels": a.len(), "peak": peak(&a), "buffer_length": wi.buffer_length},
        "mxl": {"head": mxl_head, "head_index": r.head_index(), "channels": b.len(), "peak": peak(&b),
                "buffer_length": r.info.buffer_length},
        "samples": total,
        "equal": equal,
        "max_diff": max_diff,
        "match": total > 0 && max_diff == 0.0,
    })
}
