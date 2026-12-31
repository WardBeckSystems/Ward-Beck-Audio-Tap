// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MXL (Media eXchange Layer) application (crate wbs-mxl-app): the engine, its generators and its /api/mxl routes. It is the port of
//! mxl_engine.py: MXL domains and flows (the EBU (European Broadcasting Union) DMF (Dynamic Media Facility)) in
//! POSIX (Portable Operating System Interface) shared memory.
//!
//! Why: the Tap carries all audio through MXL flows. This engine writes the program bus and the generators, scans
//! all domains, and gives the flows to the router, the meters and the pages. The ring format itself is in the shell
//! library wbs-mxl (utils/mxl), so that no plugin depends on this application.
//!
//! CONTRACT: other modules use the pub items. Keep their signatures. The layout on disk under wbs_common::shared_memory_base() must
//! stay byte-identical to the Python (domain_def.json, flow_def.json, 64-byte "MXL1" data header, planar Float32
//! channels).
//!
//! The engine has:
//! - The domain and flow hierarchy in POSIX shared memory (<shared memory base>/<domain>/<flow>/).
//! - De-interleaved ring buffers for continuous Float32 audio (audio/float32).
//! - SMPTE (Society of Motion Picture and Television Engineers) 2059-1 timestamp indexes in nanoseconds of
//!   TAI (International Atomic Time).
//! - Lock-free ring writes, and read-only (PROT_READ) maps for the readers.
//! - The slices at the ring end (wrappedMultiBufferSlice).
//! - The live capture from PipeWire / ALSA (Advanced Linux Sound Architecture) (parec) into MXL shared memory.
//!
//! This file holds the engine (`MxlEngine`), its flows, its start and stop, and its generators' switches. Other
//! files:
//! - workers.rs: the threads of the engine (the capture bridge, the tones, the Bit Spitter, the meters).
//! - testsignals.rs: the Ward-Beck Test Signals domain and its catalog.
//! - scan.rs: the scan of all domains, the home domain of each flow, and the external flows.
//! - readout.rs: the PCM (Pulse-Code Modulation), the levels and the waveform of one flow, for the API (Application
//!   Programming Interface).
//! - multichannel.rs, reftones.rs, spitters.rs, arpeggio.rs, shepard.rs, batch.rs: the other generators.
//! - plugin.rs: the plugin that connects the engine to the Tap host.
//! - tests.rs: the unit tests.

// The connection to the host: the routes, the services and the start (plugin.rs).
pub mod plugin;

/// Plugs the application into the Tap: its routes and service (plugin.rs), then its generators' parameters
/// (parameters.rs).
///
/// Why: the host calls it at start (plug_all, made from host/Cargo.toml).
pub fn plug() {
    plugin::plug();
    wbs_plugin::params::declare(parameters::params());
}
// The 8-channel ID and diagonal generator flows.
mod multichannel;
// The Bit Spitter's own flows, 1 / 2 / 4 / 8 / 16 channels (GET / POST /api/bitspitter/<n>), the arpeggio and the batch.
pub mod arpeggio;
pub mod shepard;
pub mod spitters;
pub mod batch;
/// The POD-33's four reference tones, each its own flow.
pub mod reftones;
pub mod ot157;
mod parameters;
mod graph;
// The fault folding of the signal map (GET /api/graph).
mod faults;
mod pairdesc;
mod readout;
mod scan;
mod service;
#[cfg(test)]
mod tests;
mod testsignals;
mod tapcard;
mod burst;
mod workers;
pub use testsignals::{synthesize_test_signal_buffer, test_signals_catalog, test_signals_catalog_for, TestSignalFlow};
use readout::ExternalEntry;
use testsignals::release_locks;
use workers::terminate;

// The ring library (utils/mxl, a shell library): MxlFlow, the ring format, the flow registry, the writers.
pub use wbs_mxl::*;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::fs::{self, File, OpenOptions};
use std::io::Read;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use wbs_common::{self as util, PcmChunk};

/// The state of the engine that its threads share: the flows, the generator switches, the threads, the capture
/// child, the locks of the Test Signals files and the caches of external flows.
///
/// Why: the worker threads hold an `Arc<Inner>`, so that the engine and its threads use the same state.
struct Inner {
    base: String,
    domain_id: String,
    flows: Vec<Arc<MxlFlow>>, // master, tone, low tone, bit spitter, reference 2 … 4, then the 8-channel flows
    tone_enabled: AtomicBool,
    bit_enabled: AtomicBool,
    tone_thread: Mutex<Option<JoinHandle<()>>>,
    bit_thread: Mutex<Option<JoinHandle<()>>>,
    bridge_thread: Mutex<Option<JoinHandle<()>>>,
    meter_thread: Mutex<Option<JoinHandle<()>>>,
    bridge_child: Mutex<Option<Child>>,
    shutdown: AtomicBool,
    active_source: Mutex<String>,
    lock_files: Mutex<Vec<File>>,
    external_cache: Mutex<HashMap<String, ExternalEntry>>,
    external_rings: Mutex<HashMap<String, readout::RingEntry>>,
    external_flows: Mutex<HashMap<String, (f64, ExternalFlow)>>,
    multi: multichannel::Generators,
}

/// The MXL engine: the flows that this Tap writes, and the access to all other flows.
///
/// Why: one object owns the engine flows and threads; the routes and the services call it.
pub struct MxlEngine {
    inner: Arc<Inner>,
}

/// Gives the engine of the process (Python: MXL_ENGINE = MxlEngine()). The first call makes it.
///
/// Why: there is one engine for each Tap. The routes, the services and the generators share it.
pub fn engine() -> &'static MxlEngine {
    static ENGINE: OnceLock<MxlEngine> = OnceLock::new();
    ENGINE.get_or_init(|| MxlEngine::with_base(ENGINE_DOMAIN_ID, &util::shared_memory_base()))
}

/// Gives true when the thread in `slot` runs. Why: the engine starts a thread only when none runs.
fn alive(slot: &Mutex<Option<JoinHandle<()>>>) -> bool {
    slot.lock().unwrap().as_ref().map(|handle| !handle.is_finished()).unwrap_or(false)
}

/// Paces a generator: block `k` is due at `k * interval` after `start`. While the Tap sleeps (wbs_common::demand),
/// it waits until something needs the Tap. Then it starts its clock again, and does not try to catch up.
///
/// Why: the generators write in real time. After a sleep, a fast catch-up would write many blocks at once.
fn sleep_until(start: &mut Instant, block_index: &mut u64, interval: f64) {
    if util::demand::wait_awake() {
        *start = Instant::now();
        *block_index = 0;
        return;
    }
    let (start, block_index) = (*start, *block_index);
    let target = start + Duration::from_secs_f64(interval * block_index as f64);
    let now = Instant::now();
    if target > now {
        std::thread::sleep(target - now);
    }
}

impl Inner {
    /// Gives true until the engine or the Tap stops. Why: each worker loop checks it.
    fn running(&self) -> bool {
        !self.shutdown.load(Ordering::Acquire) && !util::is_shutting_down()
    }

    /// Gives the master flow (wbs-flow-master-stereo). Why: the capture bridge writes it.
    fn master(&self) -> &Arc<MxlFlow> {
        &self.flows[0]
    }

    /// Gives the POD-33 tone flow (reference 1). Why: the tone worker writes it.
    fn tone(&self) -> &Arc<MxlFlow> {
        &self.flows[1]
    }

    /// Gives the POD-33 400 / 100 hertz flow (the router's X67-3). Why: the tone worker writes it with the 1 kilohertz tone.
    fn low_tone(&self) -> &Arc<MxlFlow> {
        &self.flows[2]
    }

    /// Gives the M446 OT157 oscillator's flow. Why: the tone worker writes it.
    fn oscillator(&self) -> Option<&Arc<MxlFlow>> {
        self.flows.iter().find(|flow| flow.flow_id == ot157::FLOW_ID)
    }

    /// Gives the Bit Spitter flow (walking 1s). Why: the Bit Spitter worker writes it.
    fn bit_spitter(&self) -> &Arc<MxlFlow> {
        &self.flows[3]
    }
}



/// Gives the number of channels that the bridge reads from a source: six from the TAP's 5.1 points, else two.
/// Why: the bridge reads a 5.1 point whole.
pub fn source_channels(source: &str) -> usize {
    wbs_plugin::buses::bus_channels(source)
}

/// The frequency of the POD-33 low tone flow, in hertz (400 or 100). Why: the router's X67-3 switch sets it.
static LOW_TONE_HERTZ: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(400);

/// Gives the frequency of the POD-33 low tone flow (400 or 100 hertz, the router's X67-3 switch).
/// Why: the tone worker and the flow description read it.
pub fn low_tone_hertz() -> u32 {
    LOW_TONE_HERTZ.load(Ordering::Relaxed)
}

/// Sets the low tone frequency. Only 400 and 100 hertz are accepted.
///
/// Why: POST /api/mxl/low_tone (the router's X67-3 switch) sets it.
pub fn set_low_tone_hertz(hertz: u32) -> Result<u32, String> {
    if hertz != 400 && hertz != 100 {
        return Err("hz must be 400 or 100".into());
    }
    LOW_TONE_HERTZ.store(hertz, Ordering::Relaxed);
    Ok(hertz)
}

impl MxlEngine {
    /// Makes an engine under `shared_memory_base` (Python: MxlEngine(domain_id) with SHM_BASE_DIR). It makes the engine flows
    /// and publishes the Ward-Beck Test Signals domain.
    ///
    /// Why: `engine()` makes the process engine with it, and the tests make engines in their own folders.
    pub fn with_base(domain_id: &str, shared_memory_base: &str) -> MxlEngine {
        // The router's transmitters X67-1 … 4 are 5.1: L R C LFE (Low-Frequency Effects) Ls Rs, with a stereo source on L / R
        // (user, 2026-12-04: "make them 6-ch"). The ids stay the same for the readers that know them.
        let make_flow = |id: &str, label: &str, kind: &str| {
            Arc::new(MxlFlow::new(shared_memory_base, domain_id, id, label, 48000, 6, 480000, 256, kind))
        };
        let mut flows = vec![
            make_flow("wbs-flow-master-stereo", "Ward-Beck Master Bus (Float32 5.1)", "program"),
            make_flow("wbs-flow-ref-tone", "Ward-Beck POD-33 Precision Tone Flow (Float32 5.1)", "generator"),
            // The router's transmitters in order (X67-1 … 4). The AES67 groups .1 … .4 follow this list.
            make_flow("wbs-flow-ref-tone-low", "Ward-Beck POD-33 400 / 100 Hz Tone Flow (Float32 5.1)", "generator"),
            make_flow(
                "wbs-flow-bit-spitter",
                "Ward-Beck M452S Bit Spitter Flow (Float32 5.1)",
                "generator",
            ),
        ];
        // The POD-33's reference tones 2 … 4, each in its own flow (reftones.rs). Reference 1 is wbs-flow-ref-tone above.
        flows.extend((1..reftones::REFERENCE_TONES).map(|tone_index| make_flow(&reftones::flow_id(tone_index), &reftones::label(tone_index), "generator")));
        flows.extend(multichannel::flows(shared_memory_base, domain_id));
        // the TAP CARD: the 16 outputs of the ALSA card "wbs_tap" (tapcard.rs), last so no index above moves
        flows.push(Arc::new(MxlFlow::new(shared_memory_base, domain_id, tapcard::FLOW_ID, "TAP CARD 16 (ALSA wbs_tap)", 48000, tapcard::CHANNELS, 480000, 256, "program")));
        // the M446 OT157 oscillator (ot157.rs), after the TAP CARD so no index above moves
        flows.push(Arc::new(MxlFlow::new(shared_memory_base, domain_id, ot157::FLOW_ID, ot157::LABEL, 48000, 6, 480000, 256, "generator")));
        let made_engine = MxlEngine {
            inner: Arc::new(Inner {
                base: shared_memory_base.to_string(),
                domain_id: domain_id.to_string(),
                flows,
                tone_enabled: AtomicBool::new(true),
                bit_enabled: AtomicBool::new(true),
                tone_thread: Mutex::new(None),
                bit_thread: Mutex::new(None),
                bridge_thread: Mutex::new(None),
                meter_thread: Mutex::new(None),
                bridge_child: Mutex::new(None),
                shutdown: AtomicBool::new(false),
                active_source: Mutex::new(DEFAULT_SOURCE.to_string()),
                lock_files: Mutex::new(Vec::new()),
                external_cache: Mutex::new(HashMap::new()),
                external_rings: Mutex::new(HashMap::new()),
                external_flows: Mutex::new(HashMap::new()),
                multi: multichannel::Generators::new(),
            }),
        };
        made_engine.publish_wbs_test_signals_domain();
        made_engine
    }

    /// Gives the engine's domain id. Why: new flows and the API use it.
    pub fn domain_id(&self) -> String {
        self.inner.domain_id.clone()
    }

    /// Gives the shared-memory root of this engine. Why: the scans and the other writers use it.
    pub fn shared_memory_base_directory(&self) -> String {
        self.inner.base.clone()
    }

    /// Gives the source that the capture bridge reads. Why: the status and the flow description show it.
    pub fn active_source(&self) -> String {
        self.inner.active_source.lock().unwrap().clone()
    }

    /// Gives the generator switches like Python generators_enabled: [("tone", on), ("bit_spitter", on)], then the
    /// 8-channel generators.
    ///
    /// Why: `start` starts the generators that are on, and the API shows the switches.
    pub fn generators_enabled(&self) -> Vec<(String, bool)> {
        let mut switches = vec![
            ("tone".into(), self.inner.tone_enabled.load(Ordering::Acquire)),
            ("bit_spitter".into(), self.inner.bit_enabled.load(Ordering::Acquire)),
        ];
        switches.extend(multichannel::generators_enabled(&self.inner));
        switches
    }

    /// Gives the engine's generators as devices (GET /api/plugins): reference tones 1 … 4, the 400 / 100 hertz tone, the walking-1s
    /// Bit Spitter, the two 8-channel generators, then the Bit Spitters, the arpeggio and the batch. It is fast: it
    /// reads flags and thread handles, and makes nothing.
    ///
    /// Why: each plugin lists its instances (Plugin::devices).
    pub fn devices(&self) -> Vec<wbs_plugin::Device> {
        let inner = &self.inner;
        let tone = inner.tone_enabled.load(Ordering::Acquire) && alive(&inner.tone_thread);
        let bit = inner.bit_enabled.load(Ordering::Acquire) && alive(&inner.bit_thread);
        let device_of = |flow: &Arc<MxlFlow>, on: bool, endpoints: Vec<String>| wbs_plugin::Device {
            id: flow.flow_id.trim_start_matches("wbs-flow-").to_string(),
            label: flow.label.clone(),
            kind: "generator".into(),
            on,
            writes: vec![flow.flow_id.clone()],
            endpoints,
            extra: json!({"channels": flow.channel_count, "rate": flow.sample_rate}),
            ..Default::default()
        };
        // Reference 1 is flows[1]. References 2 … 4 are flows[4 …].
        let mut devices: Vec<wbs_plugin::Device> = (0..reftones::REFERENCE_TONES)
            .filter_map(|tone_index| inner.flows.get(if tone_index == 0 { 1 } else { 3 + tone_index }).map(|flow| device_of(flow, tone && reftones::is_on(tone_index), vec![])))
            .collect();
        devices.push(device_of(inner.low_tone(), tone, vec!["/api/mxl/low_tone".into()]));
        devices.push(device_of(inner.bit_spitter(), bit, vec![]));
        devices.extend(inner.oscillator().map(|flow| device_of(flow, tone && ot157::is_on(), vec!["/api/mxl/ot157".into()])));
        let first_eight_channel_flow = 3 + reftones::REFERENCE_TONES;
        devices.extend(inner.flows.iter().skip(first_eight_channel_flow).filter(|flow| flow.flow_id != tapcard::FLOW_ID && flow.flow_id != ot157::FLOW_ID).enumerate().map(|(generator_index, flow)| device_of(flow, multichannel::running(inner, generator_index), vec![])));
        devices.extend(spitters::devices());
        devices.push(arpeggio::device());
        devices.extend(shepard::devices());
        devices.extend(batch::devices());
        devices
    }

    /// Gives an engine flow, or a live generator or registered flow (spitters::live_flows), by its id. Why: `Locate::flow` and the API find flows with it.
    pub fn flow(&self, flow_id: &str) -> Option<Arc<MxlFlow>> {
        self.inner.flows.iter().find(|flow| flow.flow_id == flow_id).cloned()
            .or_else(|| spitters::live_flows().into_iter().find(|flow| flow.flow_id == flow_id))
    }

    /// Gives the master flow. Why: the callers read the program bus.
    pub fn master_flow(&self) -> Arc<MxlFlow> {
        self.inner.master().clone()
    }

    /// Gives the POD-33 tone flow (reference 1). Why: the callers read the reference tone.
    pub fn tone_flow(&self) -> Arc<MxlFlow> {
        self.inner.tone().clone()
    }

    /// Gives the Bit Spitter flow. Why: the callers read the walking-1s signal.
    pub fn bit_spitter_flow(&self) -> Arc<MxlFlow> {
        self.inner.bit_spitter().clone()
    }

    /// Gives the ids of the engine flows and the live generator and registered flows. With one process per rack, it
    /// also gives the flows that the other racks write in the home domain (`rack_flow_ids`). Why: the pickers, the
    /// AES67 transmitters and `Locate::flow_ids` list them.
    pub fn flow_ids(&self) -> Vec<String> {
        let mut flow_ids: Vec<String> = self.inner.flows.iter().chain(spitters::live_flows().iter()).map(|flow| flow.flow_id.clone()).collect();
        if wbs_plugin::process::rack().is_some() {
            for id in self.rack_flow_ids() {
                if !flow_ids.contains(&id) {
                    flow_ids.push(id);
                }
            }
        }
        flow_ids
    }

    /// Gives the ids of the Ward-Beck rings in the home domain folder (a folder with ring.header or a listed
    /// flow_def.json). In one process
    /// these are the engine's own flows; with one process per rack, also those of the other racks.
    ///
    /// Why: a flow of another rack (a PL400 player, a fader output) is a flow of the Tap, as in one process
    /// (docs/PROCESSES.md §3). The reads go through `external_flow` (wbs_mxl::ExternalFlow::native).
    fn rack_flow_ids(&self) -> Vec<String> {
        let Some(home) = std::path::Path::new(self.inner.master().flow_folder()).parent().map(|parent| parent.to_path_buf()) else { return Vec::new() };
        let Ok(entries) = std::fs::read_dir(home) else { return Vec::new() };
        let id_of = |folder: std::path::PathBuf| -> Option<String> {
            let definition: serde_json::Value = serde_json::from_slice(&std::fs::read(folder.join("flow_def.json")).ok()?).ok()?;
            definition["flow_id"].as_str().map(String::from)
        };
        // A folder with a ring, or with only the flow_def.json of an unborn flow of another process (WBS_RINGS_LISTED):
        // its ring is born at its first read (external_flow asks its writer).
        let mut ids: Vec<String> = entries.flatten().map(|entry| entry.path()).filter(|folder| folder.join("ring.header").exists() || folder.join("flow_def.json").exists()).filter_map(id_of).collect();
        ids.sort();
        ids
    }

    /// Starts the engine on `source_device`: opens the flows, publishes the Test Signals domain, and starts the
    /// bridge, the generators that are on, the meters and the Bit Spitters.
    ///
    /// Why: the plugin's start calls it when the Tap starts.
    pub fn start(&self, source_device: &str) {
        let inner = &self.inner;
        *inner.active_source.lock().unwrap() = source_device.to_string();
        inner.shutdown.store(false, Ordering::Release);
        for flow in &inner.flows {
            flow.ensure_open();
        }
        self.publish_wbs_test_signals_domain();

        if !alive(&inner.bridge_thread) {
            let inner_for_thread = inner.clone();
            *inner.bridge_thread.lock().unwrap() = Some(wbs_common::spawn_named("mxl-bridge", move || inner_for_thread.edge_bridge_worker()));
        }
        for (name, on) in self.generators_enabled() {
            if on {
                self.start_generator(&name);
            }
        }
        if !alive(&inner.meter_thread) {
            let inner_for_thread = inner.clone();
            *inner.meter_thread.lock().unwrap() = Some(wbs_common::spawn_named("mxl-meter", move || inner_for_thread.meter_worker()));
        }
        spitters::on_engine_start(&inner.base, &inner.domain_id);
        if let Some(flow) = inner.flows.iter().find(|flow| flow.flow_id == tapcard::FLOW_ID).cloned() {
            static CARD: AtomicBool = AtomicBool::new(false);
            if !CARD.swap(true, Ordering::AcqRel) {
                let inner_for_thread = inner.clone();
                wbs_common::spawn_named("mxl-tapcard", move || {
                    inner_for_thread.tap_card_worker(flow);
                    CARD.store(false, Ordering::Release);
                });
            }
        }
    }

    /// Stops all workers, stops the parec bridge, closes the flows and releases the flocks.
    ///
    /// Why: the Tap stops the engine when it stops, so that no child process or lock stays.
    pub fn stop(&self) {
        let inner = &self.inner;
        inner.shutdown.store(true, Ordering::Release);
        if let Some(child) = inner.bridge_child.lock().unwrap().as_ref() {
            terminate(child);
        }
        for flow in &inner.flows {
            flow.close();
        }
        spitters::on_engine_stop();
        release_locks(&mut inner.lock_files.lock().unwrap());
    }

    /// Sets a new source device. The bridge stops its capture and starts again on the new source.
    ///
    /// Why: the user selects the source of the master flow.
    pub fn set_source(&self, source_device: &str) {
        let mut current = self.inner.active_source.lock().unwrap();
        if *current != source_device {
            *current = source_device.to_string();
            drop(current);
            if let Some(child) = self.inner.bridge_child.lock().unwrap().as_ref() {
                terminate(child);
            }
        }
    }

    /// Starts an internal ring generator ('tone', 'bit_spitter' or an 8-channel generator), or starts it again.
    ///
    /// Why: the API and `start` turn the generators on.
    pub fn start_generator(&self, name: &str) {
        let inner = &self.inner;
        let (flag, slot): (&AtomicBool, &Mutex<Option<JoinHandle<()>>>) = match name {
            "tone" => (&inner.tone_enabled, &inner.tone_thread),
            "bit_spitter" => (&inner.bit_enabled, &inner.bit_thread),
            _ => return multichannel::start_generator(inner, name),
        };
        flag.store(true, Ordering::Release);
        if alive(slot) {
            return;
        }
        let inner_for_thread = inner.clone();
        let handle = if name == "tone" {
            wbs_common::spawn_named("mxl-tone", move || inner_for_thread.tone_worker())
        } else {
            wbs_common::spawn_named("mxl-bitspitter", move || inner_for_thread.bit_spitter_worker())
        };
        *slot.lock().unwrap() = Some(handle);
    }

    /// Stops every internal ring generator and silences its ring. Gives the ids of the cleared flows.
    ///
    /// Why: the user can stop all test signals at once.
    pub fn stop_generators(&self) -> Vec<String> {
        let inner = &self.inner;
        inner.tone_enabled.store(false, Ordering::Release);
        inner.bit_enabled.store(false, Ordering::Release);
        for slot in [&inner.tone_thread, &inner.bit_thread] {
            let waited_since = Instant::now();
            while alive(slot) && waited_since.elapsed() < Duration::from_secs(1) {
                std::thread::sleep(Duration::from_millis(2));
            }
        }
        let mut cleared = Vec::new();
        for flow in [inner.tone(), inner.bit_spitter(), inner.low_tone()].into_iter().chain(inner.flows.iter().skip(4).take(reftones::REFERENCE_TONES - 1)).chain(inner.oscillator()) {
            flow.clear();
            cleared.push(flow.flow_id.clone());
        }
        cleared.extend(multichannel::stop_generators(inner));
        cleared
    }

    /// Gives the ring snapshot of every flow that this engine writes (the program and the declared generators).
    ///
    /// Why: GET /api/mxl/rings shows the real ring state of each flow.
    pub fn get_rings(&self, bins: usize) -> Value {
        json!({
            "tai_ns": current_tai_nanoseconds(),
            "ntp_sec": json_number(util::now_seconds()),
            "flows": self.inner.flows.iter().chain(spitters::live_flows().iter()).map(|flow| flow.ring_snapshot(bins)).collect::<Vec<_>>(),
        })
    }

    /// Gives the status of the MXL layer: the engine flows with their headers, and all domains.
    ///
    /// Why: the MXL status page shows it.
    pub fn get_telemetry(&self) -> Value {
        let flows_information: Vec<Value> = self
            .inner
            .flows
            .iter()
            .map(|flow| {
                let header = flow.header();
                json!({
                    "flow_id": flow.flow_id,
                    "label": flow.label,
                    "media_type": "audio/float32",
                    "sample_rate": flow.sample_rate,
                    "channel_count": flow.channel_count,
                    "buffer_length": flow.buffer_length,
                    "quantum": flow.quantum,
                    "write_head": header.write_head,
                    "write_seq": header.write_sequence,
                    "tai_timestamp_ns": header.tai_timestamp_nanoseconds,
                    "overrun_count": header.overrun_count,
                    "underrun_count": header.underrun_count,
                    "shm_path": flow.flow_folder(),
                    "born": flow.is_born(),
                })
            })
            .collect();
        let domains = self.scan_all_domains();
        let tai = current_tai_nanoseconds();
        let ntp_now = util::now_seconds();
        json!({
            "domain_id": self.inner.domain_id,
            "shm_base_dir": self.inner.base,
            "active_source": self.active_source(),
            "flows": flows_information,
            "domains": domains,
            "tai_epoch_ns": tai,
            "ntp_sec": json_number(ntp_now),
            "second_of_10": json_number(wbs_values::round_to_places(ntp_now % 10.0, 4)),
            "buffer_duration_sec": 10.0,
        })
    }
}
