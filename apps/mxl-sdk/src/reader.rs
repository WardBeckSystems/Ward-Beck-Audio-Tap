// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MXL (Media eXchange Layer) reader: an SDK (Software Development Kit) samples reader for each flow, and the compare of the two readers.
//!
//! Why a separate file: the reader is one job, apart from the load of libmxl (sdk.rs) and the writer (writer.rs).
//! sdk.rs re-exports `reader` and `compare`. Users: lib.rs (the `services::MxlSdk` service and GET
//! /api/mxlsdk/compare). Unix only.

use serde_json::{json, Value};
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use wbs_plugin::services::{self, FlowInformation};

use crate::sdk::{api, domain_of, instance};

/// The MXL reader of one flow: the SDK samples reader, the flow's facts, and when it was opened.
///
/// Why: the engine reads the flows of other writers through it when the MXL reader is in use.
pub struct Reader {
    samples: Mutex<mxl::SamplesReader>,
    flow_information: FlowInformation,
    opened: Instant,
}

/// Gives the position of the sample `head` in a ring of `ring_length` samples (None: the ring has no length).
///
/// Why: the length comes from the header of a flow of another program, and a division by 0 ends the thread.
fn ring_position(head: u64, ring_length: usize) -> Option<usize> {
    head.checked_rem(ring_length as u64).map(|position| position as usize)
}

impl Reader {
    /// Gives the flow's facts. Why: the engine sizes its reads with them.
    pub fn flow_information(&self) -> FlowInformation {
        self.flow_information.clone()
    }

    /// Gives the flow's head: the index after the last committed sample (libmxl's headIndex).
    ///
    /// Why: the compare shows it, and `write_head` makes the ring position from it.
    pub fn head_index(&self) -> Option<u64> {
        let samples_reader = self.samples.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        samples_reader.get_runtime_info().ok().map(|runtime_information| runtime_information.headIndex)
    }

    /// Gives the head as a ring position (headIndex modulo the ring length), as the WBS (Ward-Beck Systems) reader gives it.
    ///
    /// Why: the engine reads both readers with the same ring positions.
    pub fn write_head(&self) -> Option<usize> {
        ring_position(self.head_index()?, self.flow_information.buffer_length)
    }

    /// Reads `count` samples of each channel from ring position `start`. The ring position becomes an index (the
    /// head's index less its distance back to `start`). The read uses mxlFlowReaderGetSamplesNonBlocking.
    /// Samples that libmxl does not give (too old, not written yet) are silence, as in the WBS reader.
    ///
    /// Why: the engine reads both readers with the same call (ring position and count).
    pub fn read_planar(&self, start: usize, count: usize) -> Vec<Vec<f32>> {
        let channel_count = self.flow_information.channel_count;
        let ring_length = self.flow_information.buffer_length as u64;
        let silent = || vec![vec![0.0f32; count]; channel_count];
        let samples_reader = self.samples.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let Ok(runtime_information) = samples_reader.get_runtime_info() else { return silent() };
        let head = runtime_information.headIndex;
        let Some(position) = ring_position(head, self.flow_information.buffer_length) else { return silent() };
        let back = (position as u64 + ring_length - (start as u64 % ring_length)) % ring_length;
        let Some(first) = head.checked_sub(back) else { return silent() };
        let end = (first + count as u64).min(head);
        let got = end.saturating_sub(first) as usize;
        if got == 0 {
            return silent();
        }
        match samples_reader.get_samples_non_blocking(end, got) {
            Ok(data) => (0..channel_count)
                .map(|channel| {
                    let mut samples = Vec::with_capacity(count);
                    if let Ok((first_part, second_part)) = data.channel_data(channel) {
                        for bytes in [first_part, second_part] {
                            samples.extend(bytes.chunks_exact(4).map(|sample_bytes| f32::from_le_bytes([sample_bytes[0], sample_bytes[1], sample_bytes[2], sample_bytes[3]])));
                        }
                    }
                    samples.resize(count, 0.0);
                    samples
                })
                .collect(),
            Err(_) => silent(),
        }
    }
}

/// The open MXL readers, by flow id. Why: a reader opens one time and is used for many reads.
fn readers() -> &'static Mutex<HashMap<String, Arc<Reader>>> {
    static READERS: OnceLock<Mutex<HashMap<String, Arc<Reader>>>> = OnceLock::new();
    READERS.get_or_init(Default::default)
}

/// Gives the MXL reader of a flow. It opens the reader at the first use. After 5 seconds it opens the reader again.
///
/// Why: a flow that its writer made again gets a new reader within 5 seconds.
pub fn reader(flow_id: &str) -> Option<Arc<Reader>> {
    {
        let readers_by_flow = readers().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(flow_reader) = readers_by_flow.get(flow_id) {
            if flow_reader.opened.elapsed() < Duration::from_secs(5) {
                return Some(flow_reader.clone());
            }
        }
    }
    let flow_reader = open_reader(flow_id).map(Arc::new);
    let mut readers_by_flow = readers().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    match &flow_reader {
        Some(flow_reader) => {
            readers_by_flow.insert(flow_id.to_string(), flow_reader.clone());
        }
        None => {
            readers_by_flow.remove(flow_id);
        }
    }
    flow_reader
}

/// Opens the SDK reader of a flow and reads its facts. The label comes from flow_def.json (else the id).
///
/// Why: `reader` calls it at the first use and after 5 seconds.
fn open_reader(flow_id: &str) -> Option<Reader> {
    let domain = domain_of(flow_id)?;
    let instance_handle = instance(&domain)?;
    let flow_reader = instance_handle.create_flow_reader(flow_id).ok()?;
    let flow_details = flow_reader.get_info().ok()?;
    let continuous = *flow_details.config.continuous().ok()?;
    let rate = flow_details.config.common().grain_or_sample_rate();
    let label = std::fs::read_to_string(domain.join(format!("{flow_id}.mxl-flow")).join("flow_def.json"))
        .ok()
        .and_then(|text| serde_json::from_str::<Value>(&text).ok())
        .and_then(|definition| definition.get("label").and_then(|label_value| label_value.as_str()).map(str::to_string))
        .unwrap_or_else(|| flow_id.to_string());
    let samples = flow_reader.to_samples_reader().ok()?;
    Some(Reader {
        samples: Mutex::new(samples),
        flow_information: FlowInformation {
            flow_id: flow_id.to_string(),
            label,
            domain_id: domain.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(),
            channel_count: continuous.channelCount as usize,
            sample_rate: (rate.numerator / rate.denominator.max(1)) as u32,
            quantum: flow_details.config.common().max_commit_batch_size_hint().max(1) as usize,
            buffer_length: continuous.bufferLength as usize,
        },
        opened: Instant::now(),
    })
}

/// Reads the same samples through both readers and gives the difference (equal samples, largest difference, match).
///
/// Why: the user tests the MXL reader against the WBS reader (GET /api/mxlsdk/compare).
pub fn compare(flow_id: &str, count: usize) -> Value {
    let wbs = services::mxl();
    let Some(mxl_reader) = reader(flow_id) else {
        return json!({"flow": flow_id, "error": format!("the MXL reader cannot open it ({})",
            if api().is_some() { "not an MXL flow on this machine" } else { "NO SDK" })});
    };
    let Some(wbs_information) = wbs.flow_information(flow_id) else {
        return json!({"flow": flow_id, "error": "the WBS reader cannot open it"});
    };
    // Read through the WBS reader itself (whichever reader is in use). Then read through the MXL reader at the
    // same ring position.
    let wbs_head = wbs.wbs_write_head(flow_id);
    let mxl_head = mxl_reader.write_head();
    let Some(head) = wbs_head.or(mxl_head) else { return json!({"flow": flow_id, "error": "no head"}) };
    let ring_length = wbs_information.buffer_length.max(1);
    let start = (head + ring_length - count.min(ring_length)) % ring_length;
    let wbs_samples = wbs.wbs_read_planar(flow_id, start, count);
    let mxl_samples = mxl_reader.read_planar(start, count);
    let mut maximum_difference = 0.0f32;
    let mut equal = 0usize;
    let mut total = 0usize;
    for (wbs_channel, mxl_channel) in wbs_samples.iter().zip(mxl_samples.iter()) {
        for (wbs_sample, mxl_sample) in wbs_channel.iter().zip(mxl_channel.iter()) {
            let difference = (wbs_sample - mxl_sample).abs();
            maximum_difference = maximum_difference.max(difference);
            equal += usize::from(difference == 0.0);
            total += 1;
        }
    }
    let peak = |channels: &Vec<Vec<f32>>| channels.iter().flatten().fold(0.0f32, |maximum, wbs_sample| maximum.max(wbs_sample.abs()));
    json!({
        "flow": flow_id,
        "count": count,
        "start": start,
        "in_play": if crate::reader_in_play() { "MXL" } else { "WBS" },
        "wbs": {"head": wbs_head, "channels": wbs_samples.len(), "peak": peak(&wbs_samples), "buffer_length": wbs_information.buffer_length},
        "mxl": {"head": mxl_head, "head_index": mxl_reader.head_index(), "channels": mxl_samples.len(), "peak": peak(&mxl_samples),
                "buffer_length": mxl_reader.flow_information.buffer_length},
        "samples": total,
        "equal": equal,
        "max_diff": maximum_difference,
        "match": total > 0 && maximum_difference == 0.0,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_ring_with_no_length_has_no_position() {
        assert_eq!(ring_position(1000, 480), Some(40));
        assert_eq!(ring_position(1000, 0), None);
    }
}
