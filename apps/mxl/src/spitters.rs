// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The Bit Spitter's own flows:
//! - 1, 2, 4, 8 and 16 channels (`wbs-flow-bit-spitter-<n>`).
//! - The odd rates (`VARIANTS`): 8 channels at 44.1 kilohertz, 4 channels at 88.2 kilohertz and 4 channels at 96
//!   kilohertz
//!   (`wbs-flow-bit-spitter-<key>`, key "8-44k1" …, /api/bitspitter/<key>).
//!
//! Each flow is a bank of M452S pairs (Generators crate, `spitter8::SpitterBank`), written directly into its MXL (Media
//! eXchange Layer) flow in the engine's domain. Each pair has its own source, level, tone, channel B and line fault. Each flow has
//! its own AES67 (Audio Engineering Society standard 67) transmitter (aes67, the Bit Spitter set), which can make the flow GOOD, BAD or UGLY.
//!
//! API (Application Programming Interface) (plugin.rs):
//! - GET /api/bitspitters: all spitters.
//! - GET / POST /api/bitspitter/<n> (/api/bitspitter8 is /api/bitspitter/8):
//!   {"active": true / false, "pairs": [{"pattern", "level_db", "tone_hz", "ch_b", "fault"} × pairs]}
//! - A POST merges. Any field can be left out. `pairs` can be shorter than the flow's pairs, or hold null for a
//!   pair that does not change.
//!
//! The flows are made when the engine starts (or at the first POST), so that they are listed with the engine's own
//! flows. The synthesizer of a flow runs only while the flow is active.
//!
//! Why a separate file: the Bit Spitter set is one generator set with its own API. It also gives the hooks of the
//! engine start and stop to the arpeggio and the batch. Users: plugin.rs, lib.rs, service.rs, batch.rs, arpeggio.rs.
//! The descriptions of the pairs are in pairdesc.rs.

use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::JoinHandle;
use std::time::Instant;

use wbs_common as util;
use wbs_generators::spitter8::{pairs_for, Pair8, SpitterBank, SIZES};

use super::{
    sleep_until, MxlFlow,
};
use crate::pairdesc::describe_pairs;

/// Gives the flow id of the `channel_count`-channel spitter. Why: the transmitters and the router find the flow by it.
pub fn flow_id(channel_count: usize) -> String {
    format!("wbs-flow-bit-spitter-{channel_count}")
}

/// Gives the label of the `channel_count`-channel spitter, for example "M452S Bit Spitter (8 ch)" (the label keeps
/// its short unit). Why: the router shows it.
pub fn label(channel_count: usize) -> String {
    format!("M452S Bit Spitter ({channel_count} ch)")
}

/// The odd-rate spitters: (key, channels, rate). Each fits one 1500-byte packet for each 1 millisecond or so (48 frames
/// at 44.1 kilohertz, 96 at 88.2 and 96 kilohertz).
/// Why: the receivers are tested at the rates other than 48 kilohertz too.
pub const VARIANTS: [(&str, usize, u32); 3] = [("8-44k1", 8, 44100), ("4-88k2", 4, 88200), ("4-96k", 4, 96000)];

/// Gives the flow id of a spitter by its key ("8" or "8-44k1"). Why: the routes and the transmitters use keys.
pub fn flow_id_of(key: &str) -> String {
    format!("wbs-flow-bit-spitter-{key}")
}

/// Gives the label of an odd-rate spitter, for example "M452S Bit Spitter (8 ch, 44.1 kHz)" (the label
/// keeps its short units). Why: the router shows it.
fn variant_label(channels: usize, rate: u32) -> String {
    let kilohertz = rate as f64 / 1000.0;
    format!("M452S Bit Spitter ({channels} ch, {} kHz)", if kilohertz.fract() == 0.0 { format!("{kilohertz:.0}") } else { format!("{kilohertz}") })
}
/// The rate of the size spitters, in hertz. Why: the usual AES67 rate.
const SAMPLE_RATE: u32 = 48000;
/// The frames of each pass of a worker. Why: the pace of the workers is one quantum.
const QUANTUM: usize = 256;
/// The ring length of a spitter flow, in seconds, the same as the engine's other flows. Why: the eye draws 10 seconds.
const RING_SECONDS: usize = 10;

/// The sources that a pair can play. Why: a POST is checked against this list; the batch takes sources from it.
pub(crate) const PATTERNS: [&str; 10] = ["sweep", "sweepdown", "tone", "pink", "white", "brown", "walk1s", "prbs", "minmax", "sweeplin"];
/// The channel B modes of a pair. Why: a POST is checked against this list.
pub(crate) const SECOND_CHANNEL_MODES: [&str; 4] = ["same", "cycle", "invert", "off"];
/// The line faults of a pair. Why: a POST is checked against this list.
pub(crate) const FAULTS: [&str; 8] = ["clean", "noise", "badeq", "jitter", "drop", "slip", "biphase", "noclock"];

/// The range of the level of a pair, in dBFS (decibels relative to full scale), and of its tone, in hertz. Why: a POST is held to them.
pub(crate) const PAIR_LEVELS: (f64, f64) = (-100.0, 0.0);
pub(crate) const PAIR_TONES: (f64, f64) = (10.0, 20_000.0);

/// The settings that the API changes: on/off and the pairs. Why: the worker reads them at each pass.
struct State {
    active: bool,
    pairs: Vec<Pair8>,
}

/// One spitter, its flow and its worker. Why: one object holds each generator for the hooks and the API.
pub struct SpitterOut {
    /// "8", or a variant key ("8-44k1").
    key: String,
    channels: usize,
    rate: u32,
    pub(crate) flow: Arc<MxlFlow>,
    state: Mutex<State>,
    run: AtomicBool,
    thread: Mutex<Option<JoinHandle<()>>>,
}

/// The spitters of the process, made at the first use. Why: there is one set of spitters for each Tap.
static SPITTERS: OnceLock<Vec<Arc<SpitterOut>>> = OnceLock::new();

/// Gives the spitters of the process (one for each size and each odd rate), with their flows under the engine's
/// base and domain. It makes them at the first call.
///
/// Why: the hooks and the API share the same spitters.
fn spitters_for(base: &str, domain_id: &str) -> &'static [Arc<SpitterOut>] {
    SPITTERS.get_or_init(|| {
        SIZES
            .iter()
            .map(|&channel_count| SpitterOut::new(base, domain_id, channel_count))
            .chain(VARIANTS.iter().map(|&(key, channel_count, rate)| SpitterOut::new_at(base, domain_id, key, channel_count, rate)))
            .collect()
    })
}

/// Gives the spitters in the engine's domain. Why: the API uses them.
fn spitters() -> &'static [Arc<SpitterOut>] {
    let media_engine = super::engine();
    spitters_for(&media_engine.shared_memory_base_directory(), &media_engine.domain_id())
}

/// Gives the spitter of a key, or an error that lists the keys. Why: the routes select one spitter.
fn spitter(key: &str) -> Result<&'static Arc<SpitterOut>, String> {
    spitters().iter().find(|candidate| candidate.key == key).ok_or_else(|| {
        let variant_keys: Vec<&str> = VARIANTS.iter().map(|variant| variant.0).collect();
        format!("no Bit Spitter {key} (sizes: 1, 2, 4, 8, 16; rates: {})", variant_keys.join(", "))
    })
}

/// Gives the live flows of the spitters, the arpeggio, the batch and the registered flows, after they are made.
/// Why: the engine's flow lookups, flow lists and rings include them.
pub fn live_flows() -> Vec<Arc<MxlFlow>> {
    let mut flows: Vec<Arc<MxlFlow>> = SPITTERS.get().map(|flows| flows.iter().map(|spitter| spitter.flow.clone()).collect()).unwrap_or_default();
    flows.extend(super::arpeggio::live_flow());
    flows.extend(super::shepard::live_flows());
    flows.extend(super::batch::live_flows());
    flows.extend(super::registered_flows());
    flows
}

/// The hook for the engine start: it makes the flows, and plays the spitters that were active. It also calls the
/// hooks of the arpeggio and the batch.
///
/// Why: `MxlEngine::start` calls it.
pub fn on_engine_start(base: &str, domain_id: &str) {
    super::arpeggio::on_engine_start(base, domain_id);
    super::shepard::on_engine_start(base, domain_id);
    super::batch::on_engine_start(base, domain_id);
    restore(spitters_for(base, domain_id));
}

/// Opens the flows and plays the spitters saved as active (start_worker holds them while TEST MODE is off).
/// Why: the boot path, apart from the global list, so that a test can run it.
fn restore(spitters: &[Arc<SpitterOut>]) {
    for spitter in spitters {
        spitter.flow.ensure_open();
        if spitter.state.lock().unwrap().active {
            spitter.clone().start_worker();
        }
    }
}

/// Gives true when this POST body (arpeggio or Bit Spitter) starts a synthesizer: only `active: true`.
/// Why: the install profile refuses only a start.
pub fn would_start(body: &Map<String, Value>) -> bool {
    body.get("active").and_then(Value::as_bool) == Some(true)
}

/// Follows the test signal switch (transmit of the install profile and TEST MODE). Off stops every synthesizer (arpeggio,
/// Bit Spitters and batch; `active` is kept). On plays again the synthesizers that were active.
///
/// Why: a Tap that must not transmit, or with TEST MODE off, must not play a generator that the router can send.
pub fn on_transmit(allowed: bool) {
    super::arpeggio::on_transmit(allowed);
    super::shepard::on_transmit(allowed);
    super::batch::on_transmit(allowed);
    follow(SPITTERS.get().map(|made| made.as_slice()).unwrap_or_default(), allowed);
}

/// Stops these spitters (the rings cleared, `active` kept), or plays again the active ones.
/// Why: on_transmit, apart from the global list, so that a test can run it.
fn follow(spitters: &[Arc<SpitterOut>], allowed: bool) {
    for spitter in spitters {
        if !allowed {
            spitter.stop_worker();
            spitter.flow.clear();
        } else if spitter.state.lock().unwrap().active {
            spitter.flow.ensure_open();
            spitter.clone().start_worker();
        }
    }
}

/// The hook for the engine stop: the synthesizers stop and `active` is kept for the next start. It also calls the hooks of
/// the arpeggio and the batch.
///
/// Why: `MxlEngine::stop` calls it.
pub fn on_engine_stop() {
    super::arpeggio::on_engine_stop();
    super::shepard::on_engine_stop();
    super::batch::on_engine_stop();
    for spitter in SPITTERS.get().map(|made| made.as_slice()).unwrap_or_default() {
        spitter.stop_worker();
        spitter.flow.close();
    }
}

/// Gives the Bit Spitters as devices (GET /api/plugins): the sizes, then the odd rates. They are idle before they
/// are made.
///
/// Why: each plugin lists its instances.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let made = SPITTERS.get();
    let keys: Vec<(String, String, usize, u32)> = SIZES
        .iter()
        .map(|&channel_count| (channel_count.to_string(), label(channel_count), channel_count, SAMPLE_RATE))
        .chain(VARIANTS.iter().map(|&(key, channel_count, rate)| (key.to_string(), variant_label(channel_count, rate), channel_count, rate)))
        .collect();
    keys.into_iter()
        .map(|(key, label, channels, rate)| {
            let spitter = made.and_then(|made| made.iter().find(|spitter| spitter.key == key));
            let flow = flow_id_of(&key);
            wbs_plugin::Device {
                id: flow.trim_start_matches("wbs-flow-").to_string(),
                label,
                kind: "generator".into(),
                on: spitter.is_some_and(|spitter| spitter.running()),
                writes: vec![flow],
                endpoints: vec![format!("/api/bitspitter/{key}")],
                extra: serde_json::json!({"channels": channels, "rate": rate, "active": spitter.is_some_and(|spitter| spitter.state.lock().unwrap().active)}),
                ..Default::default()
            }
        })
        .collect()
}

/// Gives the answer of GET /api/bitspitters: all spitters. Why: the Bit Spitter panels read them.
pub fn status_all() -> Value {
    // "spitters" holds only the 48 kilohertz sizes, because the panels key them by channel count. The odd rates are
    // listed separately.
    let (sizes, odd): (Vec<_>, Vec<_>) = spitters().iter().partition(|spitter| spitter.rate == SAMPLE_RATE && spitter.key == spitter.channels.to_string());
    json!({
        "sizes": SIZES,
        "spitters": sizes.iter().map(|spitter| spitter.status()).collect::<Vec<_>>(),
        "variants": odd.iter().map(|spitter| spitter.status()).collect::<Vec<_>>(),
    })
}

/// Gives the answer of GET /api/bitspitter/<key>: one spitter. Why: one panel reads one spitter.
pub fn status(key: &str) -> Result<Value, String> {
    Ok(spitter(key)?.status())
}

/// Applies POST /api/bitspitter/<key> and gives the new status. Why: one panel sets one spitter.
pub fn post(key: &str, body: &Map<String, Value>) -> Result<Value, String> {
    let spitter = spitter(key)?;
    spitter.apply(body)?;
    Ok(spitter.status())
}

impl SpitterOut {
    /// Makes the 48 kilohertz spitter of `channels` channels. Why: one for each size.
    fn new(base: &str, domain_id: &str, channels: usize) -> Arc<SpitterOut> {
        Self::build(base, domain_id, channels.to_string(), &flow_id(channels), &label(channels), channels, SAMPLE_RATE, RING_SECONDS, None)
    }

    /// Makes an odd-rate spitter. Why: one for each entry of `VARIANTS`.
    fn new_at(base: &str, domain_id: &str, key: &str, channels: usize, rate: u32) -> Arc<SpitterOut> {
        Self::build(base, domain_id, key.to_string(), &flow_id_of(key), &variant_label(channels, rate), channels, rate, RING_SECONDS, None)
    }

    /// Makes any spitter: its own flow id, label, ring length (seconds) and first settings (None: every pair at the
    /// default).
    ///
    /// Why: the sizes, the odd rates and the batch (batch.rs) make their flows this way.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn build(
        base: &str, domain_id: &str, key: String, flow_id: &str, label: &str, channels: usize, rate: u32, ring_seconds: usize, pairs: Option<Vec<Pair8>>,
    ) -> Arc<SpitterOut> {
        Arc::new(SpitterOut {
            flow: Arc::new(MxlFlow::new(base, domain_id, flow_id, label, rate, channels, rate as usize * ring_seconds, QUANTUM, "generator")),
            key,
            channels,
            rate,
            state: Mutex::new(State { active: false, pairs: pairs.unwrap_or_else(|| vec![Pair8::default(); pairs_for(channels)]) }),
            run: AtomicBool::new(false),
            thread: Mutex::new(None),
        })
    }

    /// Gives true while the worker runs. Why: the status and the devices show it.
    pub(crate) fn running(&self) -> bool {
        self.thread.lock().unwrap().as_ref().map(|handle| !handle.is_finished()).unwrap_or(false)
    }

    /// Gives the status of the spitter: active, running, refused, flow, label, key, channels, rate and the pairs.
    /// Why: the GET routes give it.
    pub(crate) fn status(&self) -> Value {
        let state = self.state.lock().unwrap();
        json!({
            "active": state.active,
            "running": self.running(),
            "refused": wbs_common::profile::refuse_test_signal(),
            "flow_id": self.flow.flow_id,
            "label": self.flow.label,
            "key": self.key,
            "channel_count": self.channels,
            "sample_rate": self.rate,
            "pairs": state.pairs.iter().map(pair_json).collect::<Vec<_>>(),
        })
    }

    /// Merges a POST body into the settings, then starts or stops the synthesizer.
    ///
    /// Why: the POST routes, the batch and `wake` change the settings with it.
    pub(crate) fn apply(self: &Arc<Self>, body: &Map<String, Value>) -> Result<(), String> {
        let active = {
            let mut state = self.state.lock().unwrap();
            let mut pairs = state.pairs.clone();
            merge_pairs(&mut pairs, body)?;
            match body.get("active") {
                None | Some(Value::Null) => {}
                Some(Value::Bool(active_flag)) => state.active = *active_flag,
                Some(_) => return Err("active: not true / false".into()),
            }
            state.pairs = pairs;
            state.active
        };
        if active {
            self.flow.ensure_open();
            self.clone().start_worker();
        } else if self.running() {
            self.stop_worker();
            self.flow.clear();
        }
        Ok(())
    }

    pub(crate) fn start_worker(self: Arc<Self>) {
        // The last check of the install profile and TEST MODE (also for restores, the boot and wake()). `active` is
        // kept, and the synthesizer plays when transmit is allowed and TEST MODE is on.
        if wbs_common::profile::refuse_test_signal().is_some() {
            return;
        }
        let mut slot = self.thread.lock().unwrap();
        if slot.as_ref().map(|handle| !handle.is_finished()).unwrap_or(false) {
            return;
        }
        self.run.store(true, Ordering::Release);
        let worker_self = self.clone();
        *slot = Some(wbs_common::spawn_named("mxl-spitter", move || worker_self.worker()));
    }

    /// Stops the worker and waits for it. Why: a stop and the engine stop use it.
    pub(crate) fn stop_worker(&self) {
        self.run.store(false, Ordering::Release);
        let handle = self.thread.lock().unwrap().take();
        if let Some(handle) = handle {
            let _ = handle.join();
        }
    }

    /// Runs the bank into the flow, one quantum at a time, paced in real time. It takes each changed pair.
    /// Why: the flow must carry the pairs live on the MXL clock.
    fn worker(&self) {
        let mut pairs = self.state.lock().unwrap().pairs.clone();
        let mut synthesizer = SpitterBank::new(&pairs, self.channels, self.rate as f64);
        let mut channel_buffers: Vec<Vec<f64>> = Vec::new();
        let interval = QUANTUM as f64 / self.rate as f64;
        let mut start = Instant::now();
        let mut block_index = 0u64;
        while self.run.load(Ordering::Acquire) && !util::is_shutting_down() {
            {
                let state = self.state.lock().unwrap();
                for (pair_index, pair) in state.pairs.iter().enumerate() {
                    if *pair != pairs[pair_index] {
                        synthesizer.set_pair(pair_index, pair);
                        pairs[pair_index] = pair.clone();
                    }
                }
            }
            synthesizer.fill(&mut channel_buffers, QUANTUM);
            write_planar(&self.flow, &channel_buffers);
            self.flow.meter_read(4800);
            block_index += 1;
            sleep_until(&mut start, &mut block_index, interval);
        }
    }
}

/// Gives a pair as JSON (JavaScript Object Notation) (the same form that `merge_pair` reads). Why: the status gives the pairs.
fn pair_json(pair: &Pair8) -> Value {
    json!({
        "pattern": pair.pattern,
        "level_db": pair.level_decibels,
        "tone_hz": pair.tone_hertz,
        "ch_b": pair.second_channel,
        "fault": pair.fault,
    })
}

/// Gives the pairs of a new spitter of `channels` channels after the POST body `body`, in the form of its status.
/// Why: the test of the parameters needs what a POST does, with no flow and no worker.
#[cfg(test)]
pub(crate) fn pairs_after(channels: usize, body: &Map<String, Value>) -> Value {
    let mut pairs = vec![Pair8::default(); pairs_for(channels)];
    merge_pairs(&mut pairs, body).unwrap();
    json!({"pairs": pairs.iter().map(pair_json).collect::<Vec<_>>()})
}

/// Merges the list `pairs` of a POST body; null leaves a pair as it is. Gives an error for a value that is not valid.
fn merge_pairs(pairs: &mut [Pair8], body: &Map<String, Value>) -> Result<(), String> {
    match body.get("pairs") {
        None | Some(Value::Null) => {}
        Some(Value::Array(pair_bodies)) => {
            if pair_bodies.len() > pairs.len() {
                return Err(format!("pairs: at most {}", pairs.len()));
            }
            for (pair_index, pair_body) in pair_bodies.iter().enumerate() {
                match pair_body {
                    Value::Null => {}
                    Value::Object(fields) => merge_pair(&mut pairs[pair_index], fields).map_err(|error| format!("pairs[{pair_index}].{error}"))?,
                    _ => return Err(format!("pairs[{pair_index}]: not an object")),
                }
            }
        }
        Some(_) => return Err("pairs: not a list".into()),
    }
    Ok(())
}

/// Merges the fields of one pair from a POST. Gives an error for a value that is not valid. Levels are limited to
/// −100 … 0 dBFS (decibels relative to full scale), tones to 10 … 20000 hertz.
///
/// Why: a POST changes only the fields that it gives.
fn merge_pair(pair: &mut Pair8, fields: &Map<String, Value>) -> Result<(), String> {
    let pick = |key: &str, allowed: &[&str]| -> Result<Option<String>, String> {
        match fields.get(key) {
            None => Ok(None),
            Some(Value::String(text)) if allowed.contains(&text.as_str()) => Ok(Some(text.clone())),
            Some(value) => Err(format!("{key}: {value} is not one of {}", allowed.join(" | "))),
        }
    };
    if let Some(text) = pick("pattern", &PATTERNS)? {
        pair.pattern = text;
    }
    if let Some(text) = pick("ch_b", &SECOND_CHANNEL_MODES)? {
        pair.second_channel = text;
    }
    if let Some(text) = pick("fault", &FAULTS)? {
        pair.fault = text;
    }
    match fields.get("level_db") {
        None => {}
        Some(Value::Null) => pair.level_decibels = None,
        Some(value) => pair.level_decibels = Some(value.as_f64().ok_or("level_db: not a number or null")?.clamp(PAIR_LEVELS.0, PAIR_LEVELS.1)),
    }
    if let Some(value) = fields.get("tone_hz") {
        pair.tone_hertz = value.as_f64().ok_or("tone_hz: not a number")?.clamp(PAIR_TONES.0, PAIR_TONES.1);
    }
    Ok(())
}

/// Does `MxlFlow::write_frames` for any number of channels: planar samples into the ring, the first two channels
/// into the waveform bins (a 1-channel flow: its channel in both), then the write head and the header.
/// Why: re-exported from wbs-mxl for the workers here and in arpeggio.rs.
pub(crate) use wbs_mxl::write_planar;

/// Starts the synthesizer of the spitter that writes `flow_id`, when a transmitter of that flow is switched on.
///
/// Why: the kit test found a "running" Bit Spitter transmitter that sent nothing, because its synthesizer was stopped.
pub fn wake(flow_id: &str) {
    let Some(spitter) = SPITTERS.get().and_then(|made| made.iter().find(|spitter| spitter.flow.flow_id == flow_id)) else { return };
    let mut on = Map::new();
    on.insert("active".into(), Value::Bool(true));
    if let Err(error) = spitter.apply(&on) {
        eprintln!("[SPITTER] {flow_id}: could not start for its transmitter: {error}");
    }
}

/// Gives the description of the spitter that writes `flow_id` (None: not a spitter flow).
/// Why: the SDP (Session Description Protocol) i= lines and the pages show what each channel carries.
pub fn describe(flow_id: &str) -> Option<wbs_plugin::services::FlowDescription> {
    let spitter = SPITTERS.get()?.iter().find(|spitter| spitter.flow.flow_id == flow_id)?;
    spitter.describe()
}

impl SpitterOut {
    /// Gives the description of its flow, pair by pair. Why: `describe` and the batch use it.
    pub(crate) fn describe(&self) -> Option<wbs_plugin::services::FlowDescription> {
        let state = self.state.lock().ok()?;
        Some(describe_pairs(self.flow.label.clone(), self.channels, &state.pairs))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Gives a new empty scratch folder (never /dev/shm/mxl). Why: the tests must not touch the live flows.
    fn scratch(name: &str) -> String {
        let root = std::env::var("WBS_TEST_SCRATCH").unwrap_or_else(|_| std::env::temp_dir().to_string_lossy().into_owned());
        let folder = std::path::Path::new(&root).join(format!("mxl-spitters-{}-{}", name, std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder.to_string_lossy().into_owned()
    }

    /// Checks that only `active: true` counts as a start. Why: the install profile refuses only starts.
    #[test]
    fn only_active_true_is_a_start() {
        assert!(would_start(&object_of(json!({"active": true}))));
        assert!(would_start(&object_of(json!({"active": true, "bpm": 120}))));
        assert!(!would_start(&object_of(json!({"active": false}))));
        assert!(!would_start(&object_of(json!({"bpm": 120}))));
        assert!(!would_start(&object_of(json!({"pairs": [{"pattern": "sine"}]}))));
    }

    /// Gives the object of a JSON value. Why: the tests write bodies as json!.
    fn object_of(body: Value) -> Map<String, Value> {
        body.as_object().unwrap().clone()
    }

    /// Checks that a wide write puts each channel into the ring. Why: the spitter flows are wide.
    #[test]
    fn eight_channels_into_the_ring() {
        let base = scratch("ring");
        let spitter = SpitterOut::new(&base, "dom", 8);
        let channels: Vec<Vec<f64>> = (0..8).map(|channel_index| vec![(channel_index + 1) as f64 / 10.0; 300]).collect();
        write_planar(&spitter.flow, &channels);
        assert_eq!(spitter.flow.write_head(), 300);
        let planar = spitter.flow.read_planar(0, 300);
        assert_eq!(planar.len(), 8);
        for (channel_index, channel) in planar.iter().enumerate() {
            assert!(channel.iter().all(|&sample| sample == ((channel_index + 1) as f64 / 10.0) as f32), "channel {channel_index}");
        }
        let definition: Value = serde_json::from_str(&std::fs::read_to_string(format!("{base}/dom/{}/flow_def.json", flow_id(8))).unwrap()).unwrap();
        assert_eq!((definition["channel_count"].as_u64(), definition["label"].as_str()), (Some(8), Some(label(8).as_str())));
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Checks that a POST merges and refuses bad values. Why: the panels send partial bodies.
    #[test]
    fn post_merges_and_checks() {
        let base = scratch("post");
        let spitter = SpitterOut::new(&base, "dom", 8);
        spitter.apply(&object_of(json!({"pairs": [null, {"pattern": "tone", "level_db": null, "tone_hz": 400, "ch_b": "invert", "fault": "jitter"}]})))
            .unwrap();
        let status = spitter.status();
        assert_eq!(status["active"], false);
        assert_eq!(status["pairs"].as_array().unwrap().len(), 4);
        assert_eq!(status["pairs"][0]["pattern"], Pair8::default().pattern.as_str());
        assert_eq!(status["pairs"][1], json!({"pattern": "tone", "level_db": null, "tone_hz": 400.0, "ch_b": "invert", "fault": "jitter"}));
        assert!(spitter.apply(&object_of(json!({"pairs": [{"pattern": "file"}]}))).is_err());
        assert!(spitter.apply(&object_of(json!({"pairs": [{}, {}, {}, {}, {}]}))).is_err());
        assert!(spitter.apply(&object_of(json!({"active": "yes"}))).is_err());
        assert!(spitter.apply(&object_of(json!({"pairs": [{"level_db": 6}]}))).is_ok());
        assert_eq!(spitter.status()["pairs"][0]["level_db"], 0.0, "clamped to 0 dBFS");
        assert_eq!(spitter.status()["pairs"][1]["tone_hz"], 400.0, "a bad POST changes nothing");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Checks that on plays and off silences the ring. Why: a transmitter left on must send silence.
    #[test]
    fn activate_plays_and_deactivate_silences() {
        let _serial_guard = wbs_common::profile::serial();
        wbs_common::profile::set_unsaved(wbs_common::profile::Profile::Full); // the default profile transmits nothing
        wbs_common::profile::set_test_mode_unsaved(true);
        let base = scratch("run");
        let spitter = SpitterOut::new(&base, "dom", 8);
        let tone = json!({"pattern": "tone", "level_db": 0, "tone_hz": 1000, "ch_b": "same", "fault": "clean"});
        let off = json!({"pattern": "tone", "level_db": null});
        spitter.apply(&object_of(json!({"active": true, "pairs": [tone, off, tone, {"ch_b": "off", "pattern": "minmax"}]}))).unwrap();
        std::thread::sleep(Duration::from_millis(120));
        assert_eq!(spitter.status()["running"], true);
        let written = spitter.flow.write_head();
        assert!(written >= 2 * QUANTUM, "write head {written}");
        let planar = spitter.flow.read_planar(0, written);
        let peak = |channel_index: usize| planar[channel_index].iter().fold(0f32, |maximum, sample| maximum.max(sample.abs()));
        assert!(peak(0) > 0.99 && peak(1) > 0.99 && peak(4) > 0.99, "tone at 0 dBFS");
        assert_eq!(peak(2) + peak(3), 0.0, "AES 3/4 level OFF");
        assert!((peak(6) - 0.95).abs() < 1e-6 && peak(7) == 0.0, "AES 7/8 min/max, B off");
        spitter.apply(&object_of(json!({"active": false}))).unwrap();
        assert_eq!(spitter.status()["running"], false);
        assert!(spitter.flow.read_planar(0, written).iter().all(|channel_index| channel_index.iter().all(|&sample| sample == 0.0)), "ring cleared");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Checks that TEST MODE off holds a synthesizer: `active` is kept, no worker runs, the status says why; TEST MODE on
    /// plays it again as it was left. Why: Tap #10, nothing on the wire while TEST MODE is off.
    #[test]
    fn test_mode_off_holds_the_synthesizer() {
        let _serial_guard = wbs_common::profile::serial();
        wbs_common::profile::set_unsaved(wbs_common::profile::Profile::Full); // the default profile transmits nothing
        wbs_common::profile::set_test_mode_unsaved(false);
        let base = scratch("held");
        let spitter = SpitterOut::new(&base, "dom", 2);
        spitter.apply(&object_of(json!({"active": true}))).unwrap();
        std::thread::sleep(Duration::from_millis(30));
        let status = spitter.status();
        assert_eq!((status["active"].as_bool(), status["running"].as_bool()), (Some(true), Some(false)));
        assert_eq!(status["refused"], wbs_common::profile::TEST_MODE_OFF);
        assert_eq!(spitter.flow.write_head(), 0, "nothing written");
        wbs_common::profile::set_test_mode_unsaved(true);
        spitter.clone().start_worker();
        std::thread::sleep(Duration::from_millis(60));
        assert_eq!(spitter.status()["running"], true, "TEST MODE on: plays as it was left");
        assert!(spitter.status()["refused"].is_null());
        spitter.apply(&object_of(json!({"active": false}))).unwrap();
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Checks the boot: with TEST MODE off, the engine start plays no synthesizer, even one saved as active; the switch
    /// to on plays it, and off stops it. Why: Tap #10, nothing on the wire at boot while TEST MODE is off.
    #[test]
    fn boot_with_test_mode_off_plays_nothing() {
        let _serial_guard = wbs_common::profile::serial();
        wbs_common::profile::set_unsaved(wbs_common::profile::Profile::Full); // the default profile transmits nothing
        wbs_common::profile::set_test_mode_unsaved(false);
        let base = scratch("boot");
        let spitters: Vec<Arc<SpitterOut>> = SIZES.iter().map(|&channel_count| SpitterOut::new(&base, "dom", channel_count)).collect();
        for spitter in &spitters {
            spitter.state.lock().unwrap().active = true;
        }
        restore(&spitters);
        assert!(spitters.iter().all(|spitter| !spitter.running()), "no spitter at boot");
        wbs_common::profile::set_test_mode_unsaved(true);
        follow(&spitters, true);
        assert!(spitters.iter().all(|spitter| spitter.running()), "TEST MODE on: every active spitter plays");
        wbs_common::profile::set_test_mode_unsaved(false);
        follow(&spitters, false);
        assert!(spitters.iter().all(|spitter| !spitter.running() && spitter.state.lock().unwrap().active), "TEST MODE off: all stopped, still active");
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Checks that each size and odd rate has its own flow. Why: each has its own transmitter.
    #[test]
    fn every_size_has_its_own_flow() {
        let _serial_guard = wbs_common::profile::serial();
        wbs_common::profile::set_unsaved(wbs_common::profile::Profile::Full); // the default profile transmits nothing
        wbs_common::profile::set_test_mode_unsaved(true);
        let base = scratch("sizes");
        for &channel_count in &SIZES {
            let spitter = SpitterOut::new(&base, "dom", channel_count);
            let tone = json!({"pattern": "tone", "level_db": 0, "tone_hz": 1000, "ch_b": "same", "fault": "clean"});
            let pairs: Vec<Value> = (0..pairs_for(channel_count)).map(|_| tone.clone()).collect();
            spitter.apply(&object_of(json!({"active": true, "pairs": pairs}))).unwrap();
            std::thread::sleep(Duration::from_millis(60));
            let status = spitter.status();
            assert_eq!((status["channel_count"].as_u64(), status["pairs"].as_array().unwrap().len()), (Some(channel_count as u64), pairs_for(channel_count)));
            assert_eq!(status["flow_id"], format!("wbs-flow-bit-spitter-{channel_count}"));
            let written = spitter.flow.write_head();
            let planar = spitter.flow.read_planar(0, written);
            assert_eq!(planar.len(), channel_count);
            assert!(planar.iter().all(|channel| channel.iter().fold(0f32, |maximum, sample| maximum.max(sample.abs())) > 0.99), "{channel_count} ch: every channel plays");
            let too_many: Vec<Value> = (0..pairs_for(channel_count) + 1).map(|_| json!({})).collect();
            assert!(spitter.apply(&object_of(json!({"pairs": too_many}))).is_err());
            spitter.apply(&object_of(json!({"active": false}))).unwrap();
        }
        let _ = std::fs::remove_dir_all(&base);
    }

    /// Checks that the odd rates play at their rate. Why: the receivers are tested at those rates.
    #[test]
    fn odd_rates_play_at_their_rate() {
        let base = scratch("rates");
        for &(key, channel_count, rate) in &VARIANTS {
            let spitter = SpitterOut::new_at(&base, "dom", key, channel_count, rate);
            let status = spitter.status();
            assert_eq!((status["key"].as_str(), status["sample_rate"].as_u64(), status["channel_count"].as_u64()), (Some(key), Some(rate as u64), Some(channel_count as u64)));
            assert_eq!(status["flow_id"], format!("wbs-flow-bit-spitter-{key}"));
            assert_eq!(spitter.flow.sample_rate, rate);
            assert_eq!(spitter.flow.buffer_length, rate as usize * 10);
        }
        assert_eq!(variant_label(8, 44100), "M452S Bit Spitter (8 ch, 44.1 kHz)");
        assert_eq!(variant_label(4, 96000), "M452S Bit Spitter (4 ch, 96 kHz)");
        let _ = std::fs::remove_dir_all(&base);
    }
}
