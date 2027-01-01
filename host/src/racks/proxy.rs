// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The services of another rack (wbs_plugin::services): a stand-in in each slot that no plugin of this rack fills,
//! and the dispatcher that answers the stand-ins of the other racks in the rack that provides the service.
//!
//! Why: a few plugins outside the engine rack ask a service of it (docs/PROCESSES.md §3): LTC (Linear Timecode)
//! switches its AES67 transmitter, SPROCKETS and the diagnostics read the NTP (Network Time Protocol) and PTP
//! (Precision Time Protocol) state, the distribution amplifiers and ANC (Ancillary data) announce through discovery,
//! ANC reads the program meters and writes and reads its MXL (Media eXchange Layer) data flows (mxl_sdk), BCP-008
//! reads the router, the IS-07 signal list reads the flows. A stand-in sends the call as JSON (JavaScript Object
//! Notation) (`{svc, m, a}` to /__rack/svc) and the provider's process answers `{r}`. The audio is never in a call:
//! the stand-in Mxl reads the rings in shared memory itself (shared_memory.rs, also `flow_pcm` for the beat counter and
//! the watermark), and the services that move audio in place (inserts, the GStreamer pipes, the receivers' private
//! rings) stay in the engine process with their users. With one process for each plugin (2026-12-13) the patchbay,
//! hardware, headphones, NMOS (Networked Media Open Specifications), pipeline and CBC (Canadian Broadcasting
//! Corporation) services cross too.
//!
//! Why a separate file: the services across the processes are one job. A slot that this rack fills keeps its plugin.

use serde_json::{json, Map, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use wbs_plugin::services::{self, FlowDescription, FlowInformation, ChannelDescription};

/// Calls method `method` of service `service` in the rack that provides it, with the arguments `arguments`. Null when
/// no rack answers. Why: each stand-in method is one call.
fn remote_call(service: &str, method: &str, arguments: Value) -> Value {
    let body = json!({"svc": service, "m": method, "a": arguments}).to_string();
    match super::remote::call("POST", "/__rack/svc", Vec::new(), body.as_bytes()) {
        Ok(response) => response.json().get("r").cloned().unwrap_or(Value::Null),
        Err(_) => Value::Null,
    }
}

/// A value of the last `every`, else a new call. Why: a stand-in that a loop asks often (ANC asks the song and the
/// meters, BCP-008 the router) must not call the engine rack each time.
struct Cached {
    every: Duration,
    value: Mutex<Option<(Instant, Value)>>,
}

impl Cached {
    /// Makes an empty cache. Why: one for each method that a loop asks.
    const fn new(every: Duration) -> Cached {
        Cached { every, value: Mutex::new(None) }
    }
    /// Gives the kept value when it is young, else calls `fetch`. Why: see Cached.
    fn get(&self, fetch: impl FnOnce() -> Value) -> Value {
        let mut kept = self.value.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some((fetched_at, value)) = kept.as_ref() {
            if fetched_at.elapsed() < self.every {
                return value.clone();
            }
        }
        let value = fetch();
        *kept = Some((Instant::now(), value.clone()));
        value
    }
}

/// Gives the strings of a JSON array. Why: several methods give a `Vec<String>`.
fn strings(value: &Value) -> Vec<String> {
    value.as_array().map(|items| items.iter().filter_map(|item| item.as_str().map(String::from)).collect()).unwrap_or_default()
}

/// Gives a JSON object or an empty one. Why: the trait defaults are empty objects.
fn object_or_empty(value: Value) -> Value {
    if value.is_object() {
        value
    } else {
        Value::Object(Map::new())
    }
}

/// Gives a Result from `{ok}` / `{err}`. Why: the methods that can fail.
fn result(value: Value, absent: &str) -> Result<Value, String> {
    match (value.get("ok"), value.get("err")) {
        (Some(ok), _) => Ok(ok.clone()),
        (_, Some(failure)) => Err(failure.as_str().unwrap_or("error").to_string()),
        _ => Err(absent.to_string()),
    }
}

/// The AES67 transmitters of the engine rack. Why: LTC, the DAs and ANC switch and read them.
struct Aes67;
impl services::Aes67 for Aes67 {
    fn status(&self) -> Value {
        object_or_empty(remote_call("aes67", "status", json!([])))
    }
    fn stop_all(&self) -> Vec<String> {
        strings(&remote_call("aes67", "stop_all", json!([])))
    }
    fn groups(&self) -> Vec<String> {
        static CACHE: Cached = Cached::new(Duration::from_secs(2));
        strings(&CACHE.get(|| remote_call("aes67", "groups", json!([]))))
    }
    fn control(&self, body: &Map<String, Value>) -> Result<Value, String> {
        result(remote_call("aes67", "control", json!([body])), "no AES67 transmitters in this TAP")
    }
    fn song(&self) -> String {
        static CACHE: Cached = Cached::new(Duration::from_secs(1));
        CACHE.get(|| remote_call("aes67", "song", json!([]))).as_str().unwrap_or("").to_string()
    }
}

/// The NTP client of the engine rack. Why: SPROCKETS and the diagnostics read it.
struct Ntp;
impl services::Ntp for Ntp {
    fn status(&self) -> Value {
        static CACHE: Cached = Cached::new(Duration::from_millis(500));
        object_or_empty(CACHE.get(|| remote_call("ntp", "status", json!([]))))
    }
    fn clock_source(&self) -> Value {
        static CACHE: Cached = Cached::new(Duration::from_millis(500));
        object_or_empty(CACHE.get(|| remote_call("ntp", "clock_source", json!([]))))
    }
}

/// The router of the engine rack. Why: BCP-008 and the other racks show the routing.
struct Router;
impl services::Router for Router {
    fn status(&self) -> Value {
        static CACHE: Cached = Cached::new(Duration::from_millis(500));
        CACHE.get(|| remote_call("router", "status", json!([])))
    }
}

/// Discovery in the engine rack. Why: the DAs and ANC announce their outputs through it.
struct Discovery;
impl services::Discovery for Discovery {
    fn status(&self) -> Value {
        object_or_empty(remote_call("discovery", "status", json!([])))
    }
    fn stop_all(&self) -> Vec<String> {
        strings(&remote_call("discovery", "stop_all", json!([])))
    }
    fn sources(&self) -> Vec<Value> {
        remote_call("discovery", "sources", json!([])).as_array().cloned().unwrap_or_default()
    }
    fn put_owned(&self, owner: &str, outputs: Vec<Value>) {
        remote_call("discovery", "put_owned", json!([owner, outputs]));
    }
    fn owned(&self, owner: &str) -> Value {
        object_or_empty(remote_call("discovery", "owned", json!([owner])))
    }
}

/// The AoIP (Audio over Internet Protocol) listener of the engine rack. Why: the diagnostics and ANC read the streams and the PTP leader.
struct Aoip;
impl services::Aoip for Aoip {
    fn clock_status(&self) -> Value {
        static CACHE: Cached = Cached::new(Duration::from_secs(1));
        CACHE.get(|| remote_call("aoip", "clock_status", json!([])))
    }
    fn snapshot(&self) -> Value {
        object_or_empty(remote_call("aoip", "snapshot", json!([])))
    }
    fn ensure_started(&self) {
        remote_call("aoip", "ensure_started", json!([]));
    }
    fn ptp_leader(&self) -> Option<(String, i64)> {
        static CACHE: Cached = Cached::new(Duration::from_secs(1));
        let leader = CACHE.get(|| remote_call("aoip", "ptp_leader", json!([])));
        Some((leader.get(0)?.as_str()?.to_string(), leader.get(1)?.as_i64()?))
    }
    fn features(&self) -> Value {
        object_or_empty(remote_call("aoip", "features", json!([])))
    }
    fn parse_sdp(&self, text: &str) -> Value {
        remote_call("aoip", "parse_sdp", json!([text]))
    }
}

/// The patchbay of the engine rack. Its stop (abandon_ship) and the check-in stay with the engine rack: the
/// supervisor sends the check-ins in its pulse, and each rack stops its own work. Why: ANC reads the program meters.
struct Patchbay;
impl services::Patchbay for Patchbay {
    fn refresh_sources(&self) {
        remote_call("patchbay", "refresh_sources", json!([]));
    }
    fn apply_routes(&self) {
        remote_call("patchbay", "apply_routes", json!([]));
    }
    fn available_sources(&self) -> Vec<Value> {
        remote_call("patchbay", "available_sources", json!([])).as_array().cloned().unwrap_or_default()
    }
    fn is_virtual_sink(&self, name: &str) -> bool {
        remote_call("patchbay", "is_virtual_sink", json!([name])).as_bool().unwrap_or(false)
    }
    fn physical_sink(&self) -> String {
        remote_call("patchbay", "physical_sink", json!([])).as_str().unwrap_or("").to_string()
    }
    fn selected_source(&self) -> String {
        remote_call("patchbay", "selected_source", json!([])).as_str().unwrap_or("").to_string()
    }
    fn set_selected_source(&self, name: &str) {
        remote_call("patchbay", "set_selected_source", json!([name]));
    }
    fn source_meters(&self) -> Value {
        object_or_empty(remote_call("patchbay", "source_meters", json!([])))
    }
    fn meter_levels(&self) -> Value {
        static CACHE: Cached = Cached::new(Duration::from_millis(100));
        object_or_empty(CACHE.get(|| remote_call("patchbay", "meter_levels", json!([]))))
    }
}

/// The receivers of the engine rack (their state and IS-05 connect; not their PCM (Pulse-Code Modulation), which is
/// audio).
/// Why: a protocol rack reads and connects receivers.
struct Receivers;
impl services::Receivers for Receivers {
    fn stop_point(&self) -> bool {
        remote_call("receivers", "stop_point", json!([])).as_bool().unwrap_or(false)
    }
    fn stop_receivers(&self) -> bool {
        remote_call("receivers", "stop_receivers", json!([])).as_bool().unwrap_or(false)
    }
    fn test_point_status(&self) -> Value {
        remote_call("receivers", "test_point_status", json!([]))
    }
    fn receivers_status(&self) -> Value {
        remote_call("receivers", "receivers_status", json!([]))
    }
    fn source_group(&self, flow_id: &str) -> Option<String> {
        remote_call("receivers", "source_group", json!([flow_id])).as_str().map(String::from)
    }
    fn connect(&self, slot: &str, reference: Option<&str>, label: &str) -> Result<(), String> {
        result(remote_call("receivers", "connect", json!([slot, reference, label])), "no receivers in this build").map(|_| ())
    }
}

/// The MXL engine as a rack without it sees it: each read of a flow from its ring in shared memory (shared_memory.rs),
/// each control of the engine (generators, batch, telemetry) by a call to the engine rack.
/// Why: the IS-07 signal list and BCP-008 read flows; no audio goes through the supervisor.
struct Mxl;
impl Mxl {
    /// Gives the flow `id`: one of this rack's own, else one in shared memory. Why: each read starts here.
    fn ring(id: &str) -> Option<Ring> {
        if let Some(flow) = wbs_mxl::registered_flows().into_iter().find(|flow| flow.flow_id == id) {
            return Some(Ring::Own(flow));
        }
        super::shared_memory::find(id).map(Ring::External)
    }
}
/// A flow of this rack or of another process. Why: both are read the same way.
enum Ring {
    Own(std::sync::Arc<wbs_mxl::MxlFlow>),
    External(wbs_mxl::ExternalFlow),
}
impl services::Mxl for Mxl {
    fn start(&self, source: &str) {
        remote_call("mxl", "start", json!([source]));
    }
    fn stop(&self) {
        remote_call("mxl", "stop", json!([]));
    }
    fn set_source(&self, source: &str) {
        remote_call("mxl", "set_source", json!([source]));
    }
    fn start_generator(&self, name: &str) {
        remote_call("mxl", "start_generator", json!([name]));
    }
    fn set_reference_tone(&self, tone_number: usize, specification: Option<Value>) {
        remote_call("mxl", "set_reference_tone", json!([tone_number, specification]));
    }
    fn stop_generators(&self) -> Vec<String> {
        strings(&remote_call("mxl", "stop_generators", json!([])))
    }
    fn telemetry(&self) -> Value {
        remote_call("mxl", "telemetry", json!([]))
    }
    fn scan_all_domains(&self) -> Value {
        object_or_empty(remote_call("mxl", "scan_all_domains", json!([])))
    }
    fn domain_id(&self) -> String {
        wbs_mxl::engine().domain_id()
    }
    fn external_waveform(&self, flow_id: &str) -> Value {
        remote_call("mxl", "external_waveform", json!([flow_id]))
    }
    fn flow_ids(&self) -> Vec<String> {
        super::shared_memory::flow_ids()
    }
    fn flow_information(&self, flow_id: &str) -> Option<FlowInformation> {
        // The facts only: a list of all flows must not make every ring (Ward-Beck-Audio-Tap#38).
        Some(match wbs_mxl::facts_only(|| Mxl::ring(flow_id))? {
            Ring::Own(flow) => FlowInformation { flow_id: flow.flow_id.clone(), label: flow.label.clone(), domain_id: flow.domain_id.clone(), channel_count: flow.channel_count, sample_rate: flow.sample_rate, quantum: flow.quantum, buffer_length: flow.buffer_length },
            Ring::External(flow) => FlowInformation { flow_id: flow.flow_id, label: flow.label, domain_id: flow.domain_id, channel_count: flow.channel_count, sample_rate: flow.sample_rate, quantum: flow.quantum, buffer_length: flow.buffer_length },
        })
    }
    fn write_head(&self, flow_id: &str) -> Option<usize> {
        match Mxl::ring(flow_id)? {
            Ring::Own(flow) => Some(flow.write_head()),
            Ring::External(flow) => flow.write_head(),
        }
    }
    fn write_index(&self, flow_id: &str) -> Option<u64> {
        match Mxl::ring(flow_id)? {
            Ring::Own(_) => None,
            Ring::External(flow) => flow.write_index(),
        }
    }
    fn read_planar(&self, flow_id: &str, start: usize, count: usize) -> Vec<Vec<f32>> {
        match Mxl::ring(flow_id) {
            Some(Ring::Own(flow)) => flow.read_planar(start, count),
            Some(Ring::External(flow)) => flow.read_planar(start, count),
            None => Vec::new(),
        }
    }
    fn flow_pcm(&self, flow_id: &str, since: i64, most_frames: usize) -> Option<wbs_common::PcmChunk> {
        let most = most_frames.clamp(256, 48000) as i64;
        let ring = Mxl::ring(flow_id)?;
        let (length, write_head, channel_count, sample_rate) = match &ring {
            Ring::Own(flow) => {
                flow.birth();
                (flow.buffer_length as i64, flow.write_head() as i64, flow.channel_count, flow.sample_rate)
            }
            Ring::External(flow) => (flow.buffer_length as i64, flow.write_head()? as i64, flow.channel_count, flow.sample_rate),
        };
        if since < 0 || length <= 0 {
            return Some(wbs_common::PcmChunk { payload: Vec::new(), cursor: write_head, channels: channel_count, sample_rate, frames: 0 });
        }
        let mut since = since.rem_euclid(length);
        let mut available = (write_head - since).rem_euclid(length);
        if available > most {
            since = (write_head - most).rem_euclid(length);
            available = most;
        }
        let planar = match &ring {
            Ring::Own(flow) => flow.read_planar(since as usize, available as usize),
            Ring::External(flow) => flow.read_planar(since as usize, available as usize),
        };
        // Planar little-endian 32-bit floats: each channel after the other, as the engine's /pcm.
        let mut payload = Vec::with_capacity(channel_count * available as usize * 4);
        for channel in planar.iter().take(channel_count) {
            for sample in channel {
                payload.extend_from_slice(&sample.to_le_bytes());
            }
        }
        Some(wbs_common::PcmChunk { payload, cursor: write_head, channels: channel_count, sample_rate, frames: available as usize })
    }
    fn master_head(&self) -> (usize, u64) {
        // The meter stream (patchbay process) asks it for each frame.
        static CACHE: Cached = Cached::new(Duration::from_millis(30));
        let head = CACHE.get(|| remote_call("mxl", "master_head", json!([])));
        (head[0].as_u64().unwrap_or(0) as usize, head[1].as_u64().unwrap_or(0))
    }
    fn wbs_write_head(&self, flow_id: &str) -> Option<usize> {
        self.write_head(flow_id)
    }
    fn wbs_read_planar(&self, flow_id: &str, start: usize, count: usize) -> Vec<Vec<f32>> {
        self.read_planar(flow_id, start, count)
    }
    fn set_batch(&self, on: bool) {
        remote_call("mxl", "set_batch", json!([on]));
    }
    fn batch_active(&self) -> bool {
        remote_call("mxl", "batch_active", json!([])).as_bool().unwrap_or(false)
    }
    fn wake_generator(&self, flow_id: &str) {
        remote_call("mxl", "wake_generator", json!([flow_id]));
    }
    fn describe(&self, flow_id: &str) -> Option<FlowDescription> {
        let description = remote_call("mxl", "describe", json!([flow_id]));
        let text = |object: &Value, key: &str| object[key].as_str().unwrap_or("").to_string();
        description.is_object().then(|| FlowDescription {
            source: text(&description, "source"),
            fault: text(&description, "fault"),
            channels: description["channels"].as_array().map(|channels| channels.iter().map(|channel| ChannelDescription { label: text(channel, "label"), track: text(channel, "track"), information: text(channel, "info"), params: text(channel, "params") }).collect()).unwrap_or_default(),
        })
    }
}

/// Gives bytes as hexadecimal text. Why: the CBC helper's bodies go in a JSON call (no base64 crate in the host).
fn hexadecimal_text(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Gives the bytes of hexadecimal text (an odd or bad digit ends the bytes). Why: see `hexadecimal_text`.
fn from_hexadecimal(text: &str) -> Vec<u8> {
    text.as_bytes().chunks(2).map_while(|pair| std::str::from_utf8(pair).ok().and_then(|digits| u8::from_str_radix(digits, 16).ok())).collect()
}

/// The sound card links of the hardware process. Why: the patchbay and the headphones set and read them.
struct Hardware;
impl services::Hardware for Hardware {
    fn set(&self, source: &str, sink: &str, on: bool) -> Result<Value, String> {
        result(remote_call("hardware", "set", json!([source, sink, on])), "no hardware outputs in this TAP")
    }
    fn has_link_from(&self, source: &str) -> bool {
        remote_call("hardware", "has_link_from", json!([source])).as_bool().unwrap_or(false)
    }
    fn loopbacks(&self, modules: &str) -> Vec<(String, String, String, bool)> {
        let loopbacks = remote_call("hardware", "loopbacks", json!([modules]));
        loopbacks
            .as_array()
            .map(|rows| rows.iter().map(|row| (row[0].as_str().unwrap_or("").to_string(), row[1].as_str().unwrap_or("").to_string(), row[2].as_str().unwrap_or("").to_string(), row[3].as_bool().unwrap_or(false))).collect())
            .unwrap_or_default()
    }
}

/// The monitors of the headphones process. Why: the hardware grid asks what a monitor listens to.
struct Headphones;
impl services::Headphones for Headphones {
    fn feeds_from(&self, bus: &str) -> bool {
        remote_call("headphones", "feeds_from", json!([bus])).as_bool().unwrap_or(false)
    }
}

/// The NMOS / AoIP discovery of the nmos process. Why: the patchbay and the AoIP listener read the devices.
struct Nmos;
impl services::Nmos for Nmos {
    // The lists are large (each node with its senders): the status page and the sources ask both each second, so a
    // value is kept 1 second.
    fn nodes(&self) -> Vec<Value> {
        static CACHE: Cached = Cached::new(Duration::from_secs(1));
        CACHE.get(|| remote_call("nmos", "nodes", json!([]))).as_array().cloned().unwrap_or_default()
    }
    fn aoip_or_inspect(&self) -> Value {
        static CACHE: Cached = Cached::new(Duration::from_secs(1));
        object_or_empty(CACHE.get(|| remote_call("nmos", "aoip_or_inspect", json!([]))))
    }
    fn dante_addresses(&self) -> Vec<String> {
        static CACHE: Cached = Cached::new(Duration::from_secs(2));
        strings(&CACHE.get(|| remote_call("nmos", "dante_addresses", json!([]))))
    }
}

/// The pipeline inspector of the pipeline process. Why: the patchbay and NMOS read its report.
struct Pipeline;
impl services::Pipeline for Pipeline {
    fn inspect_full(&self) -> Value {
        static CACHE: Cached = Cached::new(Duration::from_secs(1));
        CACHE.get(|| remote_call("pipeline", "inspect_full", json!([])))
    }
    fn inspect_aoip(&self, use_cache: bool) -> Value {
        object_or_empty(remote_call("pipeline", "inspect_aoip", json!([use_cache])))
    }
}

/// The CBC test set's client in the cbc process. Why: the patchbay and NMOS reach the test set through it.
struct Cbc;
impl services::Cbc for Cbc {
    fn state(&self) -> Value {
        static CACHE: Cached = Cached::new(Duration::from_millis(500));
        object_or_empty(CACHE.get(|| remote_call("cbc", "state", json!([]))))
    }
    fn poll_generator(&self) {
        remote_call("cbc", "poll_generator", json!([]));
    }
    fn post_raw(&self, url: &str, body: &[u8], timeout: f64) -> Result<Vec<u8>, String> {
        result(remote_call("cbc", "post_raw", json!([url, hexadecimal_text(body), timeout])), "no CBC test set in this TAP").map(|answer| from_hexadecimal(answer.as_str().unwrap_or("")))
    }
    fn get(&self, url: &str, headers: &[(&str, &str)], timeout: f64) -> Result<Vec<u8>, String> {
        result(remote_call("cbc", "get", json!([url, headers, timeout])), "no CBC test set in this TAP").map(|answer| from_hexadecimal(answer.as_str().unwrap_or("")))
    }
}

/// The ANC data flows of the mxl-sdk process (libmxl). Only the data calls cross: the reader switch and the audio
/// reads keep their inert defaults, as before this stand-in. Why: the M5040T chat room (anc process) writes and reads
/// its MXL data flows through them (ANC.WBSps.ca#1). The grains go as hexadecimal text, cut to their RFC 8331 length.
struct MxlSdk;
impl services::MxlSdk for MxlSdk {
    fn sdk_loaded(&self) -> bool {
        static CACHE: Cached = Cached::new(Duration::from_secs(5));
        CACHE.get(|| remote_call("mxl_sdk", "sdk_loaded", json!([]))).as_bool().unwrap_or(false)
    }
    fn data_write(&self, key: &str, label: &str, grain: &[u8]) -> Result<String, String> {
        result(remote_call("mxl_sdk", "data_write", json!([key, label, hexadecimal_text(grain)])), "no MXL SDK in this TAP").map(|answer| answer.as_str().unwrap_or("").to_string())
    }
    fn data_flows(&self) -> Vec<Value> {
        static CACHE: Cached = Cached::new(Duration::from_secs(2));
        CACHE.get(|| remote_call("mxl_sdk", "data_flows", json!([]))).as_array().cloned().unwrap_or_default()
    }
    fn data_read(&self, flow_id: &str, after: u64) -> Result<(u64, Vec<Vec<u8>>), String> {
        let answer = result(remote_call("mxl_sdk", "data_read", json!([flow_id, after])), "no MXL SDK in this TAP")?;
        let grains = answer[1].as_array().map(|grains| grains.iter().map(|grain| from_hexadecimal(grain.as_str().unwrap_or(""))).collect()).unwrap_or_default();
        Ok((answer[0].as_u64().unwrap_or(after), grains))
    }
    fn picture_probe(&self, flow_id: &str) -> Result<services::PictureProbe, String> {
        let answer = result(remote_call("mxl_sdk", "picture_probe", json!([flow_id])), "no MXL SDK in this TAP")?;
        Ok(services::PictureProbe { head: answer[0].as_u64().unwrap_or(0), luma_percent: answer[1].as_f64(), fingerprint: answer[2].as_u64().unwrap_or(0) })
    }
}

/// Fills each service slot that no plugin of this rack filled with its stand-in (a slot already filled keeps its
/// plugin; wbs_plugin::services ignores a second offer). Why: child.rs calls it after the plug-in.
pub fn install() {
    services::provide_mxl(Box::new(Mxl));
    services::provide_patchbay(Box::new(Patchbay));
    services::provide_aoip(Box::new(Aoip));
    services::provide_receivers(Box::new(Receivers));
    services::provide_aes67(Box::new(Aes67));
    services::provide_ntp(Box::new(Ntp));
    services::provide_router(Box::new(Router));
    services::provide_discovery(Box::new(Discovery));
    services::provide_hardware(Box::new(Hardware));
    services::provide_headphones(Box::new(Headphones));
    services::provide_nmos(Box::new(Nmos));
    services::provide_pipeline(Box::new(Pipeline));
    services::provide_cbc(Box::new(Cbc));
    services::provide_mxl_sdk(Box::new(MxlSdk));
}

/// Gives an argument as a string. Why: the dispatcher reads its arguments by position.
fn argument_text(arguments: &Value, position: usize) -> String {
    arguments[position].as_str().unwrap_or("").to_string()
}

/// Gives `{ok}` or `{err}` from a Result. Why: the stand-ins read the methods that can fail from it.
fn result_value(outcome: Result<Value, String>) -> Value {
    match outcome {
        Ok(value) => json!({"ok": value}),
        Err(failure) => json!({"err": failure}),
    }
}

/// Answers one stand-in call `{svc, m, a}` with the service of this rack: `{r: result}`. A method that is not in
/// the list gives `{r: null}`. Why: child.rs serves POST /__rack/svc with it.
pub fn dispatch(body: &[u8]) -> Value {
    let call: Value = serde_json::from_slice(body).unwrap_or_default();
    let (service, method, arguments) = (call["svc"].as_str().unwrap_or(""), call["m"].as_str().unwrap_or(""), &call["a"]);
    let answer = match (service, method) {
        ("aes67", "status") => services::aes67().status(),
        ("aes67", "stop_all") => json!(services::aes67().stop_all()),
        ("aes67", "groups") => json!(services::aes67().groups()),
        ("aes67", "control") => result_value(services::aes67().control(arguments[0].as_object().unwrap_or(&Map::new()))),
        ("aes67", "song") => json!(services::aes67().song()),
        ("ntp", "status") => services::ntp().status(),
        ("ntp", "clock_source") => services::ntp().clock_source(),
        ("router", "status") => services::router().status(),
        ("discovery", "status") => services::discovery().status(),
        ("discovery", "stop_all") => json!(services::discovery().stop_all()),
        ("discovery", "sources") => json!(services::discovery().sources()),
        ("discovery", "put_owned") => {
            services::discovery().put_owned(&argument_text(arguments, 0), arguments[1].as_array().cloned().unwrap_or_default());
            Value::Null
        }
        ("discovery", "owned") => services::discovery().owned(&argument_text(arguments, 0)),
        ("aoip", "snapshot") => services::aoip().snapshot(),
        ("aoip", "clock_status") => services::aoip().clock_status(),
        ("aoip", "ensure_started") => {
            services::aoip().ensure_started();
            Value::Null
        }
        ("aoip", "ptp_leader") => services::aoip().ptp_leader().map(|(grandmaster, domain)| json!([grandmaster, domain])).unwrap_or(Value::Null),
        ("aoip", "features") => services::aoip().features(),
        ("aoip", "parse_sdp") => services::aoip().parse_sdp(&argument_text(arguments, 0)),
        ("patchbay", "refresh_sources") => {
            services::patchbay().refresh_sources();
            Value::Null
        }
        ("patchbay", "apply_routes") => {
            services::patchbay().apply_routes();
            Value::Null
        }
        ("patchbay", "available_sources") => json!(services::patchbay().available_sources()),
        ("patchbay", "is_virtual_sink") => json!(services::patchbay().is_virtual_sink(&argument_text(arguments, 0))),
        ("patchbay", "physical_sink") => json!(services::patchbay().physical_sink()),
        ("patchbay", "selected_source") => json!(services::patchbay().selected_source()),
        ("patchbay", "set_selected_source") => {
            services::patchbay().set_selected_source(&argument_text(arguments, 0));
            Value::Null
        }
        ("patchbay", "source_meters") => services::patchbay().source_meters(),
        ("patchbay", "meter_levels") => services::patchbay().meter_levels(),
        ("receivers", "stop_point") => json!(services::receivers().stop_point()),
        ("receivers", "stop_receivers") => json!(services::receivers().stop_receivers()),
        ("receivers", "test_point_status") => services::receivers().test_point_status(),
        ("receivers", "receivers_status") => services::receivers().receivers_status(),
        ("receivers", "source_group") => json!(services::receivers().source_group(&argument_text(arguments, 0))),
        ("receivers", "connect") => result_value(services::receivers().connect(&argument_text(arguments, 0), arguments[1].as_str(), &argument_text(arguments, 2)).map(|_| Value::Null)),
        ("mxl", "start") => {
            services::mxl().start(&argument_text(arguments, 0));
            Value::Null
        }
        ("mxl", "stop") => {
            services::mxl().stop();
            Value::Null
        }
        ("mxl", "set_source") => {
            services::mxl().set_source(&argument_text(arguments, 0));
            Value::Null
        }
        ("mxl", "start_generator") => {
            services::mxl().start_generator(&argument_text(arguments, 0));
            Value::Null
        }
        ("mxl", "set_reference_tone") => {
            services::mxl().set_reference_tone(arguments[0].as_u64().unwrap_or(0) as usize, Some(arguments[1].clone()).filter(|specification| !specification.is_null()));
            Value::Null
        }
        ("mxl", "stop_generators") => json!(services::mxl().stop_generators()),
        ("mxl", "telemetry") => services::mxl().telemetry(),
        ("mxl", "scan_all_domains") => services::mxl().scan_all_domains(),
        ("mxl", "external_waveform") => services::mxl().external_waveform(&argument_text(arguments, 0)),
        ("mxl", "master_head") => {
            let (head, sequence) = services::mxl().master_head();
            json!([head, sequence])
        }
        ("mxl", "set_batch") => {
            services::mxl().set_batch(arguments[0].as_bool().unwrap_or(false));
            Value::Null
        }
        ("mxl", "batch_active") => json!(services::mxl().batch_active()),
        ("mxl", "wake_generator") => {
            services::mxl().wake_generator(&argument_text(arguments, 0));
            Value::Null
        }
        ("mxl", "describe") => services::mxl()
            .describe(&argument_text(arguments, 0))
            .map(|description| json!({"source": description.source, "fault": description.fault, "channels": description.channels.iter().map(|channel| json!({"label": channel.label, "track": channel.track, "info": channel.information, "params": channel.params})).collect::<Vec<_>>()}))
            .unwrap_or(Value::Null),
        ("hardware", "set") => result_value(services::hardware().set(&argument_text(arguments, 0), &argument_text(arguments, 1), arguments[2].as_bool().unwrap_or(false))),
        ("hardware", "has_link_from") => json!(services::hardware().has_link_from(&argument_text(arguments, 0))),
        ("hardware", "loopbacks") => json!(services::hardware().loopbacks(&argument_text(arguments, 0)).into_iter().map(|(module_id, source, sink, made_by_grid)| json!([module_id, source, sink, made_by_grid])).collect::<Vec<_>>()),
        ("headphones", "feeds_from") => json!(services::headphones().feeds_from(&argument_text(arguments, 0))),
        ("nmos", "nodes") => json!(services::nmos().nodes()),
        ("nmos", "aoip_or_inspect") => services::nmos().aoip_or_inspect(),
        ("nmos", "dante_addresses") => json!(services::nmos().dante_addresses()),
        ("pipeline", "inspect_full") => services::pipeline().inspect_full(),
        ("pipeline", "inspect_aoip") => services::pipeline().inspect_aoip(arguments[0].as_bool().unwrap_or(true)),
        ("cbc", "state") => services::cbc().state(),
        ("cbc", "poll_generator") => {
            services::cbc().poll_generator();
            Value::Null
        }
        ("cbc", "post_raw") => result_value(services::cbc().post_raw(&argument_text(arguments, 0), &from_hexadecimal(&argument_text(arguments, 1)), arguments[2].as_f64().unwrap_or(5.0)).map(|bytes| json!(hexadecimal_text(&bytes)))),
        ("cbc", "get") => {
            let owned_headers: Vec<(String, String)> = arguments[1].as_array().map(|list| list.iter().map(|pair| (pair[0].as_str().unwrap_or("").to_string(), pair[1].as_str().unwrap_or("").to_string())).collect()).unwrap_or_default();
            let headers: Vec<(&str, &str)> = owned_headers.iter().map(|(key, value)| (key.as_str(), value.as_str())).collect();
            result_value(services::cbc().get(&argument_text(arguments, 0), &headers, arguments[2].as_f64().unwrap_or(5.0)).map(|bytes| json!(hexadecimal_text(&bytes))))
        }
        ("mxl_sdk", "sdk_loaded") => json!(services::mxl_sdk().sdk_loaded()),
        ("mxl_sdk", "data_write") => result_value(services::mxl_sdk().data_write(&argument_text(arguments, 0), &argument_text(arguments, 1), &from_hexadecimal(&argument_text(arguments, 2))).map(Value::from)),
        ("mxl_sdk", "data_flows") => json!(services::mxl_sdk().data_flows()),
        ("mxl_sdk", "data_read") => result_value(services::mxl_sdk()
            .data_read(&argument_text(arguments, 0), arguments[1].as_u64().unwrap_or(0))
            .map(|(head, grains)| json!([head, grains.iter().map(|grain| hexadecimal_text(grain)).collect::<Vec<_>>()]))),
        ("mxl_sdk", "picture_probe") => result_value(services::mxl_sdk()
            .picture_probe(&argument_text(arguments, 0))
            .map(|probe| json!([probe.head, probe.luma_percent, probe.fingerprint]))),
        ("tally", tally_method) => super::tally::dispatch(tally_method, arguments),
        _ => Value::Null,
    };
    json!({"r": answer})
}
