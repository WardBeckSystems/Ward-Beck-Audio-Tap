// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The `services::Mxl` service: the data plane that the other plugins use (flow facts, heads, planar reads, PCM),
//! and the engine controls.
//!
//! Why a separate file: the service is one job, apart from the HTTP routes (plugin.rs). The reads go to the engine
//! flows first, then to the MXL reader (the official SDK) when it is in use, then to other writers' flows. Users:
//! the receivers, the router, the racks and all other plugins (through wbs_plugin::services::mxl()).

use serde_json::Value;
use wbs_common::PcmChunk;
use wbs_plugin::services::{self, FlowInfo};

use crate::plugin::Mxl;
use crate::{engine, MxlEngine};

/// Gives true for a flow that this engine does not write, while the MXL reader (the official SDK) is in use.
/// Why: the MXL reader then reads all flows of other writers.
fn sdk_reads(eng: &MxlEngine, flow_id: &str) -> bool {
    eng.flow(flow_id).is_none() && services::mxl_sdk().reader_in_play()
}

/// Gives the facts of a flow: the MXL reader's, an engine flow's, or an external flow's.
/// Why: the receivers size their reads with them; the unit test calls it with its own engine.
fn flow_info_in(eng: &MxlEngine, flow_id: &str) -> Option<FlowInfo> {
    if sdk_reads(eng, flow_id) {
        if let Some(i) = services::mxl_sdk().flow_info(flow_id) {
            return Some(i);
        }
    }
    if let Some(f) = eng.flow(flow_id) {
        return Some(FlowInfo {
            flow_id: f.flow_id.clone(),
            label: f.label.clone(),
            domain_id: f.domain_id.clone(),
            channel_count: f.channel_count,
            sample_rate: f.sample_rate,
            quantum: f.quantum,
            buffer_length: f.buffer_length,
        });
    }
    // The facts only: a list of all flows must not make every ring (Ward-Beck-Audio-Tap#38).
    wbs_mxl::facts_only(|| eng.external_flow(flow_id)).map(|f| FlowInfo {
        flow_id: f.flow_id,
        label: f.label,
        domain_id: f.domain_id,
        channel_count: f.channel_count,
        sample_rate: f.sample_rate,
        quantum: f.quantum,
        buffer_length: f.buffer_length,
    })
}

/// Gives the write head (ring position) of a flow, from the same source as `flow_info_in`.
/// Why: the readers read up to it.
fn write_head_in(eng: &MxlEngine, flow_id: &str) -> Option<usize> {
    if sdk_reads(eng, flow_id) {
        return services::mxl_sdk().write_head(flow_id);
    }
    match eng.flow(flow_id) {
        Some(f) => Some(f.write_head()),
        None => eng.external_flow(flow_id)?.write_head(),
    }
}

/// Reads planar frames of a flow, from the same source as `flow_info_in`.
/// Why: this is the read of every plugin that reads a flow.
fn read_planar_in(eng: &MxlEngine, flow_id: &str, start: usize, count: usize) -> Vec<Vec<f32>> {
    if sdk_reads(eng, flow_id) {
        return services::mxl_sdk().read_planar(flow_id, start, count);
    }
    match eng.flow(flow_id) {
        Some(f) => f.read_planar(start, count),
        None => eng.external_flow(flow_id).map(|f| f.read_planar(start, count)).unwrap_or_default(),
    }
}

impl services::Mxl for Mxl {
    /// Starts the engine. Why: the host starts the data plane.
    fn start(&self, source: &str) {
        engine().start(source)
    }
    /// Stops the engine. Why: the host stops the data plane.
    fn stop(&self) {
        engine().stop()
    }
    /// Sets the source of the capture bridge. Why: the user selects it.
    fn set_source(&self, source: &str) {
        engine().set_source(source)
    }
    /// Starts a generator. Why: the API turns generators on.
    fn start_generator(&self, name: &str) {
        engine().start_generator(name)
    }
    /// Sets the tone of POD-33 REF `n`. Why: the POD-33 panel sets it.
    fn set_ref_tone(&self, n: usize, spec: Option<Value>) {
        crate::reftones::set(n, spec)
    }
    /// Stops all generators. Why: the user stops all test signals.
    fn stop_generators(&self) -> Vec<String> {
        engine().stop_generators()
    }
    /// Gives the MXL status. Why: the status pages show it.
    fn telemetry(&self) -> Value {
        engine().get_telemetry()
    }
    /// Gives the scan of all domains. Why: the pickers list all flows.
    fn scan_all_domains(&self) -> Value {
        engine().scan_all_domains()
    }
    /// Gives the engine domain id. Why: the writers in other plugins use it.
    fn domain_id(&self) -> String {
        engine().domain_id()
    }
    /// Gives the waveform of an external flow. Why: the eye draws it.
    fn external_waveform(&self, flow_id: &str) -> Value {
        engine().get_external_flow_waveform(flow_id)
    }
    /// Gives the ids of the engine flows. Why: the pickers list them.
    fn flow_ids(&self) -> Vec<String> {
        engine().flow_ids()
    }
    // Engine flows first, then a flow in any other domain (for example a CBC file player's flow). Thus the
    // receivers can take any flow under the MXL root (util::shm_base(): /dev/shm/mxl on Linux, <temp>/mxl on
    // macOS / Windows).
    /// Gives the facts of any flow. Why: see the comment above.
    fn flow_info(&self, flow_id: &str) -> Option<FlowInfo> {
        flow_info_in(engine(), flow_id)
    }
    /// Gives the write head of any flow. Why: the readers read up to it.
    fn write_head(&self, flow_id: &str) -> Option<usize> {
        write_head_in(engine(), flow_id)
    }
    /// Gives the absolute head index of an external flow (None for engine flows). Why: the receivers align to it.
    fn write_index(&self, flow_id: &str) -> Option<u64> {
        if sdk_reads(engine(), flow_id) {
            return services::mxl_sdk().write_index(flow_id);
        }
        match engine().flow(flow_id) {
            Some(_) => None,
            None => engine().external_flow(flow_id)?.write_index(),
        }
    }
    /// Reads planar frames of any flow. Why: every reader of a flow calls it.
    fn read_planar(&self, flow_id: &str, start: usize, count: usize) -> Vec<Vec<f32>> {
        read_planar_in(engine(), flow_id, start, count)
    }
    /// Gives the write head through the WBS reader only. Why: the MXL SDK compare needs the WBS side.
    fn wbs_write_head(&self, flow_id: &str) -> Option<usize> {
        match engine().flow(flow_id) {
            Some(f) => Some(f.write_head()),
            None => engine().external_flow(flow_id)?.write_head(),
        }
    }
    /// Reads through the WBS reader only. Why: the MXL SDK compare needs the WBS side.
    fn wbs_read_planar(&self, flow_id: &str, start: usize, count: usize) -> Vec<Vec<f32>> {
        match engine().flow(flow_id) {
            Some(f) => f.read_planar(start, count),
            None => engine().external_flow(flow_id).map(|f| f.read_planar(start, count)).unwrap_or_default(),
        }
    }
    /// Gives the new PCM of a flow. Why: the listen stream reads it.
    fn flow_pcm(&self, flow_id: &str, since: i64, max_frames: usize) -> Option<PcmChunk> {
        engine().get_flow_pcm(flow_id, since, max_frames)
    }
    /// Gives the head and the sequence of the master flow. Why: the callers follow the program bus.
    fn master_head(&self) -> (usize, u64) {
        let mf = engine().master_flow();
        (mf.write_head(), mf.write_seq())
    }
    /// Sets the Bit Spitter batch on or off. Why: the batch control sets it.
    fn set_batch(&self, on: bool) {
        crate::batch::set(on)
    }
    /// Gives true while the batch runs. Why: the batch control shows it.
    fn batch_active(&self) -> bool {
        crate::batch::active()
    }
    /// Wakes a lazy generator. Why: a reader of its flow needs it to write.
    fn wake_generator(&self, flow_id: &str) {
        crate::spitters::wake(flow_id)
    }
    /// Gives the source and the fault of a generator flow. Why: the SDP i= line and the pages show them.
    fn describe(&self, flow_id: &str) -> Option<services::FlowDesc> {
        crate::spitters::describe(flow_id).or_else(|| crate::batch::describe(flow_id)).or_else(|| crate::arpeggio::describe(flow_id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{fake_cbc_flow, scratch};
    use std::path::Path;

    /// Checks the order of the sources: engine flows, then other domains, then nothing.
    /// Why: the receivers must find any flow under the MXL root.
    #[test]
    fn service_falls_back_to_external_flows() {
        let base = scratch("plugin-ext");
        let dom = Path::new(&base).join("domain_1");
        fake_cbc_flow(&dom, "cbc-flow", "{\"id\":\"cbc-flow\",\"label\":\"Clip\",\"channel_count\":2}", 2, 100, 3 * 100 + 40);
        let e = MxlEngine::with_base("domain-wbs-dmf-01", &base);

        // The engine flows win.
        let m = flow_info_in(&e, "wbs-flow-master-stereo").unwrap();
        assert_eq!((m.channel_count, m.buffer_length, m.quantum), (6, 480000, 256));
        assert_eq!(write_head_in(&e, "wbs-flow-master-stereo"), Some(0));
        assert_eq!(read_planar_in(&e, "wbs-flow-master-stereo", 0, 4), vec![vec![0.0; 4]; 6], "MXL67-1 is 5.1");

        // Then the flows of any other domain.
        let x = flow_info_in(&e, "cbc-flow").unwrap();
        assert_eq!((x.flow_id.as_str(), x.label.as_str(), x.domain_id.as_str()), ("cbc-flow", "Clip", "domain_1"));
        assert_eq!((x.channel_count, x.sample_rate, x.quantum, x.buffer_length), (2, 48000, 480, 100));
        assert_eq!(write_head_in(&e, "cbc-flow"), Some(40));
        let p = read_planar_in(&e, "cbc-flow", 98, 4);
        assert_eq!(p, vec![vec![98.0, 99.0, 0.0, 1.0], vec![10098.0, 10099.0, 10000.0, 10001.0]]);

        // Unknown flows: nothing.
        assert!(flow_info_in(&e, "nope").is_none());
        assert_eq!(write_head_in(&e, "nope"), None);
        assert!(read_planar_in(&e, "nope", 0, 4).is_empty());
        e.stop();
        let _ = std::fs::remove_dir_all(&base);
    }
}
