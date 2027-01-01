// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The test point and the receivers. Each slot has its own ring and meters. This crate is the port of
//! test_point.py.
//!
//! Why: the XTM (Ward-Beck XTM console) must meter and route audio from any source: a sound card, a PipeWire node, an MXL (Media eXchange Layer) flow or an
//! AES67 / RAVENNA (RAVENNA audio-over-IP technology) stream. The router's NETWORK receive and MOIP (Media over IP (Internet Protocol)) receive inputs and the receive 1 … 16 modules
//! (user, 2026-12-06: "8 inputs, 8 ams that are in the back ground"; 2026-12-08: "16... so 8 and 8") receive
//! through these slots.
//!
//! CONTRACT: keep the pub signatures of this file.
//!
//! The test point is one probe at a time, like the probe on a test-point jack. The Tap puts the audio of the
//! point into its own ring and meters each channel (peak / RMS (Root Mean Square)) from the ring. The ring holds 10 s.
//!
//! | kind | Source | What the Tap does | Packet |
//! |---|---|---|---|
//! | hardware | ALSA (Advanced Linux Sound Architecture) card | Reads its PipeWire source (or sink monitor) with parec | PipeWire graph quantum |
//! | PipeWire | PipeWire node or port | Reads the source, sink monitor or playback stream (monitor-stream). For a capture stream, it reads the node that feeds it | PipeWire graph quantum |
//! | mxl | MXL flow | Reads behind the write head of the flow (shared memory) | Flow quantum (grain) |
//! | aoip | AES67 / RAVENNA RTP (Real-time Transport Protocol) | Joins the multicast group of the SDP (Session Description Protocol) and decodes L24 / L16 | Measured RTP payload (ptime x rate) |
//! | GStreamer | The same stream through ipMXL-67-30-gst (GStreamer: udpsrc ! rtpjitterbuffer ! rtpL24depay, apps/ipmxl) | Puts the packets in order and removes the jitter | SDP ptime x rate |
//!
//! The Tap makes no audio here. When the Tap cannot reach a point, the point tells why.
//!
//! This file holds the slot table, the shared helpers and the API (Application Programming Interface). Other files:
//! - ring.rs: the ring of a slot, with its waveform bins and meters (`TapRing`).
//! - point.rs: one slot's receiver: its state, its thread and its views (`TestPoint`).
//! - pipewire.rs: hardware and PipeWire points: the PipeWire graph and parec.
//! - mxl_reader.rs: mxl points: the reader that follows the write head of a flow.
//! - rtp.rs: aoip and GStreamer points: the SDP, the RTP socket, the decoder and the diagnosis of a silent stream.
//! - publish.rs: the MXL flows that the receivers write (wbs-rxN, wbs-rxN-ams81).
//! - ams81.rs: the AMS-81 fold-down of each receiver.
//! - remembered.rs: the receivers that were on, kept beside tap.json, and their restore after a restart.
//! - plugin.rs: the plugin that connects the crate to the Tap host (routes, services, signal path).

pub mod ams81;
mod mxl_reader;
mod pipewire;
pub mod plugin;
mod point;
mod publish;
mod remembered;
mod ring;
mod rtp;
mod sender_rate;
pub use mxl_reader::MXL_STALL;
pub use pipewire::{parse_graph_quantum, resolve_pipewire_in, PipewireTarget};
pub use plugin::plug;
pub use ring::TapRing;
pub use rtp::{decode_pcm, diagnosis, manual_stream, rtp_payload};

use point::{Shared, TestPoint};
use serde_json::{json, Map, Value};
use std::sync::atomic::Ordering;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use wbs_common::{run_command, PcmChunk};

/// The number of packets in a ring when the ring has no fixed time (`seconds` = 0 in `TapRing::new`).
///
/// Why: the unit tests make rings of this size. The live points use `RING_SECONDS`.
pub const RING_PACKETS: usize = 10;
/// The time that each ring holds, in seconds. Why: each test point (ALSA, PipeWire, MXL, AoIP) keeps 10 s.
pub const RING_SECONDS: f64 = 10.0;
/// The maximum number of channels of a point. Why: the parec and RTP decoders clip the channel count to it.
pub const MAXIMUM_CHANNELS: usize = 16;
/// The MXL flow id of the test point. Why: the views and the router find the test point by this id.
pub const FLOW_ID: &str = "wbs-test-point";

/// One slot: the test point or one receiver. Each slot has its own ring.
///
/// Why: the test point (slot 0) can clip onto any source. The router's network and MoIP inputs (slots 1, 2) and
/// the sixteen lines (rx1 … rx16) receive RTP streams or MXL flows. The API, the plugin and the devices list read
/// the names and flow ids from this table.
pub struct Slot {
    pub name: &'static str,
    pub flow_id: &'static str,
    /// The flow id of the AMS-81 stereo fold-down of this receiver. "" = none (the test point).
    pub fold_flow_id: &'static str,
    pub title: &'static str,
    pub kind: &'static str,
}
/// The table of all slots: the test point, NETWORK receive, MOIP receive and receive 1 … 16.
///
/// Why: each other part of the crate finds a slot by its index in this table.
pub const SLOTS: [Slot; 19] = [
    Slot { name: "testpoint", flow_id: FLOW_ID, fold_flow_id: "", title: "TEST POINT", kind: "testpoint" },
    Slot {
        name: "network",
        flow_id: "wbs-network-rx",
        fold_flow_id: "wbs-network-ams81",
        title: "NETWORK RX",
        kind: "receiver",
    },
    Slot { name: "moip", flow_id: "wbs-moip-rx", fold_flow_id: "wbs-moip-ams81", title: "MOIP RX", kind: "receiver" },
    // The XTM's RX-8 module (user, 2026-12-06: "8 inputs, 8 ams that are in the back ground"): eight more
    // receivers. Each receiver has its own AMS-81 that folds it to stereo.
    Slot { name: "rx1", flow_id: "wbs-rx1", fold_flow_id: "wbs-rx1-ams81", title: "RX 1", kind: "receiver" },
    Slot { name: "rx2", flow_id: "wbs-rx2", fold_flow_id: "wbs-rx2-ams81", title: "RX 2", kind: "receiver" },
    Slot { name: "rx3", flow_id: "wbs-rx3", fold_flow_id: "wbs-rx3-ams81", title: "RX 3", kind: "receiver" },
    Slot { name: "rx4", flow_id: "wbs-rx4", fold_flow_id: "wbs-rx4-ams81", title: "RX 4", kind: "receiver" },
    Slot { name: "rx5", flow_id: "wbs-rx5", fold_flow_id: "wbs-rx5-ams81", title: "RX 5", kind: "receiver" },
    Slot { name: "rx6", flow_id: "wbs-rx6", fold_flow_id: "wbs-rx6-ams81", title: "RX 6", kind: "receiver" },
    Slot { name: "rx7", flow_id: "wbs-rx7", fold_flow_id: "wbs-rx7-ams81", title: "RX 7", kind: "receiver" },
    Slot { name: "rx8", flow_id: "wbs-rx8", fold_flow_id: "wbs-rx8-ams81", title: "RX 8", kind: "receiver" },
    // The second rack (user, 2026-12-08: "I would like the ability to receive", "16... so 8 and 8"): eight more
    // receivers.
    Slot { name: "rx9", flow_id: "wbs-rx9", fold_flow_id: "wbs-rx9-ams81", title: "RX 9", kind: "receiver" },
    Slot { name: "rx10", flow_id: "wbs-rx10", fold_flow_id: "wbs-rx10-ams81", title: "RX 10", kind: "receiver" },
    Slot { name: "rx11", flow_id: "wbs-rx11", fold_flow_id: "wbs-rx11-ams81", title: "RX 11", kind: "receiver" },
    Slot { name: "rx12", flow_id: "wbs-rx12", fold_flow_id: "wbs-rx12-ams81", title: "RX 12", kind: "receiver" },
    Slot { name: "rx13", flow_id: "wbs-rx13", fold_flow_id: "wbs-rx13-ams81", title: "RX 13", kind: "receiver" },
    Slot { name: "rx14", flow_id: "wbs-rx14", fold_flow_id: "wbs-rx14-ams81", title: "RX 14", kind: "receiver" },
    Slot { name: "rx15", flow_id: "wbs-rx15", fold_flow_id: "wbs-rx15-ams81", title: "RX 15", kind: "receiver" },
    Slot { name: "rx16", flow_id: "wbs-rx16", fold_flow_id: "wbs-rx16-ams81", title: "RX 16", kind: "receiver" },
];
/// The index of the test point in `SLOTS`. Why: the API and the plugin keep the test point apart from the receivers.
pub const TEST_POINT: usize = 0;

/// Gives the index of the slot with the name `name` ("testpoint", "network", "rx3" …).
///
/// Why: POST /api/receiver and POST /api/ams81 give the slot by its name.
pub fn slot_named(name: &str) -> Option<usize> {
    SLOTS.iter().position(|candidate| candidate.name == name)
}

/// Gives the index of the slot that writes the MXL flow `flow_id`.
///
/// Why: the MXL engine asks the receivers for the audio and the multicast group of a flow by its id.
pub fn slot_of_flow(flow_id: &str) -> Option<usize> {
    SLOTS.iter().position(|candidate| candidate.flow_id == flow_id)
}

/// Gives the index of the receiver whose AMS-81 fold-down has the flow id `flow_id`.
///
/// Why: the fold-down is a flow of its own. The MXL engine and the signal path find its receiver by this id.
pub fn slot_of_fold(flow_id: &str) -> Option<usize> {
    SLOTS.iter().position(|candidate| !candidate.fold_flow_id.is_empty() && candidate.fold_flow_id == flow_id)
}

/// Locks a mutex. A poisoned mutex gives its value.
///
/// Why: a panic in one receiver thread must not stop the API and the other receivers.
pub(crate) fn lock<Guarded>(mutex: &Mutex<Guarded>) -> MutexGuard<'_, Guarded> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Why a test point failed, as the XTM (Ward-Beck XTM console) face shows it.
///
/// Why: each way of failing (a missing source, a socket, a bad number) gives one text.
#[derive(Debug)]
pub struct PointError {
    pub message: String,
}

impl PointError {
    /// Makes the error from a text. Why: a source that the Tap cannot find, or cannot play.
    pub(crate) fn new(message: impl Into<String>) -> Self {
        PointError { message: message.into() }
    }
}

/// Makes the error from an I/O error. Why: `?` on socket and process calls.
impl From<std::io::Error> for PointError {
    fn from(error: std::io::Error) -> Self {
        PointError::new(error.to_string())
    }
}

/// Makes the error from a text. Why: `?` on the `wbs_values` readers.
impl From<String> for PointError {
    fn from(message: String) -> Self {
        PointError::new(message)
    }
}

/// Runs a command and gives its output. An error or a timeout gives "".
///
/// Why: pw-dump, pw-metadata and ip give the facts that the points need. A missing tool must not stop a point.
pub(crate) fn run(arguments: &[&str], timeout: f64) -> String {
    run_command(arguments, Duration::from_secs_f64(timeout)).unwrap_or_default()
}

/// Gives the table of the running points: one `TestPoint` or None for each slot.
///
/// Why: the API starts, stops and reads the points through this one table.
fn active() -> &'static Mutex<[Option<Shared>; SLOTS.len()]> {
    static ACTIVE: OnceLock<Mutex<[Option<Shared>; SLOTS.len()]>> = OnceLock::new();
    ACTIVE.get_or_init(|| Mutex::new(std::array::from_fn(|_| None)))
}

/// Gives the running point of slot `slot`, or None. Why: each read of the API takes a point from the table.
fn current_in(slot: usize) -> Option<Shared> {
    lock(active()).get(slot).cloned().flatten()
}

/// The MXL flows that go around the receivers: no receiver line (receive 1 … 16, NETWORK receive, MOIP receive) takes them.
///
/// Why: the owner's decision on XTM.WBSps.ca#148 (2026-12-14): the M419 Cinema Processor's 7.2.4 (wbs-cinema-out,
/// 13 channels) goes around the receive lines, not through a 13-channel AMS-81. A receiver's AMS-81 has 8 strips, so
/// channels 9 … 13 (the heights and LFE2) would drop. The 7.2.4 leaves whole: its own 13-channel AES67 transmitter
/// (wbs-aes67 `on_demand`), a DA of the DISTRIBUTION rack, any reader of the MXL flow; the M419's own bars meter it.
pub const AROUND_RECEIVERS: [&str; 1] = ["wbs-cinema-out"];

/// Refuses a source that goes around the receivers (`AROUND_RECEIVERS`). Gives the reason, with where the flow goes instead.
///
/// Why: POST /api/receiver checks it before a receiver starts. The IS-05 connect starts only kind aoip, so it never
/// meets the MXL flow; an AES67 session of the 7.2.4 is not refused here.
pub fn around_receivers(kind: &str, reference: &str) -> Result<(), String> {
    if kind == "mxl" && AROUND_RECEIVERS.contains(&reference) {
        return Err(format!(
            "{reference} goes around the RX lines (XTM.WBSps.ca#148): its 7.2.4 is 13 channels and an AMS-81 takes 8; \
             take it whole from its own AES67 transmitter, a DA of the DISTRIBUTION rack or the MXL flow"
        ));
    }
    Ok(())
}

/// Stops slot `slot`, then starts it on the source `reference` of the kind `kind`. Gives the information of the point.
///
/// Why: POST /api/testpoint and POST /api/receiver connect a slot to a new source. The 150 milliseconds wait lets the
/// first status come into the reply.
pub fn set_in(slot: usize, kind: &str, reference: &str, label: &str) -> Value {
    stop_in(slot);
    let point = launch_in(slot, kind, reference, label, false);
    std::thread::sleep(Duration::from_millis(150));
    point.information()
}

/// Starts a point on the empty slot `slot`. `restored`: it was on before a restart, so it waits without end for its
/// announcement or its flow. Why: `set_in` and the restore.
fn launch_in(slot: usize, kind: &str, reference: &str, label: &str, restored: bool) -> Shared {
    let point = TestPoint::new(slot, kind, reference, label);
    point.restored.store(restored, Ordering::Relaxed);
    wbs_log::information(SLOTS[slot].name, &format!("{} {} ({})", kind, reference, point.label));
    lock(active())[slot] = Some(point.clone());
    point.start();
    point
}

/// Puts receiver `slot` on a source, as a request asks, and remembers it for the next start.
///
/// Why: POST /api/receiver and the IS-05 connect. The test point is not remembered (`set_point`).
pub(crate) fn connect_in(slot: usize, kind: &str, reference: &str, label: &str) -> Value {
    remembered::remember(slot, kind, reference, label);
    set_in(slot, kind, reference, label)
}

/// Stops receiver `slot` on request, and forgets it. Gives true when a point was running.
///
/// Why: a receiver that was switched off stays off after a restart.
pub(crate) fn disconnect_in(slot: usize) -> bool {
    remembered::forget(slot);
    stop_in(slot)
}

/// Stops slot `slot`. Gives true when a point was running.
///
/// Why: a stop request, a new source and the shutdown of the Tap remove the point and its MXL flows.
pub fn stop_in(slot: usize) -> bool {
    let point = lock(active())[slot].take();
    match point {
        Some(point) => {
            wbs_log::information(SLOTS[slot].name, &format!("stopped ({})", point.label));
            point.stop();
            true
        }
        None => false,
    }
}

/// Gives the status of slot `slot`: {active, flow_id, fold_flow_id, ams81, point}.
///
/// Why: GET /api/receiver, GET /api/testpoint and the signal path show the state of each slot.
pub fn status_in(slot: usize) -> Value {
    let point = current_in(slot);
    let mut map = Map::new();
    map.insert("active".into(), json!(point.is_some()));
    map.insert("flow_id".into(), json!(SLOTS[slot].flow_id));
    if !SLOTS[slot].fold_flow_id.is_empty() {
        map.insert("fold_flow_id".into(), json!(SLOTS[slot].fold_flow_id));
        map.insert("ams81".into(), json!(ams81::settings()[slot].select_name()));
    }
    map.insert("point".into(), point.map(|point| point.information()).unwrap_or(Value::Null));
    Value::Object(map)
}

/// Gives the ring snapshot (waveform bins and meters) of slot `slot`. Why: the MXL engine serves it with its flows.
pub fn ring_snapshot_in(slot: usize, bins: usize) -> Option<Value> {
    current_in(slot)?.ring_snapshot(bins)
}

/// Gives the new ring audio of slot `slot` since the cursor `since`. Why: the /pcm route plays a receiver.
pub fn pcm_since_in(slot: usize, since: i64, maximum_frames: usize) -> Option<PcmChunk> {
    let point = current_in(slot)?;
    let state = lock(&point.state);
    state.ring.as_ref()?.pcm_since(since, maximum_frames)
}

/// Gives the multicast group that slot `slot` receives. None = the slot receives no RTP.
///
/// Why: the MXL engine and the signal path show the group of a receiver's flow.
pub fn source_group_in(slot: usize) -> Option<String> {
    let point = current_in(slot)?;
    let state = lock(&point.state);
    state.group.clone()
}

/// Gives the snapshot of the AMS-81 fold-down ring of slot `slot`. Why: the fold-down shows as its own flow.
pub fn fold_snapshot_in(slot: usize, bins: usize) -> Option<Value> {
    current_in(slot)?.fold_snapshot(bins)
}

/// Gives the new audio of the AMS-81 fold-down of a receiver. The cursor works as in `pcm_since_in`.
///
/// Why: the /pcm route plays the fold-down flow.
pub fn fold_pcm_since_in(slot: usize, since: i64, maximum_frames: usize) -> Option<PcmChunk> {
    let point = current_in(slot)?;
    let state = lock(&point.state);
    state.fold.as_ref()?.pcm_since(since, maximum_frames)
}

/// Gives the fold-down of each receiver: {network: {select, presets, flow_id}, moip: {...}, ...}.
///
/// Why: GET /api/ams81 and the reply of POST /api/ams81 show the AMS-81 face of each receiver.
pub fn ams81_status() -> Value {
    let settings = ams81::settings();
    let mut map = Map::new();
    for (index, slot) in SLOTS.iter().enumerate().filter(|(_, candidate)| !candidate.fold_flow_id.is_empty()) {
        let mut fold_json = settings[index].to_json();
        if let Some(object) = fold_json.as_object_mut() {
            object.insert("flow_id".into(), json!(slot.fold_flow_id));
        }
        map.insert(slot.name.into(), fold_json);
    }
    Value::Object(map)
}

/// Gives the status of each receiver (not the test point): {network: {active, flow_id, point}, moip: {...}, ...}.
///
/// Why: GET /api/receiver and the receivers service give the router's receivers in one reply.
pub fn receivers_status() -> Value {
    let mut map = Map::new();
    for (index, slot) in SLOTS.iter().enumerate().skip(1) {
        map.insert(slot.name.into(), status_in(index));
    }
    Value::Object(map)
}

/// Gives each slot (the receivers and the test point) as a device of the plugin.
///
/// Why: GET /api/plugins lists each device: its source, the MXL flows it writes, its group:port and SAP (Session Announcement Protocol) name.
/// The function only locks the state of each slot for a short time. It does no I/O.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let fold = ams81::settings().iter().map(|setting| setting.select_name()).collect::<Vec<_>>();
    SLOTS
        .iter()
        .enumerate()
        .map(|(index, slot)| {
            let mut device = wbs_plugin::Device {
                id: slot.name.into(),
                label: slot.title.into(),
                kind: slot.kind.into(),
                endpoints: if index == TEST_POINT {
                    vec!["/api/testpoint".into()]
                } else {
                    vec![format!("/api/receiver#{}", slot.name), format!("/api/ams81#{}", slot.name)]
                },
                ..Default::default()
            };
            let mut extra = Map::new();
            extra.insert("flow_id".into(), json!(slot.flow_id));
            if !slot.fold_flow_id.is_empty() {
                extra.insert("fold_flow_id".into(), json!(slot.fold_flow_id));
                extra.insert("ams81".into(), json!(fold.get(index).cloned().unwrap_or_default()));
            }
            if let Some(point) = current_in(index) {
                let state = lock(&point.state);
                device.on = state.status == "running";
                device.reads = vec![point.reference.clone()];
                device.writes = [state.out.as_ref().map(|published| published.flow.flow_id.clone()), state.fold_out.as_ref().map(|published| published.flow.flow_id.clone())]
                    .into_iter()
                    .flatten()
                    .collect();
                extra.insert("source_kind".into(), json!(point.kind));
                extra.insert("source_label".into(), json!(point.label));
                extra.insert("status".into(), json!(state.status));
                extra.insert("channels".into(), json!(state.channels));
                extra.insert("sample_rate".into(), json!(state.sample_rate));
                if let Some(group) = &state.group {
                    extra.insert("group".into(), json!(group));
                    extra.insert("port".into(), json!(state.port));
                    extra.insert("group_port".into(), json!(state.port.map(|port| format!("{group}:{port}")).unwrap_or_else(|| group.clone())));
                }
                extra.insert("sap".into(), json!(state.sap));
            }
            device.extra = Value::Object(extra);
            device
        })
        .collect()
}

/// Stops each receiver (not the test point). Gives true when one was running. The ones that were on stay remembered and
/// wait to start again. Why: the teardown of the patchbay and the shutdown are not a request to switch off.
pub fn stop_receivers() -> bool {
    let any = (1..SLOTS.len()).fold(false, |any, slot| stop_in(slot) || any);
    remembered::queue_again();
    any
}

/// Starts the test point on a source. Why: POST /api/testpoint.
pub fn set_point(kind: &str, reference: &str, label: &str) -> Value {
    set_in(TEST_POINT, kind, reference, label)
}

/// Stops the test point. Why: POST /api/testpoint {stop: true} and the receivers service.
pub fn stop_point() -> bool {
    stop_in(TEST_POINT)
}

/// Gives the status of the test point, without its flow id. Why: GET /api/testpoint keeps the reply of test_point.py.
pub fn status() -> Value {
    let mut answer = status_in(TEST_POINT);
    if let Some(object) = answer.as_object_mut() {
        object.remove("flow_id");
    }
    answer
}

/// Gives the ring snapshot of the test point. Why: the MXL engine serves it with its flows.
pub fn ring_snapshot(bins: usize) -> Option<Value> {
    ring_snapshot_in(TEST_POINT, bins)
}

/// Gives the new ring audio of the test point since the cursor `since`. At most the newest `maximum_frames` frames.
///
/// Why: the /pcm route plays the test point. The cursor is a ring position. A cursor below 0 starts now and gives
/// no frames. This is the same as the /pcm route in ward-beck-audio-tab.py.
pub fn pcm_since(since: i64, maximum_frames: usize) -> Option<PcmChunk> {
    pcm_since_in(TEST_POINT, since, maximum_frames)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mxl_reader::*;
    use std::time::Instant;
    use wbs_plugin::services::{FlowInformation, Mxl};

    #[test]
    fn manual_streams() {
        let stream = manual_stream("239.1.44.167:5004/8ch/L24/48000/0.125").unwrap();
        assert_eq!((stream["multicast_ip"].as_str(), stream["port"].as_i64(), stream["channels"].as_i64()), (Some("239.1.44.167"), Some(5004), Some(8)));
        assert_eq!(stream["ptime"].as_f64(), Some(0.125));
        assert_eq!(manual_stream("239.3.44.167:5004").unwrap()["channels"].as_i64(), Some(2));
        assert!(manual_stream("Desk preMO").is_none());
    }

    /// Gives `channel_count` channels of a sine of `frame_count` frames at the amplitude `amplitude`. Why: the ring tests need audio.
    fn tone(frame_count: usize, amplitude: f32, channel_count: usize) -> Vec<Vec<f32>> {
        (0..channel_count).map(|channel| (0..frame_count).map(|frame| amplitude * ((frame as f32 * 0.05 + channel as f32).sin())).collect()).collect()
    }

    #[test]
    fn ring_geometry() {
        let ring = TapRing::new(2, 1024, 48000, 0.0);
        assert_eq!(ring.length, 10240);
        assert_eq!(ring.bin_count, 720);
        let ring = TapRing::new(8, 48, 48000, RING_SECONDS);
        assert_eq!(ring.length, 480000);
        let ring = TapRing::new(1, 32, 48000, 0.0);
        assert_eq!(ring.bin_count, 320);
    }

    #[test]
    fn ring_write_wraps_and_meters() {
        let mut ring = TapRing::new(2, 1024, 48000, 0.0);
        for _ in 0..12 {
            ring.write(&tone(1024, 0.5, 2));
        }
        assert_eq!(ring.packets, 12);
        assert_eq!(ring.head, (12 * 1024) % 10240);
        assert!(ring.peak[0] > 0.49 && ring.peak[0] <= 0.5);
        let snapshot = ring.snapshot(60);
        assert_eq!(snapshot.len(), 2);
        assert_eq!(snapshot[0]["min"].as_array().unwrap().len(), 60);
        assert!(snapshot[0]["peak_db"].as_f64().unwrap() < -6.0);
        let keys: Vec<&String> = snapshot[0].as_object().unwrap().keys().collect();
        assert_eq!(keys, vec!["min", "max", "peak_db", "rms_db"]);
        // A write longer than the ring keeps the newest `length` frames.
        let mut big = vec![vec![0.0f32; 20000]; 2];
        big[0][19999] = 0.25;
        ring.write(&big);
        assert_eq!(ring.data[0][(ring.head + ring.length - 1) % ring.length], 0.25);
    }

    #[test]
    fn pcm_since_semantics() {
        let mut ring = TapRing::new(1, 100, 48000, 0.0); // 1000 frames.
        let planar: Vec<f32> = (0..300).map(|frame| frame as f32).collect();
        ring.write(&[planar]);
        let chunk = ring.pcm_since(-1, 9600).unwrap();
        assert_eq!((chunk.cursor, chunk.frames, chunk.payload.len()), (300, 0, 0));
        let chunk = ring.pcm_since(100, 9600).unwrap();
        assert_eq!((chunk.cursor, chunk.frames, chunk.payload.len()), (300, 200, 800));
        assert_eq!(f32::from_le_bytes(chunk.payload[0..4].try_into().unwrap()), 100.0);
        let chunk = ring.pcm_since(0, 50).unwrap(); // The reader is too far behind: it gets the newest window.
        assert_eq!(chunk.frames, 50);
        assert_eq!(f32::from_le_bytes(chunk.payload[0..4].try_into().unwrap()), 250.0);
        // The window wraps at the end of the ring.
        let planar: Vec<f32> = (0..800).map(|frame| 1000.0 + frame as f32).collect();
        ring.write(&[planar]);
        let chunk = ring.pcm_since(900, 9600).unwrap();
        assert_eq!((chunk.cursor, chunk.frames), (100, 200));
        assert_eq!(f32::from_le_bytes(chunk.payload[0..4].try_into().unwrap()), 1600.0);
    }

    #[test]
    fn graph_quantum_parse() {
        let out = "update: id:0 key:'clock.rate' value:'48000' type:''\n\
                   update: id:0 key:'clock.quantum' value:'1024' type:''\n\
                   update: id:0 key:'clock.force-quantum' value:'0' type:''\n";
        assert_eq!(parse_graph_quantum(out), 1024);
        assert_eq!(parse_graph_quantum(&out.replace("value:'0'", "value:'256'")), 256);
        assert_eq!(parse_graph_quantum(""), 1024);
        assert_eq!(parse_graph_quantum("key:'clock.quantum' value:'8'"), 32);
    }

    #[test]
    fn rtp_decode() {
        let mut packet = vec![0x80, 96, 0x00, 0x05, 0, 0, 0, 0, 0, 0, 0, 0];
        // 2 frames x 2 channel L24: +half, -half, 0, maximum.
        packet.extend_from_slice(&[0x40, 0, 0, 0xC0, 0, 0, 0, 0, 0, 0x7F, 0xFF, 0xFF]);
        let (payload, sequence) = rtp_payload(&packet).unwrap();
        assert_eq!(sequence, 5);
        let planar = decode_pcm(payload, 3, 2, 1.0 / 2147483648.0);
        assert_eq!(planar[0], vec![0.5, 0.0]);
        assert_eq!(planar[1][0], -0.5);
        assert!(planar[1][1] > 0.9999);
        // Padding and an extension.
        let mut extended = vec![0x80 | 0x20 | 0x10, 96, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0xBE, 0xDE, 0, 1, 1, 2, 3, 4];
        extended.extend_from_slice(&[0x12, 0x34, 0, 0, 2]);
        let (payload, _) = rtp_payload(&extended).unwrap();
        assert_eq!(payload, &[0x12, 0x34, 0]);
        let planar = decode_pcm(&[0x80, 0x00], 2, 1, 1.0 / 32768.0);
        assert_eq!(planar[0], vec![-1.0]);
        assert!(rtp_payload(&[0u8; 12]).is_none());
    }

    #[test]
    fn diagnosis_texts() {
        let (hint, fix) = diagnosis("239.1.44.158", 5004, "enp5s0f0", 10.0, 1010.0, true);
        assert_eq!(hint, "239.1.44.158:5004 is blocked by the UFW firewall");
        assert_eq!(
            fix["why"],
            "enp5s0f0 is receiving 1010 multicast frames/s since the join (was 10/s), so the stream reaches this machine, \
             but UFW (incoming policy DROP) discards it before the socket. Opening it needs your password, so run one of these in a terminal."
        );
        assert_eq!(fix["options"][0]["command"], "sudo iptables -I INPUT -i enp5s0f0 -p udp -d 239.0.0.0/8 --dport 5004 -j ACCEPT");
        assert_eq!(fix["options"][1]["command"], "sudo ufw allow in on enp5s0f0 proto udp to 239.0.0.0/8 port 5004");
        let (hint, fix) = diagnosis("239.1.44.158", 5004, "eth0", 0.0, 500.0, false);
        assert_eq!(hint, "239.1.44.158:5004 reaches eth0 but not the socket");
        assert_eq!(fix["title"], "Check the host firewall");
        let (hint, fix) = diagnosis("239.1.44.158", 5004, "", -1.0, -1.0, false);
        assert_eq!(hint, "no RTP for 239.1.44.158:5004 on any interface: the sender may be stopped, or the switch is not forwarding this group (IGMP)");
        assert!(fix.is_null());
    }

    #[test]
    fn pipewire_resolution() {
        let objects = json!([
            {"id": 50, "type": "PipeWire:Interface:Node", "info": {"props": {"media.class": "Audio/Sink", "node.name": "wbs_meter_tap", "audio.channels": 2}}},
            {"id": 60, "type": "PipeWire:Interface:Node", "info": {"props": {"media.class": "Stream/Input/Audio", "node.name": "parec"}}},
            {"id": 61, "type": "PipeWire:Interface:Port", "info": {"props": {"node.id": 60}}},
            {"id": 70, "type": "PipeWire:Interface:Link", "info": {"input-node-id": 60, "output-node-id": 50}},
            {"id": 80, "type": "PipeWire:Interface:Node", "info": {"props": {"media.class": "Audio/Source", "node.name": "alsa_input.x", "alsa.card": 1, "audio.channels": 4}}},
            {"id": 81, "type": "PipeWire:Interface:Node", "info": {"props": {"media.class": "Stream/Output/Audio", "node.name": "n", "object.serial": 1234, "application.name": "Firefox"}}}
        ]);
        let objects = objects.as_array().unwrap().clone();
        let ((arguments, description, channel_count), _) = resolve_pipewire_in("pw", "61", objects.clone()).unwrap();
        assert_eq!(arguments, vec!["--device=wbs_meter_tap.monitor"]);
        assert_eq!(description, "wbs_meter_tap (sink monitor) -> parec");
        assert_eq!(channel_count, 2);
        let ((arguments, description, channel_count), _) = resolve_pipewire_in("hw", "card1", objects.clone()).unwrap();
        assert_eq!((arguments[0].as_str(), description.as_str(), channel_count), ("--device=alsa_input.x", "alsa_input.x (source)", 4));
        let ((arguments, description, _), _) = resolve_pipewire_in("pw", "81", objects.clone()).unwrap();
        assert_eq!((arguments[0].as_str(), description.as_str()), ("--monitor-stream=1234", "Firefox (playback stream)"));
        let error = resolve_pipewire_in("pw", "999", objects.clone()).unwrap_err();
        assert_eq!(error.message, "PipeWire object 999 is gone");
        // A pw-dump that never answered is not "gone".
        let error = resolve_pipewire_in("pw", "61", Vec::new()).unwrap_err();
        assert!(error.message.contains("did not answer"), "{}", error.message);
        let error = resolve_pipewire_in("pw", "abc", objects.clone()).unwrap_err();
        assert_eq!(error.message, "not a PipeWire object id: abc");
        let error = resolve_pipewire_in("hw", "card7", objects.clone()).unwrap_err();
        assert_eq!(error.message, "ALSA card 7 has no PipeWire node (profile off or card busy)");
        let error = resolve_pipewire_in("pw", "70", objects).unwrap_err();
        assert_eq!(error.message, "PipeWire object 70 carries no tappable audio");
    }

    #[test]
    fn information_contract_and_unknown_kind() {
        let point = TestPoint::new(TEST_POINT, "nmos", "x", "");
        point.start();
        std::thread::sleep(Duration::from_millis(50));
        let information = point.information();
        let keys: Vec<&String> = information.as_object().unwrap().keys().collect();
        assert_eq!(
            keys,
            vec![
                "kind", "ref", "label", "source", "status", "error", "hint", "fix", "sample_rate", "channel_count",
                "packet_frames", "packet_ms", "ring_frames", "ring_ms", "packets", "lost_packets", "sender_drift_parts_per_million"
            ]
        );
        assert_eq!(information["status"], "error");
        assert_eq!(information["error"], "'nmos' points cannot be metered");
        assert_eq!(information["label"], "x");
        assert!(information["packet_ms"].is_null() && information["ring_ms"].is_null());
        point.stop();
    }

    #[test]
    fn receivers_are_their_own_flows() {
        assert_eq!(slot_named("network"), Some(1));
        assert_eq!(slot_named("moip"), Some(2));
        assert_eq!(slot_of_flow("wbs-moip-rx"), Some(2));
        // The eight receivers of the RX-8. Each has its own AMS-81 fold-down.
        assert_eq!((slot_named("rx1"), slot_named("rx8"), slot_named("rx16")), (Some(3), Some(10), Some(18)));
        assert_eq!(slot_of_fold("wbs-rx8-ams81"), Some(10));
        let point = TestPoint::new(1, "aoip", "studio", "");
        lock(&point.state).ring = Some(TapRing::new(2, 48, 48000, 0.0));
        let snapshot = point.ring_snapshot(60).unwrap();
        assert_eq!(snapshot["flow_id"], "wbs-network-rx");
        assert_eq!(snapshot["kind"], "receiver");
        assert_eq!(snapshot["slot"], "network");
        assert_eq!(snapshot["label"], "NETWORK RX \u{b7} studio");
        let statuses = receivers_status();
        assert_eq!(statuses["moip"]["flow_id"], "wbs-moip-rx");
        assert_eq!(statuses["network"]["active"], false);
    }

    #[test]
    fn cinema_goes_around_the_receiver_lines() {
        assert!(around_receivers("mxl", "wbs-cinema-out").unwrap_err().contains("around the RX lines"));
        assert!(around_receivers("mxl", "wbs-rack-m466-1").is_ok());
        assert!(around_receivers("aoip", "wbs-cinema-out").is_ok(), "only the MXL flow id is known here");
    }

    #[test]
    fn receivers_fold_to_ams81() {
        assert_eq!(slot_of_fold("wbs-network-ams81"), Some(1));
        assert_eq!(slot_of_fold("wbs-moip-ams81"), Some(2));
        assert_eq!(slot_of_fold(""), None);
        assert_eq!(slot_of_flow("wbs-moip-ams81"), None);
        let eight: Vec<Vec<f32>> = (0..8).map(|channel| vec![(channel + 1) as f32 / 10.0; 48]).collect();
        // The test point has no fold-down.
        let test_point = TestPoint::new(TEST_POINT, "pw", "1", "");
        {
            let mut state = lock(&test_point.state);
            state.ring = Some(TapRing::new(8, 48, 48000, 0.0));
            state.write_planar(TEST_POINT, &eight);
            assert!(state.fold.is_none() && state.ring.as_ref().unwrap().packets == 1);
        }
        // A receiver folds each packet into a stereo ring at the same packet size and rate.
        let receiver = TestPoint::new(1, "aoip", "studio", "");
        let want = ams81::settings()[1].loop_out(&eight);
        {
            let mut state = lock(&receiver.state);
            state.channels = 8;
            state.write_planar(1, &eight); // No ring yet: nothing happens.
            assert!(state.fold.is_none());
            state.ring = Some(TapRing::new(8, 48, 48000, RING_SECONDS));
            state.write_planar(1, &eight);
            let fold = state.fold.as_ref().unwrap();
            assert_eq!((fold.channels, fold.packet_frames, fold.sample_rate, fold.packets), (6, 48, 48000, 1), "the loop out is 5.1");
            assert_eq!(fold.length, state.ring.as_ref().unwrap().length);
            assert_eq!((fold.data[0][0], fold.data[1][47]), (want[0][0], want[1][47]));
            // A new packet size makes the fold ring again.
            state.ring = Some(TapRing::new(8, 96, 48000, RING_SECONDS));
            state.write_planar(1, &eight);
            assert_eq!((state.fold.as_ref().unwrap().packet_frames, state.fold.as_ref().unwrap().packets), (96, 1));
        }
        let snapshot = receiver.fold_snapshot(60).unwrap();
        assert_eq!(snapshot["flow_id"], "wbs-network-ams81");
        assert_eq!(snapshot["channel_count"], 6);
        assert_eq!(snapshot["channels"].as_array().unwrap().len(), 6);
        let selection = ams81::settings()[1].select_name();
        assert_eq!(snapshot["label"], format!("NETWORK RX \u{b7} AMS-81 {selection} \u{b7} studio"));
        assert_eq!(receiver.ring_snapshot(60).unwrap()["channel_count"], 8);
        // The status and the fold-down API.
        let statuses = receivers_status();
        assert_eq!(statuses["network"]["fold_flow_id"], "wbs-network-ams81");
        assert_eq!(statuses["moip"]["ams81"], json!(ams81::settings()[2].select_name()));
        assert!(status().get("fold_flow_id").is_none());
        let ams_status = ams81_status();
        assert_eq!(ams_status["moip"]["flow_id"], "wbs-moip-ams81");
        assert_eq!(ams_status["network"]["presets"]["D"]["R"].as_array().unwrap().len(), 8);
        assert!(ams_status.get("testpoint").is_none());
    }

    #[test]
    fn ring_snapshot_contract() {
        let point = TestPoint::new(TEST_POINT, "pw", "111", "lbl");
        {
            let mut state = lock(&point.state);
            state.packet_frames = 1024;
            let mut ring = TapRing::new(2, 1024, 48000, 0.0);
            for _ in 0..6 {
                ring.write(&tone(1024, 0.0, 2));
            }
            state.ring = Some(ring);
        }
        let snapshot = point.ring_snapshot(60).unwrap();
        let keys: Vec<&String> = snapshot.as_object().unwrap().keys().collect();
        assert_eq!(
            keys,
            vec![
                "kind", "ref", "label", "source", "status", "error", "hint", "fix", "sample_rate", "channel_count",
                "packet_frames", "packet_ms", "ring_frames", "ring_ms", "packets", "lost_packets", "sender_drift_parts_per_million", "flow_id",
                "slot", "buffer_length", "write_head", "meter_head", "write_seq", "channels"
            ]
        );
        assert_eq!(snapshot["kind"], "testpoint");
        assert_eq!(snapshot["label"], "TEST POINT \u{b7} lbl");
        assert_eq!(snapshot["packet_ms"], 21.333);
        assert_eq!(snapshot["ring_ms"], 213.333);
        assert_eq!((&snapshot["write_head"], &snapshot["meter_head"]), (&json!(6144), &json!(5120)));
        assert_eq!(snapshot["channels"][0]["peak_db"], -120.0);
        assert_eq!(serde_json::to_string(&snapshot["channels"][0]["min"][0]).unwrap(), "0.0");
        // negative zeros read as silence too, on every processor
        let mut ring = TapRing::new(2, 1024, 48000, 0.0);
        ring.write(&vec![vec![-0.0f32; 1024]; 2]);
        let channel = &ring.snapshot(60)[0];
        assert_eq!(serde_json::to_string(&(&channel["min"][0], &channel["max"][0])).unwrap(), "[0.0,0.0]");
    }

    /// An MXL writer of another process. The tests start, stop, restart and resize it.
    ///
    /// Why: the tests of `MxlReader` need a writer that they control.
    struct FakeFlow {
        state: Mutex<FakeState>,
    }
    /// The state of the fake writer. Why: the tests change it between two polls.
    struct FakeState {
        present: bool,
        has_index: bool,
        index: u64,
        information: FlowInformation,
    }
    impl FakeFlow {
        /// Makes a writer with a ring of `length` frames and `channel_count` channels. Why: each test starts with one.
        fn new(length: usize, channel_count: usize) -> Self {
            FakeFlow { state: Mutex::new(FakeState { present: true, has_index: true, index: 1_000_000, information: Self::information_of(length, channel_count) }) }
        }
        /// Gives the flow information of a ring of `length` frames and `channel_count` channels. Why: a resize changes it.
        fn information_of(length: usize, channel_count: usize) -> FlowInformation {
            FlowInformation {
                flow_id: "cbc-player".into(),
                label: "CBC".into(),
                domain_id: "domain-wbs-test-signals".into(),
                channel_count,
                sample_rate: 48000,
                quantum: 48,
                buffer_length: length,
            }
        }
        /// Moves the write index `frames` frames. Why: the writer writes.
        fn advance(&self, frames: u64) {
            lock(&self.state).index += frames;
        }
    }
    impl Mxl for FakeFlow {
        fn flow_information(&self, id: &str) -> Option<FlowInformation> {
            let state = lock(&self.state);
            (state.present && id == "cbc-player").then(|| state.information.clone())
        }
        fn write_head(&self, _id: &str) -> Option<usize> {
            let state = lock(&self.state);
            state.present.then(|| (state.index % state.information.buffer_length as u64) as usize)
        }
        fn write_index(&self, _id: &str) -> Option<u64> {
            let state = lock(&self.state);
            (state.present && state.has_index).then_some(state.index)
        }
        // Each sample is its ring position. Thus a read shows where it came from.
        fn read_planar(&self, _id: &str, start: usize, count: usize) -> Vec<Vec<f32>> {
            let state = lock(&self.state);
            let length = state.information.buffer_length;
            (0..state.information.channel_count).map(|_| (0..count).map(|offset| ((start + offset) % length) as f32).collect()).collect()
        }
    }

    /// Gives `t` + `n` milliseconds. Why: the tests give the reader a fixed time.
    fn after_milliseconds(start: Instant, milliseconds: u64) -> Instant {
        start + Duration::from_millis(milliseconds)
    }

    #[test]
    fn mxl_reader_follows_writer_through_stop_and_restart() {
        let fake = FakeFlow::new(4800, 2);
        let start = Instant::now();
        let mut reader = MxlReader::new("cbc-player", start);
        // The first poll: the flow is found, the reader runs, and it reads no old audio.
        let step = reader.poll(&fake, start);
        assert_eq!(step.flow.as_ref().unwrap().buffer_length, 4800);
        assert_eq!(step.status, Some(("running".into(), None)));
        assert!(step.audio.is_none());
        let first_write_head = (1_000_000 % 4800) as f32;
        // The writer moves: the reader reads exactly the new frames.
        fake.advance(480);
        let step = reader.poll(&fake, after_milliseconds(start, 10));
        let audio = step.audio.unwrap();
        assert_eq!((audio.len(), audio[0].len(), audio[0][0]), (2, 480, first_write_head));
        assert!(step.status.is_none() && step.flow.is_none() && step.lost == 0);

        // The flow folder is removed: the reader waits, says it one time, and keeps the id.
        lock(&fake.state).present = false;
        let step = reader.poll(&fake, after_milliseconds(start, 20));
        assert_eq!(step.status, Some(("waiting".into(), Some(MXL_GONE.into()))));
        assert!(reader.poll(&fake, after_milliseconds(start, 70)).status.is_none());
        assert_eq!(reader.id, "cbc-player");

        // The flow comes back with a new ring (length, channels) and a new absolute index.
        {
            let mut state = lock(&fake.state);
            state.present = true;
            state.index = 100;
            state.information = FakeFlow::information_of(9600, 4);
        }
        let step = reader.poll(&fake, after_milliseconds(start, 120));
        let flow = step.flow.unwrap();
        assert_eq!((flow.buffer_length, flow.channel_count), (9600, 4));
        assert_eq!(step.status, Some(("running".into(), None)));
        assert!(step.audio.is_none());
        fake.advance(48);
        let audio = reader.poll(&fake, after_milliseconds(start, 121)).audio.unwrap();
        assert_eq!((audio.len(), audio[0].len(), audio[0][0]), (4, 48, 100.0));

        // The head stops: no change before 1 s, then "writer stopped".
        assert!(reader.poll(&fake, after_milliseconds(start, 700)).status.is_none());
        let step = reader.poll(&fake, after_milliseconds(start, 1300));
        assert_eq!(step.status, Some(("waiting".into(), Some(MXL_STOPPED.into()))));
        assert_eq!(reader.stalls, 2);
        // The head moves again: the reader runs from the new head, then reads audio as usual.
        fake.advance(48);
        let step = reader.poll(&fake, after_milliseconds(start, 1400));
        assert_eq!(step.status, Some(("running".into(), None)));
        assert!(step.audio.is_none());
        fake.advance(48);
        assert_eq!(reader.poll(&fake, after_milliseconds(start, 1401)).audio.unwrap()[0].len(), 48);

        // A restart in place (the index goes back to 7): the reader starts at the head, reads no old ring and counts no loss.
        lock(&fake.state).index = 7;
        let step = reader.poll(&fake, after_milliseconds(start, 1402));
        assert!(step.audio.is_none() && step.lost == 0 && step.status.is_none());
        assert_eq!(reader.restarts, 1);
        fake.advance(48);
        let audio = reader.poll(&fake, after_milliseconds(start, 1403)).audio.unwrap();
        assert_eq!((audio[0].len(), audio[0][0]), (48, 7.0));
    }

    #[test]
    fn mxl_reader_overrun_and_unindexed_jump() {
        let fake = FakeFlow::new(4800, 2);
        let start = Instant::now();
        let mut reader = MxlReader::new("cbc-player", start);
        reader.poll(&fake, start);
        // The reader was away 200 milliseconds while the writer wrote 9600 frames into a ring of 4800:
        // an overrun of (9600 - 4800) / 48 packets. Then the reader continues from the head.
        fake.advance(9600);
        let step = reader.poll(&fake, after_milliseconds(start, 200));
        assert!(step.audio.is_none());
        assert_eq!((step.lost, reader.restarts), (100, 0));
        fake.advance(48);
        assert_eq!(reader.poll(&fake, after_milliseconds(start, 201)).audio.unwrap()[0].len(), 48);
        // A writer with no absolute index: a head much further than the time allows is a restart.
        lock(&fake.state).has_index = false;
        fake.advance(48);
        assert_eq!(reader.poll(&fake, after_milliseconds(start, 202)).audio.unwrap()[0].len(), 48);
        fake.advance(3000);
        let step = reader.poll(&fake, after_milliseconds(start, 203));
        assert!(step.audio.is_none() && step.lost == 0);
        assert_eq!(reader.restarts, 1);
        fake.advance(48);
        assert_eq!(reader.poll(&fake, after_milliseconds(start, 204)).audio.unwrap()[0].len(), 48);
    }

    #[test]
    fn mxl_step_into_slot() {
        let point = TestPoint::new(1, "mxl", "cbc-player", "");
        let fake = FakeFlow::new(4800, 2);
        let start = Instant::now();
        let mut reader = MxlReader::new("cbc-player", start);
        point.apply_mxl(&reader.poll(&fake, start));
        fake.advance(480);
        point.apply_mxl(&reader.poll(&fake, after_milliseconds(start, 10)));
        let information = point.information();
        assert_eq!((information["status"].as_str(), information["packets"].as_u64(), information["channel_count"].as_u64()), (Some("running"), Some(1), Some(2)));
        lock(&fake.state).present = false;
        point.apply_mxl(&reader.poll(&fake, after_milliseconds(start, 20)));
        let information = point.information();
        assert_eq!((information["status"].as_str(), information["hint"].as_str()), (Some("waiting"), Some(MXL_GONE)));
        // The flow comes back with 4 channels: the ring follows, and the fold ring is made again from it.
        {
            let mut state = lock(&fake.state);
            state.present = true;
            state.information = FakeFlow::information_of(4800, 4);
        }
        point.apply_mxl(&reader.poll(&fake, after_milliseconds(start, 70)));
        fake.advance(48);
        point.apply_mxl(&reader.poll(&fake, after_milliseconds(start, 71)));
        let information = point.information();
        assert_eq!((information["status"].as_str(), information["channel_count"].as_u64(), information["packets"].as_u64()), (Some("running"), Some(4), Some(1)));
        assert!(information["hint"].is_null());
        assert_eq!(lock(&point.state).fold.as_ref().unwrap().packets, 1);
    }

    /// Tests a live PipeWire point: TP_PW_REF=<object id>. Run it with --ignored --nocapture (it needs the system).
    #[test]
    #[ignore]
    fn live_pipewire_point() {
        let reference = std::env::var("TP_PW_REF").unwrap_or_else(|_| "111".into());
        let information = set_point("pw", &reference, "");
        println!("{information}");
        std::thread::sleep(Duration::from_secs(2));
        let current = status();
        println!("{current}");
        let snapshot = ring_snapshot(60).unwrap();
        println!("write_head={} packets={}", snapshot["write_head"], snapshot["write_seq"]);
        let chunk = pcm_since(0, 9600).unwrap();
        println!("pcm frames={} bytes={}", chunk.frames, chunk.payload.len());
        assert!(stop_point());
        assert_eq!(current["point"]["status"], "running");
    }

    /// Tests a live AES67 point: TP_AOIP_REF=<session name / id / device IP (Internet Protocol)>. It waits for SAP.
    #[test]
    #[ignore]
    fn live_aoip_point() {
        let reference = std::env::var("TP_AOIP_REF").unwrap_or_else(|_| "Desk preMO".into());
        wbs_plugin::services::aoip().ensure_started();
        set_point("aoip", &reference, "");
        for _ in 0..50 {
            std::thread::sleep(Duration::from_secs(1));
            let current = status();
            if current["point"]["status"] == "running" && current["point"]["packets"].as_u64().unwrap_or(0) > 100 {
                break;
            }
        }
        let current = status();
        println!("{current}");
        let snapshot = ring_snapshot(60).unwrap();
        println!("peak_db ch0={} write_head={}", snapshot["channels"][0]["peak_db"], snapshot["write_head"]);
        stop_point();
    }
}
