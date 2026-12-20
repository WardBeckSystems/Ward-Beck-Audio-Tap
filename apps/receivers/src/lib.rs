// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The test point and the receivers. Each slot has its own ring and meters. This crate is the port of
//! test_point.py.
//!
//! Why: the XTM must meter and route audio from any source: a sound card, a PipeWire node, an MXL flow or an
//! AES67 / RAVENNA stream. The router's NETWORK RX and MOIP RX inputs and the RX 1 … 16 modules
//! (user, 2026-12-06: "8 inputs, 8 ams that are in the back ground"; 2026-12-08: "16... so 8 and 8") receive
//! through these slots.
//!
//! CONTRACT: keep the pub signatures of this file.
//!
//! The test point is one probe at a time, like the probe on a test-point jack. The Tap puts the audio of the
//! point into its own ring and meters each channel (peak / RMS) from the ring. The ring holds 10 s.
//!
//! | kind | Source | What the Tap does | Packet |
//! |---|---|---|---|
//! | hw | ALSA card | Reads its PipeWire source (or sink monitor) with parec | PipeWire graph quantum |
//! | pw | PipeWire node or port | Reads the source, sink monitor or playback stream (monitor-stream). For a capture stream, it reads the node that feeds it | PipeWire graph quantum |
//! | mxl | MXL flow | Reads behind the write head of the flow (shared memory) | Flow quantum (grain) |
//! | aoip | AES67 / RAVENNA RTP | Joins the multicast group of the SDP and decodes L24 / L16 | Measured RTP payload (ptime x rate) |
//! | gst | The same stream through ipMXL-67-30-gst (GStreamer: udpsrc ! rtpjitterbuffer ! rtpL24depay, apps/ipmxl) | Puts the packets in order and removes the jitter | SDP ptime x rate |
//!
//! The Tap makes no audio here. When the Tap cannot reach a point, the point tells why.
//!
//! This file holds the slot table, the shared helpers and the API. Other files:
//! - ring.rs: the ring of a slot, with its waveform bins and meters (`TapRing`).
//! - point.rs: one slot's receiver: its state, its thread and its views (`TestPoint`).
//! - pipewire.rs: hw and pw points: the PipeWire graph and parec.
//! - mxl_reader.rs: mxl points: the reader that follows the write head of a flow.
//! - rtp.rs: aoip and gst points: the SDP, the RTP socket, the decoder and the diagnosis of a silent stream.
//! - publish.rs: the MXL flows that the receivers write (wbs-rxN, wbs-rxN-ams81).
//! - ams81.rs: the AMS-81 fold-down of each receiver.
//! - plugin.rs: the plugin that connects the crate to the Tap host (routes, services, signal path).

pub mod ams81;
mod mxl_reader;
mod pipewire;
pub mod plugin;
mod point;
mod publish;
mod ring;
mod rtp;
pub use mxl_reader::MXL_STALL;
pub use pipewire::{parse_graph_quantum, resolve_pipewire_in, PwTarget};
pub use plugin::plug;
pub use ring::TapRing;
pub use rtp::{decode_pcm, diagnosis, manual_stream, rtp_payload};

use point::{Shared, TestPoint};
use serde_json::{json, Map, Value};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use wbs_common::{run_cmd, PcmChunk};
use wbs_pyshim::socket as py;

/// The number of packets in a ring when the ring has no fixed time (`seconds` = 0 in `TapRing::new`).
///
/// Why: the unit tests make rings of this size. The live points use `RING_SECONDS`.
pub const RING_PACKETS: usize = 10;
/// The time that each ring holds, in seconds. Why: each test point (ALSA, PipeWire, MXL, AoIP) keeps 10 s.
pub const RING_SECONDS: f64 = 10.0;
/// The maximum number of channels of a point. Why: the parec and RTP decoders clip the channel count to it.
pub const MAX_CHANNELS: usize = 16;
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
/// The table of all slots: the test point, NETWORK RX, MOIP RX and RX 1 … 16.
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
    SLOTS.iter().position(|s| s.name == name)
}

/// Gives the index of the slot that writes the MXL flow `flow_id`.
///
/// Why: the MXL engine asks the receivers for the audio and the multicast group of a flow by its id.
pub fn slot_of_flow(flow_id: &str) -> Option<usize> {
    SLOTS.iter().position(|s| s.flow_id == flow_id)
}

/// Gives the index of the receiver whose AMS-81 fold-down has the flow id `flow_id`.
///
/// Why: the fold-down is a flow of its own. The MXL engine and the signal path find its receiver by this id.
pub fn slot_of_fold(flow_id: &str) -> Option<usize> {
    SLOTS.iter().position(|s| !s.fold_flow_id.is_empty() && s.fold_flow_id == flow_id)
}

/// Locks a mutex. A poisoned mutex gives its value.
///
/// Why: a panic in one receiver thread must not stop the API and the other receivers.
pub(crate) fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// An error in the form of a Python exception. The point shows it as "<Class>: <message>" in its error.
///
/// Why: the port keeps the error texts of test_point.py, so that the XTM face shows the same errors.
#[derive(Debug)]
pub struct PyErr {
    pub class: &'static str,
    pub msg: String,
}

impl PyErr {
    /// Makes a LookupError. Why: a source that the Tap cannot find gives this class in test_point.py.
    pub(crate) fn lookup(msg: impl Into<String>) -> Self {
        PyErr { class: "LookupError", msg: msg.into() }
    }
}

/// Makes the Python OSError class (or its subclass) from an I/O error. Why: `?` on socket and process calls.
impl From<std::io::Error> for PyErr {
    fn from(e: std::io::Error) -> Self {
        PyErr { class: py::exception_class(&e), msg: py::os_error(&e) }
    }
}

/// Makes the error from (class, message). Why: `?` on the `wbs_pyshim` helpers, which give this pair.
impl From<(&'static str, String)> for PyErr {
    fn from(e: (&'static str, String)) -> Self {
        PyErr { class: e.0, msg: e.1 }
    }
}

/// Runs a command and gives its output. An error or a timeout gives "".
///
/// Why: pw-dump, pw-metadata and ip give the facts that the points need. A missing tool must not stop a point.
pub(crate) fn run(args: &[&str], timeout: f64) -> String {
    run_cmd(args, Duration::from_secs_f64(timeout)).unwrap_or_default()
}

/// Gives the table of the running points: one `TestPoint` or None for each slot.
///
/// Why: the API starts, stops and reads the points through this one table.
fn active() -> &'static Mutex<[Option<Shared>; SLOTS.len()]> {
    static A: OnceLock<Mutex<[Option<Shared>; SLOTS.len()]>> = OnceLock::new();
    A.get_or_init(|| Mutex::new(std::array::from_fn(|_| None)))
}

/// Gives the running point of slot `slot`, or None. Why: each read of the API takes a point from the table.
fn current_in(slot: usize) -> Option<Shared> {
    lock(active()).get(slot).cloned().flatten()
}

/// The MXL flows that go around the receivers: no receiver line (RX 1 … 16, NETWORK RX, MOIP RX) takes them.
///
/// Why: the owner's decision on XTM.WBSps.ca#148 (2026-12-14): the M419 Cinema Processor's 7.2.4 (wbs-cinema-out,
/// 13 channels) goes around the RX lines, not through a 13-channel AMS-81. A receiver's AMS-81 has 8 strips, so
/// channels 9 … 13 (the heights and LFE2) would drop. The 7.2.4 leaves whole: its own 13-channel AES67 transmitter
/// (wbs-aes67 `on_demand`), a DA of the DISTRIBUTION rack, any reader of the MXL flow; the M419's own bars meter it.
pub const AROUND_RX: [&str; 1] = ["wbs-cinema-out"];

/// Refuses a source that goes around the receivers (`AROUND_RX`). Gives the reason, with where the flow goes instead.
///
/// Why: POST /api/receiver checks it before a receiver starts. The IS-05 connect starts only kind aoip, so it never
/// meets the MXL flow; an AES67 session of the 7.2.4 is not refused here.
pub fn around_rx(kind: &str, reference: &str) -> Result<(), String> {
    if kind == "mxl" && AROUND_RX.contains(&reference) {
        return Err(format!(
            "{reference} goes around the RX lines (XTM.WBSps.ca#148): its 7.2.4 is 13 channels and an AMS-81 takes 8; \
             take it whole from its own AES67 transmitter, a DA of the DISTRIBUTION rack or the MXL flow"
        ));
    }
    Ok(())
}

/// Stops slot `slot`, then starts it on the source `reference` of the kind `kind`. Gives the info of the point.
///
/// Why: POST /api/testpoint and POST /api/receiver connect a slot to a new source. The 150 ms wait lets the
/// first status come into the reply.
pub fn set_in(slot: usize, kind: &str, reference: &str, label: &str) -> Value {
    stop_in(slot);
    let tp = TestPoint::new(slot, kind, reference, label);
    wbs_log::info(SLOTS[slot].name, &format!("{} {} ({})", kind, reference, tp.label));
    lock(active())[slot] = Some(tp.clone());
    tp.start();
    std::thread::sleep(Duration::from_millis(150));
    tp.info()
}

/// Stops slot `slot`. Gives true when a point was running.
///
/// Why: a stop request, a new source and the shutdown of the Tap remove the point and its MXL flows.
pub fn stop_in(slot: usize) -> bool {
    let tp = lock(active())[slot].take();
    match tp {
        Some(tp) => {
            wbs_log::info(SLOTS[slot].name, &format!("stopped ({})", tp.label));
            tp.stop();
            true
        }
        None => false,
    }
}

/// Gives the status of slot `slot`: {active, flow_id, fold_flow_id, ams81, point}.
///
/// Why: GET /api/receiver, GET /api/testpoint and the signal path show the state of each slot.
pub fn status_in(slot: usize) -> Value {
    let tp = current_in(slot);
    let mut m = Map::new();
    m.insert("active".into(), json!(tp.is_some()));
    m.insert("flow_id".into(), json!(SLOTS[slot].flow_id));
    if !SLOTS[slot].fold_flow_id.is_empty() {
        m.insert("fold_flow_id".into(), json!(SLOTS[slot].fold_flow_id));
        m.insert("ams81".into(), json!(ams81::settings()[slot].select_name()));
    }
    m.insert("point".into(), tp.map(|t| t.info()).unwrap_or(Value::Null));
    Value::Object(m)
}

/// Gives the ring snapshot (waveform bins and meters) of slot `slot`. Why: the MXL engine serves it with its flows.
pub fn ring_snapshot_in(slot: usize, bins: usize) -> Option<Value> {
    current_in(slot)?.ring_snapshot(bins)
}

/// Gives the new ring audio of slot `slot` since the cursor `since`. Why: the /pcm route plays a receiver.
pub fn pcm_since_in(slot: usize, since: i64, max_frames: usize) -> Option<PcmChunk> {
    let tp = current_in(slot)?;
    let s = lock(&tp.st);
    s.ring.as_ref()?.pcm_since(since, max_frames)
}

/// Gives the multicast group that slot `slot` receives. None = the slot receives no RTP.
///
/// Why: the MXL engine and the signal path show the group of a receiver's flow.
pub fn source_group_in(slot: usize) -> Option<String> {
    let tp = current_in(slot)?;
    let s = lock(&tp.st);
    s.group.clone()
}

/// Gives the snapshot of the AMS-81 fold-down ring of slot `slot`. Why: the fold-down shows as its own flow.
pub fn fold_snapshot_in(slot: usize, bins: usize) -> Option<Value> {
    current_in(slot)?.fold_snapshot(bins)
}

/// Gives the new audio of the AMS-81 fold-down of a receiver. The cursor works as in `pcm_since_in`.
///
/// Why: the /pcm route plays the fold-down flow.
pub fn fold_pcm_since_in(slot: usize, since: i64, max_frames: usize) -> Option<PcmChunk> {
    let tp = current_in(slot)?;
    let s = lock(&tp.st);
    s.fold.as_ref()?.pcm_since(since, max_frames)
}

/// Gives the fold-down of each receiver: {network: {select, presets, flow_id}, moip: {...}, ...}.
///
/// Why: GET /api/ams81 and the reply of POST /api/ams81 show the AMS-81 face of each receiver.
pub fn ams81_status() -> Value {
    let a = ams81::settings();
    let mut m = Map::new();
    for (i, s) in SLOTS.iter().enumerate().filter(|(_, s)| !s.fold_flow_id.is_empty()) {
        let mut v = a[i].to_json();
        if let Some(o) = v.as_object_mut() {
            o.insert("flow_id".into(), json!(s.fold_flow_id));
        }
        m.insert(s.name.into(), v);
    }
    Value::Object(m)
}

/// Gives the status of each receiver (not the test point): {network: {active, flow_id, point}, moip: {...}, ...}.
///
/// Why: GET /api/receiver and the receivers service give the router's receivers in one reply.
pub fn receivers_status() -> Value {
    let mut m = Map::new();
    for (i, s) in SLOTS.iter().enumerate().skip(1) {
        m.insert(s.name.into(), status_in(i));
    }
    Value::Object(m)
}

/// Gives each slot (the receivers and the test point) as a device of the plugin.
///
/// Why: GET /api/plugins lists each device: its source, the MXL flows it writes, its group:port and SAP name.
/// The function only locks the state of each slot for a short time. It does no I/O.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let fold = ams81::settings().iter().map(|a| a.select_name()).collect::<Vec<_>>();
    SLOTS
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let mut d = wbs_plugin::Device {
                id: s.name.into(),
                label: s.title.into(),
                kind: s.kind.into(),
                endpoints: if i == TEST_POINT {
                    vec!["/api/testpoint".into()]
                } else {
                    vec![format!("/api/receiver#{}", s.name), format!("/api/ams81#{}", s.name)]
                },
                ..Default::default()
            };
            let mut x = Map::new();
            x.insert("flow_id".into(), json!(s.flow_id));
            if !s.fold_flow_id.is_empty() {
                x.insert("fold_flow_id".into(), json!(s.fold_flow_id));
                x.insert("ams81".into(), json!(fold.get(i).cloned().unwrap_or_default()));
            }
            if let Some(tp) = current_in(i) {
                let st = lock(&tp.st);
                d.on = st.status == "running";
                d.reads = vec![tp.reference.clone()];
                d.writes = [st.out.as_ref().map(|p| p.flow.flow_id.clone()), st.fold_out.as_ref().map(|p| p.flow.flow_id.clone())]
                    .into_iter()
                    .flatten()
                    .collect();
                x.insert("source_kind".into(), json!(tp.kind));
                x.insert("source_label".into(), json!(tp.label));
                x.insert("status".into(), json!(st.status));
                x.insert("channels".into(), json!(st.channels));
                x.insert("sample_rate".into(), json!(st.sample_rate));
                if let Some(g) = &st.group {
                    x.insert("group".into(), json!(g));
                    x.insert("port".into(), json!(st.port));
                    x.insert("group_port".into(), json!(st.port.map(|p| format!("{g}:{p}")).unwrap_or_else(|| g.clone())));
                }
                x.insert("sap".into(), json!(st.sap));
            }
            d.extra = Value::Object(x);
            d
        })
        .collect()
}

/// Stops each receiver (not the test point). Gives true when one was running. Why: the receivers service.
pub fn stop_receivers() -> bool {
    (1..SLOTS.len()).fold(false, |any, i| stop_in(i) || any)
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
    let mut v = status_in(TEST_POINT);
    if let Some(o) = v.as_object_mut() {
        o.remove("flow_id");
    }
    v
}

/// Gives the ring snapshot of the test point. Why: the MXL engine serves it with its flows.
pub fn ring_snapshot(bins: usize) -> Option<Value> {
    ring_snapshot_in(TEST_POINT, bins)
}

/// Gives the new ring audio of the test point since the cursor `since`. At most the newest `max_frames` frames.
///
/// Why: the /pcm route plays the test point. The cursor is a ring position. A cursor below 0 starts now and gives
/// no frames. This is the same as the /pcm route in ward-beck-audio-tab.py.
pub fn pcm_since(since: i64, max_frames: usize) -> Option<PcmChunk> {
    pcm_since_in(TEST_POINT, since, max_frames)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mxl_reader::*;
    use std::time::Instant;
    use wbs_plugin::services::{FlowInfo, Mxl};

    #[test]
    fn manual_streams() {
        let m = manual_stream("239.1.44.167:5004/8ch/L24/48000/0.125").unwrap();
        assert_eq!((m["multicast_ip"].as_str(), m["port"].as_i64(), m["channels"].as_i64()), (Some("239.1.44.167"), Some(5004), Some(8)));
        assert_eq!(m["ptime"].as_f64(), Some(0.125));
        assert_eq!(manual_stream("239.3.44.167:5004").unwrap()["channels"].as_i64(), Some(2));
        assert!(manual_stream("Desk preMO").is_none());
    }

    /// Gives `ch` channels of a sine of `n` frames at the amplitude `amp`. Why: the ring tests need audio.
    fn tone(n: usize, amp: f32, ch: usize) -> Vec<Vec<f32>> {
        (0..ch).map(|c| (0..n).map(|i| amp * ((i as f32 * 0.05 + c as f32).sin())).collect()).collect()
    }

    #[test]
    fn ring_geometry() {
        let r = TapRing::new(2, 1024, 48000, 0.0);
        assert_eq!(r.length, 10240);
        assert_eq!(r.nb, 720);
        let r = TapRing::new(8, 48, 48000, RING_SECONDS);
        assert_eq!(r.length, 480000);
        let r = TapRing::new(1, 32, 48000, 0.0);
        assert_eq!(r.nb, 320);
    }

    #[test]
    fn ring_write_wraps_and_meters() {
        let mut r = TapRing::new(2, 1024, 48000, 0.0);
        for _ in 0..12 {
            r.write(&tone(1024, 0.5, 2));
        }
        assert_eq!(r.packets, 12);
        assert_eq!(r.head, (12 * 1024) % 10240);
        assert!(r.peak[0] > 0.49 && r.peak[0] <= 0.5);
        let snap = r.snapshot(60);
        assert_eq!(snap.len(), 2);
        assert_eq!(snap[0]["min"].as_array().unwrap().len(), 60);
        assert!(snap[0]["peak_db"].as_f64().unwrap() < -6.0);
        let keys: Vec<&String> = snap[0].as_object().unwrap().keys().collect();
        assert_eq!(keys, vec!["min", "max", "peak_db", "rms_db"]);
        // A write longer than the ring keeps the newest `length` frames.
        let mut big = vec![vec![0.0f32; 20000]; 2];
        big[0][19999] = 0.25;
        r.write(&big);
        assert_eq!(r.data[0][(r.head + r.length - 1) % r.length], 0.25);
    }

    #[test]
    fn pcm_since_semantics() {
        let mut r = TapRing::new(1, 100, 48000, 0.0); // 1000 frames.
        let p: Vec<f32> = (0..300).map(|i| i as f32).collect();
        r.write(&[p]);
        let c = r.pcm_since(-1, 9600).unwrap();
        assert_eq!((c.cursor, c.frames, c.payload.len()), (300, 0, 0));
        let c = r.pcm_since(100, 9600).unwrap();
        assert_eq!((c.cursor, c.frames, c.payload.len()), (300, 200, 800));
        assert_eq!(f32::from_le_bytes(c.payload[0..4].try_into().unwrap()), 100.0);
        let c = r.pcm_since(0, 50).unwrap(); // The reader is too far behind: it gets the newest window.
        assert_eq!(c.frames, 50);
        assert_eq!(f32::from_le_bytes(c.payload[0..4].try_into().unwrap()), 250.0);
        // The window wraps at the end of the ring.
        let p: Vec<f32> = (0..800).map(|i| 1000.0 + i as f32).collect();
        r.write(&[p]);
        let c = r.pcm_since(900, 9600).unwrap();
        assert_eq!((c.cursor, c.frames), (100, 200));
        assert_eq!(f32::from_le_bytes(c.payload[0..4].try_into().unwrap()), 1600.0);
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
        let mut pkt = vec![0x80, 96, 0x00, 0x05, 0, 0, 0, 0, 0, 0, 0, 0];
        // 2 frames x 2 ch L24: +half, -half, 0, max.
        pkt.extend_from_slice(&[0x40, 0, 0, 0xC0, 0, 0, 0, 0, 0, 0x7F, 0xFF, 0xFF]);
        let (pl, seq) = rtp_payload(&pkt).unwrap();
        assert_eq!(seq, 5);
        let p = decode_pcm(pl, 3, 2, 1.0 / 2147483648.0);
        assert_eq!(p[0], vec![0.5, 0.0]);
        assert_eq!(p[1][0], -0.5);
        assert!(p[1][1] > 0.9999);
        // Padding and an extension.
        let mut x = vec![0x80 | 0x20 | 0x10, 96, 0, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0xBE, 0xDE, 0, 1, 1, 2, 3, 4];
        x.extend_from_slice(&[0x12, 0x34, 0, 0, 2]);
        let (pl, _) = rtp_payload(&x).unwrap();
        assert_eq!(pl, &[0x12, 0x34, 0]);
        let p = decode_pcm(&[0x80, 0x00], 2, 1, 1.0 / 32768.0);
        assert_eq!(p[0], vec![-1.0]);
        assert!(rtp_payload(&[0u8; 12]).is_none());
    }

    #[test]
    fn diagnosis_texts() {
        let (h, f) = diagnosis("239.1.44.158", 5004, "enp5s0f0", 10.0, 1010.0, true);
        assert_eq!(h, "239.1.44.158:5004 is blocked by the UFW firewall");
        assert_eq!(
            f["why"],
            "enp5s0f0 is receiving 1010 multicast frames/s since the join (was 10/s), so the stream reaches this machine, \
             but UFW (incoming policy DROP) discards it before the socket. Opening it needs your password, so run one of these in a terminal."
        );
        assert_eq!(f["options"][0]["command"], "sudo iptables -I INPUT -i enp5s0f0 -p udp -d 239.0.0.0/8 --dport 5004 -j ACCEPT");
        assert_eq!(f["options"][1]["command"], "sudo ufw allow in on enp5s0f0 proto udp to 239.0.0.0/8 port 5004");
        let (h, f) = diagnosis("239.1.44.158", 5004, "eth0", 0.0, 500.0, false);
        assert_eq!(h, "239.1.44.158:5004 reaches eth0 but not the socket");
        assert_eq!(f["title"], "Check the host firewall");
        let (h, f) = diagnosis("239.1.44.158", 5004, "", -1.0, -1.0, false);
        assert_eq!(h, "no RTP for 239.1.44.158:5004 on any interface: the sender may be stopped, or the switch is not forwarding this group (IGMP)");
        assert!(f.is_null());
    }

    #[test]
    fn pipewire_resolution() {
        let objs = json!([
            {"id": 50, "type": "PipeWire:Interface:Node", "info": {"props": {"media.class": "Audio/Sink", "node.name": "wbs_meter_tap", "audio.channels": 2}}},
            {"id": 60, "type": "PipeWire:Interface:Node", "info": {"props": {"media.class": "Stream/Input/Audio", "node.name": "parec"}}},
            {"id": 61, "type": "PipeWire:Interface:Port", "info": {"props": {"node.id": 60}}},
            {"id": 70, "type": "PipeWire:Interface:Link", "info": {"input-node-id": 60, "output-node-id": 50}},
            {"id": 80, "type": "PipeWire:Interface:Node", "info": {"props": {"media.class": "Audio/Source", "node.name": "alsa_input.x", "alsa.card": 1, "audio.channels": 4}}},
            {"id": 81, "type": "PipeWire:Interface:Node", "info": {"props": {"media.class": "Stream/Output/Audio", "node.name": "n", "object.serial": 1234, "application.name": "Firefox"}}}
        ]);
        let objs = objs.as_array().unwrap().clone();
        let ((a, d, c), _) = resolve_pipewire_in("pw", "61", objs.clone()).unwrap();
        assert_eq!(a, vec!["--device=wbs_meter_tap.monitor"]);
        assert_eq!(d, "wbs_meter_tap (sink monitor) -> parec");
        assert_eq!(c, 2);
        let ((a, d, c), _) = resolve_pipewire_in("hw", "card1", objs.clone()).unwrap();
        assert_eq!((a[0].as_str(), d.as_str(), c), ("--device=alsa_input.x", "alsa_input.x (source)", 4));
        let ((a, d, _), _) = resolve_pipewire_in("pw", "81", objs.clone()).unwrap();
        assert_eq!((a[0].as_str(), d.as_str()), ("--monitor-stream=1234", "Firefox (playback stream)"));
        let e = resolve_pipewire_in("pw", "999", objs.clone()).unwrap_err();
        assert_eq!(format!("{}: {}", e.class, e.msg), "LookupError: PipeWire object 999 is gone");
        // A pw-dump that never answered is not "gone".
        let e = resolve_pipewire_in("pw", "61", Vec::new()).unwrap_err();
        assert!(e.msg.contains("did not answer"), "{}", e.msg);
        let e = resolve_pipewire_in("pw", "abc", objs.clone()).unwrap_err();
        assert_eq!(e.msg, "not a PipeWire object id: abc");
        let e = resolve_pipewire_in("hw", "card7", objs.clone()).unwrap_err();
        assert_eq!(e.msg, "ALSA card 7 has no PipeWire node (profile off or card busy)");
        let e = resolve_pipewire_in("pw", "70", objs).unwrap_err();
        assert_eq!(e.msg, "PipeWire object 70 carries no tappable audio");
    }

    #[test]
    fn info_contract_and_unknown_kind() {
        let tp = TestPoint::new(TEST_POINT, "nmos", "x", "");
        tp.start();
        std::thread::sleep(Duration::from_millis(50));
        let i = tp.info();
        let keys: Vec<&String> = i.as_object().unwrap().keys().collect();
        assert_eq!(
            keys,
            vec![
                "kind", "ref", "label", "source", "status", "error", "hint", "fix", "sample_rate", "channel_count",
                "packet_frames", "packet_ms", "ring_frames", "ring_ms", "packets", "lost_packets"
            ]
        );
        assert_eq!(i["status"], "error");
        assert_eq!(i["error"], "'nmos' points cannot be metered");
        assert_eq!(i["label"], "x");
        assert!(i["packet_ms"].is_null() && i["ring_ms"].is_null());
        tp.stop();
    }

    #[test]
    fn receivers_are_their_own_flows() {
        assert_eq!(slot_named("network"), Some(1));
        assert_eq!(slot_named("moip"), Some(2));
        assert_eq!(slot_of_flow("wbs-moip-rx"), Some(2));
        // The eight receivers of the RX-8. Each has its own AMS-81 fold-down.
        assert_eq!((slot_named("rx1"), slot_named("rx8"), slot_named("rx16")), (Some(3), Some(10), Some(18)));
        assert_eq!(slot_of_fold("wbs-rx8-ams81"), Some(10));
        let tp = TestPoint::new(1, "aoip", "studio", "");
        lock(&tp.st).ring = Some(TapRing::new(2, 48, 48000, 0.0));
        let d = tp.ring_snapshot(60).unwrap();
        assert_eq!(d["flow_id"], "wbs-network-rx");
        assert_eq!(d["kind"], "receiver");
        assert_eq!(d["slot"], "network");
        assert_eq!(d["label"], "NETWORK RX \u{b7} studio");
        let r = receivers_status();
        assert_eq!(r["moip"]["flow_id"], "wbs-moip-rx");
        assert_eq!(r["network"]["active"], false);
    }

    #[test]
    fn cinema_goes_around_the_rx_lines() {
        assert!(around_rx("mxl", "wbs-cinema-out").unwrap_err().contains("around the RX lines"));
        assert!(around_rx("mxl", "wbs-rack-m466-1").is_ok());
        assert!(around_rx("aoip", "wbs-cinema-out").is_ok(), "only the MXL flow id is known here");
    }

    #[test]
    fn receivers_fold_to_ams81() {
        assert_eq!(slot_of_fold("wbs-network-ams81"), Some(1));
        assert_eq!(slot_of_fold("wbs-moip-ams81"), Some(2));
        assert_eq!(slot_of_fold(""), None);
        assert_eq!(slot_of_flow("wbs-moip-ams81"), None);
        let eight: Vec<Vec<f32>> = (0..8).map(|c| vec![(c + 1) as f32 / 10.0; 48]).collect();
        // The test point has no fold-down.
        let t0 = TestPoint::new(TEST_POINT, "pw", "1", "");
        {
            let mut s = lock(&t0.st);
            s.ring = Some(TapRing::new(8, 48, 48000, 0.0));
            s.write_planar(TEST_POINT, &eight);
            assert!(s.fold.is_none() && s.ring.as_ref().unwrap().packets == 1);
        }
        // A receiver folds each packet into a stereo ring at the same packet size and rate.
        let t = TestPoint::new(1, "aoip", "studio", "");
        let want = ams81::settings()[1].loop_out(&eight);
        {
            let mut s = lock(&t.st);
            s.channels = 8;
            s.write_planar(1, &eight); // No ring yet: nothing happens.
            assert!(s.fold.is_none());
            s.ring = Some(TapRing::new(8, 48, 48000, RING_SECONDS));
            s.write_planar(1, &eight);
            let f = s.fold.as_ref().unwrap();
            assert_eq!((f.channels, f.packet_frames, f.sample_rate, f.packets), (6, 48, 48000, 1), "the loop out is 5.1");
            assert_eq!(f.length, s.ring.as_ref().unwrap().length);
            assert_eq!((f.data[0][0], f.data[1][47]), (want[0][0], want[1][47]));
            // A new packet size makes the fold ring again.
            s.ring = Some(TapRing::new(8, 96, 48000, RING_SECONDS));
            s.write_planar(1, &eight);
            assert_eq!((s.fold.as_ref().unwrap().packet_frames, s.fold.as_ref().unwrap().packets), (96, 1));
        }
        let d = t.fold_snapshot(60).unwrap();
        assert_eq!(d["flow_id"], "wbs-network-ams81");
        assert_eq!(d["channel_count"], 6);
        assert_eq!(d["channels"].as_array().unwrap().len(), 6);
        let sel = ams81::settings()[1].select_name();
        assert_eq!(d["label"], format!("NETWORK RX \u{b7} AMS-81 {sel} \u{b7} studio"));
        assert_eq!(t.ring_snapshot(60).unwrap()["channel_count"], 8);
        // The status and the fold-down API.
        let r = receivers_status();
        assert_eq!(r["network"]["fold_flow_id"], "wbs-network-ams81");
        assert_eq!(r["moip"]["ams81"], json!(ams81::settings()[2].select_name()));
        assert!(status().get("fold_flow_id").is_none());
        let a = ams81_status();
        assert_eq!(a["moip"]["flow_id"], "wbs-moip-ams81");
        assert_eq!(a["network"]["presets"]["D"]["R"].as_array().unwrap().len(), 8);
        assert!(a.get("testpoint").is_none());
    }

    #[test]
    fn ring_snapshot_contract() {
        let tp = TestPoint::new(TEST_POINT, "pw", "111", "lbl");
        {
            let mut s = lock(&tp.st);
            s.packet_frames = 1024;
            let mut r = TapRing::new(2, 1024, 48000, 0.0);
            for _ in 0..6 {
                r.write(&tone(1024, 0.0, 2));
            }
            s.ring = Some(r);
        }
        let d = tp.ring_snapshot(60).unwrap();
        let keys: Vec<&String> = d.as_object().unwrap().keys().collect();
        assert_eq!(
            keys,
            vec![
                "kind", "ref", "label", "source", "status", "error", "hint", "fix", "sample_rate", "channel_count",
                "packet_frames", "packet_ms", "ring_frames", "ring_ms", "packets", "lost_packets", "flow_id",
                "slot", "buffer_length", "write_head", "meter_head", "write_seq", "channels"
            ]
        );
        assert_eq!(d["kind"], "testpoint");
        assert_eq!(d["label"], "TEST POINT \u{b7} lbl");
        assert_eq!(d["packet_ms"], 21.333);
        assert_eq!(d["ring_ms"], 213.333);
        assert_eq!((&d["write_head"], &d["meter_head"]), (&json!(6144), &json!(5120)));
        assert_eq!(d["channels"][0]["peak_db"], -120.0);
        assert_eq!(serde_json::to_string(&d["channels"][0]["min"][0]).unwrap(), "0.0");
    }

    /// An MXL writer of another process. The tests start, stop, restart and resize it.
    ///
    /// Why: the tests of `MxlReader` need a writer that they control.
    struct FakeFlow {
        st: Mutex<FakeState>,
    }
    /// The state of the fake writer. Why: the tests change it between two polls.
    struct FakeState {
        present: bool,
        has_index: bool,
        index: u64,
        info: FlowInfo,
    }
    impl FakeFlow {
        /// Makes a writer with a ring of `l` frames and `ch` channels. Why: each test starts with one.
        fn new(l: usize, ch: usize) -> Self {
            FakeFlow { st: Mutex::new(FakeState { present: true, has_index: true, index: 1_000_000, info: Self::info(l, ch) }) }
        }
        /// Gives the flow info of a ring of `l` frames and `ch` channels. Why: a resize changes it.
        fn info(l: usize, ch: usize) -> FlowInfo {
            FlowInfo {
                flow_id: "cbc-player".into(),
                label: "CBC".into(),
                domain_id: "domain-wbs-test-signals".into(),
                channel_count: ch,
                sample_rate: 48000,
                quantum: 48,
                buffer_length: l,
            }
        }
        /// Moves the write index `n` frames. Why: the writer writes.
        fn advance(&self, n: u64) {
            lock(&self.st).index += n;
        }
    }
    impl Mxl for FakeFlow {
        fn flow_info(&self, id: &str) -> Option<FlowInfo> {
            let s = lock(&self.st);
            (s.present && id == "cbc-player").then(|| s.info.clone())
        }
        fn write_head(&self, _id: &str) -> Option<usize> {
            let s = lock(&self.st);
            s.present.then(|| (s.index % s.info.buffer_length as u64) as usize)
        }
        fn write_index(&self, _id: &str) -> Option<u64> {
            let s = lock(&self.st);
            (s.present && s.has_index).then_some(s.index)
        }
        // Each sample is its ring position. Thus a read shows where it came from.
        fn read_planar(&self, _id: &str, start: usize, count: usize) -> Vec<Vec<f32>> {
            let s = lock(&self.st);
            let l = s.info.buffer_length;
            (0..s.info.channel_count).map(|_| (0..count).map(|k| ((start + k) % l) as f32).collect()).collect()
        }
    }

    /// Gives `t` + `n` ms. Why: the tests give the reader a fixed time.
    fn ms(t: Instant, n: u64) -> Instant {
        t + Duration::from_millis(n)
    }

    #[test]
    fn mxl_reader_follows_writer_through_stop_and_restart() {
        let fake = FakeFlow::new(4800, 2);
        let t = Instant::now();
        let mut rd = MxlReader::new("cbc-player", t);
        // The first poll: the flow is found, the reader runs, and it reads no old audio.
        let s = rd.poll(&fake, t);
        assert_eq!(s.flow.as_ref().unwrap().buffer_length, 4800);
        assert_eq!(s.status, Some(("running".into(), None)));
        assert!(s.audio.is_none());
        let w0 = (1_000_000 % 4800) as f32;
        // The writer moves: the reader reads exactly the new frames.
        fake.advance(480);
        let s = rd.poll(&fake, ms(t, 10));
        let a = s.audio.unwrap();
        assert_eq!((a.len(), a[0].len(), a[0][0]), (2, 480, w0));
        assert!(s.status.is_none() && s.flow.is_none() && s.lost == 0);

        // The flow folder is removed: the reader waits, says it one time, and keeps the id.
        lock(&fake.st).present = false;
        let s = rd.poll(&fake, ms(t, 20));
        assert_eq!(s.status, Some(("waiting".into(), Some(MXL_GONE.into()))));
        assert!(rd.poll(&fake, ms(t, 70)).status.is_none());
        assert_eq!(rd.id, "cbc-player");

        // The flow comes back with a new ring (length, channels) and a new absolute index.
        {
            let mut f = lock(&fake.st);
            f.present = true;
            f.index = 100;
            f.info = FakeFlow::info(9600, 4);
        }
        let s = rd.poll(&fake, ms(t, 120));
        let f = s.flow.unwrap();
        assert_eq!((f.buffer_length, f.channel_count), (9600, 4));
        assert_eq!(s.status, Some(("running".into(), None)));
        assert!(s.audio.is_none());
        fake.advance(48);
        let a = rd.poll(&fake, ms(t, 121)).audio.unwrap();
        assert_eq!((a.len(), a[0].len(), a[0][0]), (4, 48, 100.0));

        // The head stops: no change before 1 s, then "writer stopped".
        assert!(rd.poll(&fake, ms(t, 700)).status.is_none());
        let s = rd.poll(&fake, ms(t, 1300));
        assert_eq!(s.status, Some(("waiting".into(), Some(MXL_STOPPED.into()))));
        assert_eq!(rd.stalls, 2);
        // The head moves again: the reader runs from the new head, then reads audio as usual.
        fake.advance(48);
        let s = rd.poll(&fake, ms(t, 1400));
        assert_eq!(s.status, Some(("running".into(), None)));
        assert!(s.audio.is_none());
        fake.advance(48);
        assert_eq!(rd.poll(&fake, ms(t, 1401)).audio.unwrap()[0].len(), 48);

        // A restart in place (the index goes back to 7): the reader starts at the head, reads no old ring and counts no loss.
        lock(&fake.st).index = 7;
        let s = rd.poll(&fake, ms(t, 1402));
        assert!(s.audio.is_none() && s.lost == 0 && s.status.is_none());
        assert_eq!(rd.restarts, 1);
        fake.advance(48);
        let a = rd.poll(&fake, ms(t, 1403)).audio.unwrap();
        assert_eq!((a[0].len(), a[0][0]), (48, 7.0));
    }

    #[test]
    fn mxl_reader_overrun_and_unindexed_jump() {
        let fake = FakeFlow::new(4800, 2);
        let t = Instant::now();
        let mut rd = MxlReader::new("cbc-player", t);
        rd.poll(&fake, t);
        // The reader was away 200 ms while the writer wrote 9600 frames into a ring of 4800:
        // an overrun of (9600 - 4800) / 48 packets. Then the reader continues from the head.
        fake.advance(9600);
        let s = rd.poll(&fake, ms(t, 200));
        assert!(s.audio.is_none());
        assert_eq!((s.lost, rd.restarts), (100, 0));
        fake.advance(48);
        assert_eq!(rd.poll(&fake, ms(t, 201)).audio.unwrap()[0].len(), 48);
        // A writer with no absolute index: a head much further than the time allows is a restart.
        lock(&fake.st).has_index = false;
        fake.advance(48);
        assert_eq!(rd.poll(&fake, ms(t, 202)).audio.unwrap()[0].len(), 48);
        fake.advance(3000);
        let s = rd.poll(&fake, ms(t, 203));
        assert!(s.audio.is_none() && s.lost == 0);
        assert_eq!(rd.restarts, 1);
        fake.advance(48);
        assert_eq!(rd.poll(&fake, ms(t, 204)).audio.unwrap()[0].len(), 48);
    }

    #[test]
    fn mxl_step_into_slot() {
        let tp = TestPoint::new(1, "mxl", "cbc-player", "");
        let fake = FakeFlow::new(4800, 2);
        let t = Instant::now();
        let mut rd = MxlReader::new("cbc-player", t);
        tp.apply_mxl(&rd.poll(&fake, t));
        fake.advance(480);
        tp.apply_mxl(&rd.poll(&fake, ms(t, 10)));
        let i = tp.info();
        assert_eq!((i["status"].as_str(), i["packets"].as_u64(), i["channel_count"].as_u64()), (Some("running"), Some(1), Some(2)));
        lock(&fake.st).present = false;
        tp.apply_mxl(&rd.poll(&fake, ms(t, 20)));
        let i = tp.info();
        assert_eq!((i["status"].as_str(), i["hint"].as_str()), (Some("waiting"), Some(MXL_GONE)));
        // The flow comes back with 4 channels: the ring follows, and the fold ring is made again from it.
        {
            let mut f = lock(&fake.st);
            f.present = true;
            f.info = FakeFlow::info(4800, 4);
        }
        tp.apply_mxl(&rd.poll(&fake, ms(t, 70)));
        fake.advance(48);
        tp.apply_mxl(&rd.poll(&fake, ms(t, 71)));
        let i = tp.info();
        assert_eq!((i["status"].as_str(), i["channel_count"].as_u64(), i["packets"].as_u64()), (Some("running"), Some(4), Some(1)));
        assert!(i["hint"].is_null());
        assert_eq!(lock(&tp.st).fold.as_ref().unwrap().packets, 1);
    }

    /// Tests a live PipeWire point: TP_PW_REF=<object id>. Run it with --ignored --nocapture (it needs the system).
    #[test]
    #[ignore]
    fn live_pw_point() {
        let r = std::env::var("TP_PW_REF").unwrap_or_else(|_| "111".into());
        let i = set_point("pw", &r, "");
        println!("{i}");
        std::thread::sleep(Duration::from_secs(2));
        let st = status();
        println!("{st}");
        let snap = ring_snapshot(60).unwrap();
        println!("write_head={} packets={}", snap["write_head"], snap["write_seq"]);
        let c = pcm_since(0, 9600).unwrap();
        println!("pcm frames={} bytes={}", c.frames, c.payload.len());
        assert!(stop_point());
        assert_eq!(st["point"]["status"], "running");
    }

    /// Tests a live AES67 point: TP_AOIP_REF=<session name / id / device IP>. It waits for SAP.
    #[test]
    #[ignore]
    fn live_aoip_point() {
        let r = std::env::var("TP_AOIP_REF").unwrap_or_else(|_| "Desk preMO".into());
        wbs_plugin::services::aoip().ensure_started();
        set_point("aoip", &r, "");
        for _ in 0..50 {
            std::thread::sleep(Duration::from_secs(1));
            let st = status();
            if st["point"]["status"] == "running" && st["point"]["packets"].as_u64().unwrap_or(0) > 100 {
                break;
            }
        }
        let st = status();
        println!("{st}");
        let snap = ring_snapshot(60).unwrap();
        println!("peak_db ch0={} write_head={}", snap["channels"][0]["peak_db"], snap["write_head"]);
        stop_point();
    }
}
