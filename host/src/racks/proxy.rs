// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The services of another rack (wbs_plugin::services): a stand-in in each slot that no plugin of this rack fills,
//! and the dispatcher that answers the stand-ins of the other racks in the rack that provides the service.
//!
//! Why: a few plugins outside the engine rack ask a service of it (docs/PROCESSES.md §3): LTC switches its AES67
//! transmitter, SPROCKETS and the diagnostics read the NTP and PTP state, the DAs and ANC announce through discovery,
//! ANC reads the program meters and writes and reads its MXL data flows (mxl_sdk), BCP-008 reads the router, IS-07 SIG reads the flows. A stand-in sends the call as
//! JSON (`{svc, m, a}` to /__rack/svc) and the provider's process answers `{r}`. The audio is never in a call: the
//! stand-in Mxl reads the rings in shared memory itself (shm.rs, also `flow_pcm` for BPM and the watermark), and the
//! services that move audio in place (inserts, the GStreamer pipes, the receivers' private rings) stay in the engine
//! process with their users. With one process for each plugin (2026-12-13) the patchbay, hardware, headphones,
//! NMOS, pipeline and CBC services cross too.
//!
//! Why a separate file: the services across the processes are one job. A slot that this rack fills keeps its plugin.

use serde_json::{json, Map, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use wbs_plugin::services::{self, FlowDesc, FlowInfo, ChannelDesc};

/// Calls method `m` of service `svc` in the rack that provides it, with the arguments `a`. Null when no rack answers.
/// Why: each stand-in method is one call.
fn rpc(svc: &str, m: &str, a: Value) -> Value {
    let body = json!({"svc": svc, "m": m, "a": a}).to_string();
    match super::remote::call("POST", "/__rack/svc", Vec::new(), body.as_bytes()) {
        Ok(r) => r.json().get("r").cloned().unwrap_or(Value::Null),
        Err(_) => Value::Null,
    }
}

/// A value of the last `every`, else a new call. Why: a stand-in that a loop asks often (ANC asks the song and the
/// meters, BCP-008 the router) must not call the engine rack each time.
struct Cached {
    every: Duration,
    v: Mutex<Option<(Instant, Value)>>,
}

impl Cached {
    /// Makes an empty cache. Why: one for each method that a loop asks.
    const fn new(every: Duration) -> Cached {
        Cached { every, v: Mutex::new(None) }
    }
    /// Gives the kept value when it is young, else calls `f`. Why: see Cached.
    fn get(&self, f: impl FnOnce() -> Value) -> Value {
        let mut g = self.v.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((t, v)) = g.as_ref() {
            if t.elapsed() < self.every {
                return v.clone();
            }
        }
        let v = f();
        *g = Some((Instant::now(), v.clone()));
        v
    }
}

/// Gives the strings of a JSON array. Why: several methods give Vec<String>.
fn strings(v: &Value) -> Vec<String> {
    v.as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(String::from)).collect()).unwrap_or_default()
}

/// Gives a JSON object or an empty one. Why: the trait defaults are empty objects.
fn obj(v: Value) -> Value {
    if v.is_object() {
        v
    } else {
        Value::Object(Map::new())
    }
}

/// Gives a Result from `{ok}` / `{err}`. Why: the methods that can fail.
fn result(v: Value, absent: &str) -> Result<Value, String> {
    match (v.get("ok"), v.get("err")) {
        (Some(ok), _) => Ok(ok.clone()),
        (_, Some(e)) => Err(e.as_str().unwrap_or("error").to_string()),
        _ => Err(absent.to_string()),
    }
}

/// The AES67 transmitters of the engine rack. Why: LTC, the DAs and ANC switch and read them.
struct Aes67;
impl services::Aes67 for Aes67 {
    fn status(&self) -> Value {
        obj(rpc("aes67", "status", json!([])))
    }
    fn stop_all(&self) -> Vec<String> {
        strings(&rpc("aes67", "stop_all", json!([])))
    }
    fn groups(&self) -> Vec<String> {
        static C: Cached = Cached::new(Duration::from_secs(2));
        strings(&C.get(|| rpc("aes67", "groups", json!([]))))
    }
    fn control(&self, body: &Map<String, Value>) -> Result<Value, String> {
        result(rpc("aes67", "control", json!([body])), "no AES67 transmitters in this TAP")
    }
    fn song(&self) -> String {
        static C: Cached = Cached::new(Duration::from_secs(1));
        C.get(|| rpc("aes67", "song", json!([]))).as_str().unwrap_or("").to_string()
    }
}

/// The NTP client of the engine rack. Why: SPROCKETS and the diagnostics read it.
struct Ntp;
impl services::Ntp for Ntp {
    fn status(&self) -> Value {
        static C: Cached = Cached::new(Duration::from_millis(500));
        obj(C.get(|| rpc("ntp", "status", json!([]))))
    }
}

/// The router of the engine rack. Why: BCP-008 and the other racks show the routing.
struct Router;
impl services::Router for Router {
    fn status(&self) -> Value {
        static C: Cached = Cached::new(Duration::from_millis(500));
        C.get(|| rpc("router", "status", json!([])))
    }
}

/// Discovery in the engine rack. Why: the DAs and ANC announce their outputs through it.
struct Discovery;
impl services::Discovery for Discovery {
    fn status(&self) -> Value {
        obj(rpc("discovery", "status", json!([])))
    }
    fn stop_all(&self) -> Vec<String> {
        strings(&rpc("discovery", "stop_all", json!([])))
    }
    fn sources(&self) -> Vec<Value> {
        rpc("discovery", "sources", json!([])).as_array().cloned().unwrap_or_default()
    }
    fn put_owned(&self, owner: &str, outs: Vec<Value>) {
        rpc("discovery", "put_owned", json!([owner, outs]));
    }
    fn owned(&self, owner: &str) -> Value {
        obj(rpc("discovery", "owned", json!([owner])))
    }
}

/// The AoIP listener of the engine rack. Why: the diagnostics and ANC read the streams and the PTP leader.
struct Aoip;
impl services::Aoip for Aoip {
    fn snapshot(&self) -> Value {
        obj(rpc("aoip", "snapshot", json!([])))
    }
    fn ensure_started(&self) {
        rpc("aoip", "ensure_started", json!([]));
    }
    fn ptp_leader(&self) -> Option<(String, i64)> {
        static C: Cached = Cached::new(Duration::from_secs(1));
        let v = C.get(|| rpc("aoip", "ptp_leader", json!([])));
        Some((v.get(0)?.as_str()?.to_string(), v.get(1)?.as_i64()?))
    }
    fn features(&self) -> Value {
        obj(rpc("aoip", "features", json!([])))
    }
    fn parse_sdp(&self, text: &str) -> Value {
        rpc("aoip", "parse_sdp", json!([text]))
    }
}

/// The patchbay of the engine rack. Its stop (abandon_ship) and the check-in stay with the engine rack: the
/// supervisor sends the check-ins in its pulse, and each rack stops its own work. Why: ANC reads the program meters.
struct Patchbay;
impl services::Patchbay for Patchbay {
    fn refresh_sources(&self) {
        rpc("patchbay", "refresh_sources", json!([]));
    }
    fn apply_routes(&self) {
        rpc("patchbay", "apply_routes", json!([]));
    }
    fn available_sources(&self) -> Vec<Value> {
        rpc("patchbay", "available_sources", json!([])).as_array().cloned().unwrap_or_default()
    }
    fn is_virtual_sink(&self, name: &str) -> bool {
        rpc("patchbay", "is_virtual_sink", json!([name])).as_bool().unwrap_or(false)
    }
    fn physical_sink(&self) -> String {
        rpc("patchbay", "physical_sink", json!([])).as_str().unwrap_or("").to_string()
    }
    fn selected_source(&self) -> String {
        rpc("patchbay", "selected_source", json!([])).as_str().unwrap_or("").to_string()
    }
    fn set_selected_source(&self, name: &str) {
        rpc("patchbay", "set_selected_source", json!([name]));
    }
    fn source_meters(&self) -> Value {
        obj(rpc("patchbay", "source_meters", json!([])))
    }
    fn meter_levels(&self) -> Value {
        static C: Cached = Cached::new(Duration::from_millis(100));
        obj(C.get(|| rpc("patchbay", "meter_levels", json!([]))))
    }
}

/// The receivers of the engine rack (their state and IS-05 connect; not their PCM, which is audio).
/// Why: a protocol rack reads and connects receivers.
struct Receivers;
impl services::Receivers for Receivers {
    fn stop_point(&self) -> bool {
        rpc("receivers", "stop_point", json!([])).as_bool().unwrap_or(false)
    }
    fn stop_receivers(&self) -> bool {
        rpc("receivers", "stop_receivers", json!([])).as_bool().unwrap_or(false)
    }
    fn test_point_status(&self) -> Value {
        rpc("receivers", "test_point_status", json!([]))
    }
    fn receivers_status(&self) -> Value {
        rpc("receivers", "receivers_status", json!([]))
    }
    fn source_group(&self, flow_id: &str) -> Option<String> {
        rpc("receivers", "source_group", json!([flow_id])).as_str().map(String::from)
    }
    fn connect(&self, slot: &str, reference: Option<&str>, label: &str) -> Result<(), String> {
        result(rpc("receivers", "connect", json!([slot, reference, label])), "no receivers in this build").map(|_| ())
    }
}

/// The MXL engine as a rack without it sees it: each read of a flow from its ring in shared memory (shm.rs), each
/// control of the engine (generators, batch, telemetry) by a call to the engine rack.
/// Why: IS-07 SIG and BCP-008 read flows; no audio goes through the supervisor.
struct Mxl;
impl Mxl {
    /// Gives the flow `id`: one of this rack's own, else one in shared memory. Why: each read starts here.
    fn ring(id: &str) -> Option<Ring> {
        if let Some(f) = wbs_mxl::registered_flows().into_iter().find(|f| f.flow_id == id) {
            return Some(Ring::Own(f));
        }
        super::shm::find(id).map(Ring::Ext)
    }
}
/// A flow of this rack or of another process. Why: both are read the same way.
enum Ring {
    Own(std::sync::Arc<wbs_mxl::MxlFlow>),
    Ext(wbs_mxl::ExtFlow),
}
impl services::Mxl for Mxl {
    fn start(&self, source: &str) {
        rpc("mxl", "start", json!([source]));
    }
    fn stop(&self) {
        rpc("mxl", "stop", json!([]));
    }
    fn set_source(&self, source: &str) {
        rpc("mxl", "set_source", json!([source]));
    }
    fn start_generator(&self, name: &str) {
        rpc("mxl", "start_generator", json!([name]));
    }
    fn set_ref_tone(&self, n: usize, spec: Option<Value>) {
        rpc("mxl", "set_ref_tone", json!([n, spec]));
    }
    fn stop_generators(&self) -> Vec<String> {
        strings(&rpc("mxl", "stop_generators", json!([])))
    }
    fn telemetry(&self) -> Value {
        rpc("mxl", "telemetry", json!([]))
    }
    fn scan_all_domains(&self) -> Value {
        obj(rpc("mxl", "scan_all_domains", json!([])))
    }
    fn domain_id(&self) -> String {
        wbs_mxl::engine().domain_id()
    }
    fn external_waveform(&self, flow_id: &str) -> Value {
        rpc("mxl", "external_waveform", json!([flow_id]))
    }
    fn flow_ids(&self) -> Vec<String> {
        super::shm::flow_ids()
    }
    fn flow_info(&self, flow_id: &str) -> Option<FlowInfo> {
        // The facts only: a list of all flows must not make every ring (Ward-Beck-Audio-Tap#38).
        Some(match wbs_mxl::facts_only(|| Mxl::ring(flow_id))? {
            Ring::Own(f) => FlowInfo { flow_id: f.flow_id.clone(), label: f.label.clone(), domain_id: f.domain_id.clone(), channel_count: f.channel_count, sample_rate: f.sample_rate, quantum: f.quantum, buffer_length: f.buffer_length },
            Ring::Ext(f) => FlowInfo { flow_id: f.flow_id, label: f.label, domain_id: f.domain_id, channel_count: f.channel_count, sample_rate: f.sample_rate, quantum: f.quantum, buffer_length: f.buffer_length },
        })
    }
    fn write_head(&self, flow_id: &str) -> Option<usize> {
        match Mxl::ring(flow_id)? {
            Ring::Own(f) => Some(f.write_head()),
            Ring::Ext(f) => f.write_head(),
        }
    }
    fn write_index(&self, flow_id: &str) -> Option<u64> {
        match Mxl::ring(flow_id)? {
            Ring::Own(_) => None,
            Ring::Ext(f) => f.write_index(),
        }
    }
    fn read_planar(&self, flow_id: &str, start: usize, count: usize) -> Vec<Vec<f32>> {
        match Mxl::ring(flow_id) {
            Some(Ring::Own(f)) => f.read_planar(start, count),
            Some(Ring::Ext(f)) => f.read_planar(start, count),
            None => Vec::new(),
        }
    }
    fn flow_pcm(&self, flow_id: &str, since: i64, max_frames: usize) -> Option<wbs_common::PcmChunk> {
        let max = max_frames.clamp(256, 48000) as i64;
        let ring = Mxl::ring(flow_id)?;
        let (l, w, nch, sr) = match &ring {
            Ring::Own(f) => {
                f.birth();
                (f.buffer_length as i64, f.write_head() as i64, f.channel_count, f.sample_rate)
            }
            Ring::Ext(f) => (f.buffer_length as i64, f.write_head()? as i64, f.channel_count, f.sample_rate),
        };
        if since < 0 || l <= 0 {
            return Some(wbs_common::PcmChunk { payload: Vec::new(), cursor: w, channels: nch, sample_rate: sr, frames: 0 });
        }
        let mut since = since.rem_euclid(l);
        let mut avail = (w - since).rem_euclid(l);
        if avail > max {
            since = (w - max).rem_euclid(l);
            avail = max;
        }
        let planar = match &ring {
            Ring::Own(f) => f.read_planar(since as usize, avail as usize),
            Ring::Ext(f) => f.read_planar(since as usize, avail as usize),
        };
        // Planar little-endian f32: each channel after the other, as the engine's /pcm.
        let mut payload = Vec::with_capacity(nch * avail as usize * 4);
        for c in planar.iter().take(nch) {
            for v in c {
                payload.extend_from_slice(&v.to_le_bytes());
            }
        }
        Some(wbs_common::PcmChunk { payload, cursor: w, channels: nch, sample_rate: sr, frames: avail as usize })
    }
    fn master_head(&self) -> (usize, u64) {
        // The meter stream (patchbay process) asks it for each frame.
        static C: Cached = Cached::new(Duration::from_millis(30));
        let v = C.get(|| rpc("mxl", "master_head", json!([])));
        (v[0].as_u64().unwrap_or(0) as usize, v[1].as_u64().unwrap_or(0))
    }
    fn wbs_write_head(&self, flow_id: &str) -> Option<usize> {
        self.write_head(flow_id)
    }
    fn wbs_read_planar(&self, flow_id: &str, start: usize, count: usize) -> Vec<Vec<f32>> {
        self.read_planar(flow_id, start, count)
    }
    fn set_batch(&self, on: bool) {
        rpc("mxl", "set_batch", json!([on]));
    }
    fn batch_active(&self) -> bool {
        rpc("mxl", "batch_active", json!([])).as_bool().unwrap_or(false)
    }
    fn wake_generator(&self, flow_id: &str) {
        rpc("mxl", "wake_generator", json!([flow_id]));
    }
    fn describe(&self, flow_id: &str) -> Option<FlowDesc> {
        let v = rpc("mxl", "describe", json!([flow_id]));
        let s = |x: &Value, k: &str| x[k].as_str().unwrap_or("").to_string();
        v.is_object().then(|| FlowDesc {
            source: s(&v, "source"),
            fault: s(&v, "fault"),
            channels: v["channels"].as_array().map(|a| a.iter().map(|c| ChannelDesc { label: s(c, "label"), track: s(c, "track"), info: s(c, "info"), params: s(c, "params") }).collect()).unwrap_or_default(),
        })
    }
}

/// Gives bytes as hex text. Why: the CBC helper's bodies go in a JSON call (no base64 crate in the host).
fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Gives the bytes of hex text (an odd or bad digit ends the bytes). Why: see `hex`.
fn unhex(s: &str) -> Vec<u8> {
    s.as_bytes().chunks(2).map_while(|p| std::str::from_utf8(p).ok().and_then(|t| u8::from_str_radix(t, 16).ok())).collect()
}

/// The sound card links of the hardware process. Why: the patchbay and the headphones set and read them.
struct Hardware;
impl services::Hardware for Hardware {
    fn set(&self, source: &str, sink: &str, on: bool) -> Result<Value, String> {
        result(rpc("hardware", "set", json!([source, sink, on])), "no hardware outputs in this TAP")
    }
    fn has_link_from(&self, source: &str) -> bool {
        rpc("hardware", "has_link_from", json!([source])).as_bool().unwrap_or(false)
    }
    fn loopbacks(&self, mods: &str) -> Vec<(String, String, String, bool)> {
        let v = rpc("hardware", "loopbacks", json!([mods]));
        v.as_array()
            .map(|a| a.iter().map(|x| (x[0].as_str().unwrap_or("").to_string(), x[1].as_str().unwrap_or("").to_string(), x[2].as_str().unwrap_or("").to_string(), x[3].as_bool().unwrap_or(false))).collect())
            .unwrap_or_default()
    }
}

/// The monitors of the headphones process. Why: the hardware grid asks what a monitor listens to.
struct Headphones;
impl services::Headphones for Headphones {
    fn feeds_from(&self, bus: &str) -> bool {
        rpc("headphones", "feeds_from", json!([bus])).as_bool().unwrap_or(false)
    }
}

/// The NMOS / AoIP discovery of the nmos process. Why: the patchbay and the AoIP listener read the devices.
struct Nmos;
impl services::Nmos for Nmos {
    // The lists are large (each node with its senders): the status page and the sources ask both each second, so a
    // value is kept 1 s.
    fn nodes(&self) -> Vec<Value> {
        static C: Cached = Cached::new(Duration::from_secs(1));
        C.get(|| rpc("nmos", "nodes", json!([]))).as_array().cloned().unwrap_or_default()
    }
    fn aoip_or_inspect(&self) -> Value {
        static C: Cached = Cached::new(Duration::from_secs(1));
        obj(C.get(|| rpc("nmos", "aoip_or_inspect", json!([]))))
    }
    fn dante_ips(&self) -> Vec<String> {
        static C: Cached = Cached::new(Duration::from_secs(2));
        strings(&C.get(|| rpc("nmos", "dante_ips", json!([]))))
    }
}

/// The pipeline inspector of the pipeline process. Why: the patchbay and NMOS read its report.
struct Pipeline;
impl services::Pipeline for Pipeline {
    fn inspect_full(&self) -> Value {
        static C: Cached = Cached::new(Duration::from_secs(1));
        C.get(|| rpc("pipeline", "inspect_full", json!([])))
    }
    fn inspect_aoip(&self, use_cache: bool) -> Value {
        obj(rpc("pipeline", "inspect_aoip", json!([use_cache])))
    }
}

/// The CBC test set's client in the cbc process. Why: the patchbay and NMOS reach the test set through it.
struct Cbc;
impl services::Cbc for Cbc {
    fn state(&self) -> Value {
        static C: Cached = Cached::new(Duration::from_millis(500));
        obj(C.get(|| rpc("cbc", "state", json!([]))))
    }
    fn poll_generator(&self) {
        rpc("cbc", "poll_generator", json!([]));
    }
    fn post_raw(&self, url: &str, body: &[u8], timeout: f64) -> Result<Vec<u8>, String> {
        result(rpc("cbc", "post_raw", json!([url, hex(body), timeout])), "no CBC test set in this TAP").map(|v| unhex(v.as_str().unwrap_or("")))
    }
    fn get(&self, url: &str, headers: &[(&str, &str)], timeout: f64) -> Result<Vec<u8>, String> {
        result(rpc("cbc", "get", json!([url, headers, timeout])), "no CBC test set in this TAP").map(|v| unhex(v.as_str().unwrap_or("")))
    }
}

/// The ANC data flows of the mxl-sdk process (libmxl). Only the data calls cross: the reader switch and the audio
/// reads keep their inert defaults, as before this stand-in. Why: the ADC-40 chat room (anc process) writes and reads
/// its MXL data flows through them (ANC.WBSps.ca#1). The grains go as hex text, cut to their RFC 8331 length.
struct MxlSdk;
impl services::MxlSdk for MxlSdk {
    fn sdk_loaded(&self) -> bool {
        static C: Cached = Cached::new(Duration::from_secs(5));
        C.get(|| rpc("mxl_sdk", "sdk_loaded", json!([]))).as_bool().unwrap_or(false)
    }
    fn data_write(&self, key: &str, label: &str, grain: &[u8]) -> Result<String, String> {
        result(rpc("mxl_sdk", "data_write", json!([key, label, hex(grain)])), "no MXL SDK in this TAP").map(|v| v.as_str().unwrap_or("").to_string())
    }
    fn data_flows(&self) -> Vec<Value> {
        static C: Cached = Cached::new(Duration::from_secs(2));
        C.get(|| rpc("mxl_sdk", "data_flows", json!([]))).as_array().cloned().unwrap_or_default()
    }
    fn data_read(&self, flow_id: &str, after: u64) -> Result<(u64, Vec<Vec<u8>>), String> {
        let v = result(rpc("mxl_sdk", "data_read", json!([flow_id, after])), "no MXL SDK in this TAP")?;
        let grains = v[1].as_array().map(|g| g.iter().map(|x| unhex(x.as_str().unwrap_or(""))).collect()).unwrap_or_default();
        Ok((v[0].as_u64().unwrap_or(after), grains))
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
fn arg_s(a: &Value, i: usize) -> String {
    a[i].as_str().unwrap_or("").to_string()
}

/// Gives `{ok}` or `{err}` from a Result. Why: the stand-ins read the methods that can fail from it.
fn res(r: Result<Value, String>) -> Value {
    match r {
        Ok(v) => json!({"ok": v}),
        Err(e) => json!({"err": e}),
    }
}

/// Answers one stand-in call `{svc, m, a}` with the service of this rack: `{r: result}`. A method that is not in
/// the list gives `{r: null}`. Why: child.rs serves POST /__rack/svc with it.
pub fn dispatch(body: &[u8]) -> Value {
    let v: Value = serde_json::from_slice(body).unwrap_or_default();
    let (svc, m, a) = (v["svc"].as_str().unwrap_or(""), v["m"].as_str().unwrap_or(""), &v["a"]);
    let r = match (svc, m) {
        ("aes67", "status") => services::aes67().status(),
        ("aes67", "stop_all") => json!(services::aes67().stop_all()),
        ("aes67", "groups") => json!(services::aes67().groups()),
        ("aes67", "control") => res(services::aes67().control(a[0].as_object().unwrap_or(&Map::new()))),
        ("aes67", "song") => json!(services::aes67().song()),
        ("ntp", "status") => services::ntp().status(),
        ("router", "status") => services::router().status(),
        ("discovery", "status") => services::discovery().status(),
        ("discovery", "stop_all") => json!(services::discovery().stop_all()),
        ("discovery", "sources") => json!(services::discovery().sources()),
        ("discovery", "put_owned") => {
            services::discovery().put_owned(&arg_s(a, 0), a[1].as_array().cloned().unwrap_or_default());
            Value::Null
        }
        ("discovery", "owned") => services::discovery().owned(&arg_s(a, 0)),
        ("aoip", "snapshot") => services::aoip().snapshot(),
        ("aoip", "ensure_started") => {
            services::aoip().ensure_started();
            Value::Null
        }
        ("aoip", "ptp_leader") => services::aoip().ptp_leader().map(|(g, d)| json!([g, d])).unwrap_or(Value::Null),
        ("aoip", "features") => services::aoip().features(),
        ("aoip", "parse_sdp") => services::aoip().parse_sdp(&arg_s(a, 0)),
        ("patchbay", "refresh_sources") => {
            services::patchbay().refresh_sources();
            Value::Null
        }
        ("patchbay", "apply_routes") => {
            services::patchbay().apply_routes();
            Value::Null
        }
        ("patchbay", "available_sources") => json!(services::patchbay().available_sources()),
        ("patchbay", "is_virtual_sink") => json!(services::patchbay().is_virtual_sink(&arg_s(a, 0))),
        ("patchbay", "physical_sink") => json!(services::patchbay().physical_sink()),
        ("patchbay", "selected_source") => json!(services::patchbay().selected_source()),
        ("patchbay", "set_selected_source") => {
            services::patchbay().set_selected_source(&arg_s(a, 0));
            Value::Null
        }
        ("patchbay", "source_meters") => services::patchbay().source_meters(),
        ("patchbay", "meter_levels") => services::patchbay().meter_levels(),
        ("receivers", "stop_point") => json!(services::receivers().stop_point()),
        ("receivers", "stop_receivers") => json!(services::receivers().stop_receivers()),
        ("receivers", "test_point_status") => services::receivers().test_point_status(),
        ("receivers", "receivers_status") => services::receivers().receivers_status(),
        ("receivers", "source_group") => json!(services::receivers().source_group(&arg_s(a, 0))),
        ("receivers", "connect") => res(services::receivers().connect(&arg_s(a, 0), a[1].as_str(), &arg_s(a, 2)).map(|_| Value::Null)),
        ("mxl", "start") => {
            services::mxl().start(&arg_s(a, 0));
            Value::Null
        }
        ("mxl", "stop") => {
            services::mxl().stop();
            Value::Null
        }
        ("mxl", "set_source") => {
            services::mxl().set_source(&arg_s(a, 0));
            Value::Null
        }
        ("mxl", "start_generator") => {
            services::mxl().start_generator(&arg_s(a, 0));
            Value::Null
        }
        ("mxl", "set_ref_tone") => {
            services::mxl().set_ref_tone(a[0].as_u64().unwrap_or(0) as usize, Some(a[1].clone()).filter(|s| !s.is_null()));
            Value::Null
        }
        ("mxl", "stop_generators") => json!(services::mxl().stop_generators()),
        ("mxl", "telemetry") => services::mxl().telemetry(),
        ("mxl", "scan_all_domains") => services::mxl().scan_all_domains(),
        ("mxl", "external_waveform") => services::mxl().external_waveform(&arg_s(a, 0)),
        ("mxl", "master_head") => {
            let (h, s) = services::mxl().master_head();
            json!([h, s])
        }
        ("mxl", "set_batch") => {
            services::mxl().set_batch(a[0].as_bool().unwrap_or(false));
            Value::Null
        }
        ("mxl", "batch_active") => json!(services::mxl().batch_active()),
        ("mxl", "wake_generator") => {
            services::mxl().wake_generator(&arg_s(a, 0));
            Value::Null
        }
        ("mxl", "describe") => services::mxl()
            .describe(&arg_s(a, 0))
            .map(|d| json!({"source": d.source, "fault": d.fault, "channels": d.channels.iter().map(|c| json!({"label": c.label, "track": c.track, "info": c.info, "params": c.params})).collect::<Vec<_>>()}))
            .unwrap_or(Value::Null),
        ("hardware", "set") => res(services::hardware().set(&arg_s(a, 0), &arg_s(a, 1), a[2].as_bool().unwrap_or(false))),
        ("hardware", "has_link_from") => json!(services::hardware().has_link_from(&arg_s(a, 0))),
        ("hardware", "loopbacks") => json!(services::hardware().loopbacks(&arg_s(a, 0)).into_iter().map(|(m, s, k, g)| json!([m, s, k, g])).collect::<Vec<_>>()),
        ("headphones", "feeds_from") => json!(services::headphones().feeds_from(&arg_s(a, 0))),
        ("nmos", "nodes") => json!(services::nmos().nodes()),
        ("nmos", "aoip_or_inspect") => services::nmos().aoip_or_inspect(),
        ("nmos", "dante_ips") => json!(services::nmos().dante_ips()),
        ("pipeline", "inspect_full") => services::pipeline().inspect_full(),
        ("pipeline", "inspect_aoip") => services::pipeline().inspect_aoip(a[0].as_bool().unwrap_or(true)),
        ("cbc", "state") => services::cbc().state(),
        ("cbc", "poll_generator") => {
            services::cbc().poll_generator();
            Value::Null
        }
        ("cbc", "post_raw") => res(services::cbc().post_raw(&arg_s(a, 0), &unhex(&arg_s(a, 1)), a[2].as_f64().unwrap_or(5.0)).map(|b| json!(hex(&b)))),
        ("cbc", "get") => {
            let hs: Vec<(String, String)> = a[1].as_array().map(|l| l.iter().map(|p| (p[0].as_str().unwrap_or("").to_string(), p[1].as_str().unwrap_or("").to_string())).collect()).unwrap_or_default();
            let hr: Vec<(&str, &str)> = hs.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            res(services::cbc().get(&arg_s(a, 0), &hr, a[2].as_f64().unwrap_or(5.0)).map(|b| json!(hex(&b))))
        }
        ("mxl_sdk", "sdk_loaded") => json!(services::mxl_sdk().sdk_loaded()),
        ("mxl_sdk", "data_write") => res(services::mxl_sdk().data_write(&arg_s(a, 0), &arg_s(a, 1), &unhex(&arg_s(a, 2))).map(Value::from)),
        ("mxl_sdk", "data_flows") => json!(services::mxl_sdk().data_flows()),
        ("mxl_sdk", "data_read") => res(services::mxl_sdk()
            .data_read(&arg_s(a, 0), a[1].as_u64().unwrap_or(0))
            .map(|(head, g)| json!([head, g.iter().map(|b| hex(b)).collect::<Vec<_>>()]))),
        ("tally", m) => super::tally::dispatch(m, a),
        _ => Value::Null,
    };
    json!({"r": r})
}
