// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The `services::Mxl` service: the data plane that the other plugins use (flow facts, heads, planar reads, PCM (Pulse-Code Modulation)),
//! and the engine controls.
//!
//! Why a separate file: the service is one job, apart from the HTTP (HyperText Transfer Protocol) routes (plugin.rs).
//! The reads go to the engine flows first, then to the MXL (Media eXchange Layer) reader (the official SDK (Software
//! Development Kit)) when it is in use, then to other writers' flows. Users:
//! the receivers, the router, the racks and all other plugins (through wbs_plugin::services::mxl()).

use serde_json::Value;
use wbs_common::PcmChunk;
use wbs_plugin::services::{self, FlowInformation};

use crate::plugin::Mxl;
use crate::{engine, MxlEngine};

/// Gives true for a flow that this engine does not write, while the MXL reader (the official SDK) is in use.
/// Why: the MXL reader then reads all flows of other writers.
fn sdk_reads(media_engine: &MxlEngine, flow_id: &str) -> bool {
    media_engine.flow(flow_id).is_none() && services::mxl_sdk().reader_in_play()
}

/// Gives the facts of a flow: the MXL reader's, an engine flow's, or an external flow's.
/// Why: the receivers size their reads with them; the unit test calls it with its own engine.
fn flow_information_in(media_engine: &MxlEngine, flow_id: &str) -> Option<FlowInformation> {
    if sdk_reads(media_engine, flow_id) {
        if let Some(information) = services::mxl_sdk().flow_information(flow_id) {
            return Some(information);
        }
    }
    if let Some(flow) = media_engine.flow(flow_id) {
        return Some(FlowInformation {
            flow_id: flow.flow_id.clone(),
            label: flow.label.clone(),
            domain_id: flow.domain_id.clone(),
            channel_count: flow.channel_count,
            sample_rate: flow.sample_rate,
            quantum: flow.quantum,
            buffer_length: flow.buffer_length,
        });
    }
    // The facts only: a list of all flows must not make every ring (Ward-Beck-Audio-Tap#38).
    wbs_mxl::facts_only(|| media_engine.external_flow(flow_id)).map(|flow| FlowInformation {
        flow_id: flow.flow_id,
        label: flow.label,
        domain_id: flow.domain_id,
        channel_count: flow.channel_count,
        sample_rate: flow.sample_rate,
        quantum: flow.quantum,
        buffer_length: flow.buffer_length,
    })
}

/// Gives the write head (ring position) of a flow, from the same source as `flow_information_in`.
/// Why: the readers read up to it.
fn write_head_in(media_engine: &MxlEngine, flow_id: &str) -> Option<usize> {
    if sdk_reads(media_engine, flow_id) {
        return services::mxl_sdk().write_head(flow_id);
    }
    match media_engine.flow(flow_id) {
        Some(flow) => Some(flow.write_head()),
        None => media_engine.external_flow(flow_id)?.write_head(),
    }
}

/// Reads planar frames of a flow, from the same source as `flow_information_in`.
/// Why: this is the read of every plugin that reads a flow.
fn read_planar_in(media_engine: &MxlEngine, flow_id: &str, start: usize, count: usize) -> Vec<Vec<f32>> {
    if sdk_reads(media_engine, flow_id) {
        return services::mxl_sdk().read_planar(flow_id, start, count);
    }
    match media_engine.flow(flow_id) {
        Some(flow) => flow.read_planar(start, count),
        None => media_engine.external_flow(flow_id).map(|flow| flow.read_planar(start, count)).unwrap_or_default(),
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
    /// Starts a generator. Why: the API (Application Programming Interface) turns generators on.
    fn start_generator(&self, name: &str) {
        engine().start_generator(name)
    }
    /// Sets the tone of POD-33 reference `tone_index`. Why: the POD-33 panel sets it.
    fn set_reference_tone(&self, tone_index: usize, specification: Option<Value>) {
        crate::reftones::set(tone_index, specification)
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
    // Engine flows first, then a flow in any other domain (for example a CBC (Canadian Broadcasting Corporation) file player's flow). Thus the
    // receivers can take any flow under the MXL root (wbs_common::shared_memory_base(): /dev/shm/mxl on Linux, <temp>/mxl on
    // macOS / Windows).
    /// Gives the facts of any flow. Why: see the comment above.
    fn flow_information(&self, flow_id: &str) -> Option<FlowInformation> {
        flow_information_in(engine(), flow_id)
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
    /// Gives the write head through the WBS (Ward-Beck Systems) reader only. Why: the MXL SDK compare needs the WBS side.
    fn wbs_write_head(&self, flow_id: &str) -> Option<usize> {
        match engine().flow(flow_id) {
            Some(flow) => Some(flow.write_head()),
            None => engine().external_flow(flow_id)?.write_head(),
        }
    }
    /// Reads through the WBS (Ward-Beck Systems) reader only. Why: the MXL SDK compare needs the WBS side.
    fn wbs_read_planar(&self, flow_id: &str, start: usize, count: usize) -> Vec<Vec<f32>> {
        match engine().flow(flow_id) {
            Some(flow) => flow.read_planar(start, count),
            None => engine().external_flow(flow_id).map(|flow| flow.read_planar(start, count)).unwrap_or_default(),
        }
    }
    /// Gives the new PCM of a flow. Why: the listen stream reads it.
    fn flow_pcm(&self, flow_id: &str, since: i64, maximum_frames: usize) -> Option<PcmChunk> {
        engine().get_flow_pcm(flow_id, since, maximum_frames)
    }
    /// Gives the head and the sequence of the master flow. Why: the callers follow the program bus.
    fn master_head(&self) -> (usize, u64) {
        let master = engine().master_flow();
        (master.write_head(), master.write_sequence())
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
    /// Gives the source and the fault of a generator flow. Why: the SDP (Session Description Protocol) i= line and the pages show them.
    fn describe(&self, flow_id: &str) -> Option<services::FlowDescription> {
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
        let domain_folder = Path::new(&base).join("domain_1");
        fake_cbc_flow(&domain_folder, "cbc-flow", "{\"id\":\"cbc-flow\",\"label\":\"Clip\",\"channel_count\":2}", 2, 100, 3 * 100 + 40);
        let test_engine = MxlEngine::with_base("domain-wbs-dmf-01", &base);

        // The engine flows win.
        let master_facts = flow_information_in(&test_engine, "wbs-flow-master-stereo").unwrap();
        assert_eq!((master_facts.channel_count, master_facts.buffer_length, master_facts.quantum), (6, 480000, 256));
        assert_eq!(write_head_in(&test_engine, "wbs-flow-master-stereo"), Some(0));
        assert_eq!(read_planar_in(&test_engine, "wbs-flow-master-stereo", 0, 4), vec![vec![0.0; 4]; 6], "X67-1 is 5.1");

        // Then the flows of any other domain.
        let external_facts = flow_information_in(&test_engine, "cbc-flow").unwrap();
        assert_eq!((external_facts.flow_id.as_str(), external_facts.label.as_str(), external_facts.domain_id.as_str()), ("cbc-flow", "Clip", "domain_1"));
        assert_eq!((external_facts.channel_count, external_facts.sample_rate, external_facts.quantum, external_facts.buffer_length), (2, 48000, 480, 100));
        assert_eq!(write_head_in(&test_engine, "cbc-flow"), Some(40));
        let planar = read_planar_in(&test_engine, "cbc-flow", 98, 4);
        assert_eq!(planar, vec![vec![98.0, 99.0, 0.0, 1.0], vec![10098.0, 10099.0, 10000.0, 10001.0]]);

        // Unknown flows: nothing.
        assert!(flow_information_in(&test_engine, "nope").is_none());
        assert_eq!(write_head_in(&test_engine, "nope"), None);
        assert!(read_planar_in(&test_engine, "nope", 0, 4).is_empty());
        test_engine.stop();
        let _ = std::fs::remove_dir_all(&base);
    }
}
