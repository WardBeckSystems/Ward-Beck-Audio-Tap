// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! One slot's receiver (`TestPoint`): its state, its thread, its MXL source and its views.
//!
//! Why a separate file: the receiver of a slot is one job: it owns the state that its thread writes and the API
//! reads. The sources are in their own files: pipewire.rs (hw, pw), rtp.rs (aoip, gst) and mxl_reader.rs (mxl).
//! lib.rs makes, starts, stops and reads the points.

use crate::mxl_reader::{MxlReader, MxlStep};
use crate::publish::Published;
use crate::{ams81, lock, PyErr, TapRing, RING_SECONDS, SLOTS, TEST_POINT};
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use wbs_common::now_f64;
use wbs_pyshim::socket as py;

/// The live state of one point: its source, status, ring and flows.
///
/// Why: the point's thread writes this state and the API reads it, through the mutex of the point.
pub(crate) struct TpState {
    /// The description of the source that the point found.
    pub(crate) source: String,
    pub(crate) status: String,
    pub(crate) error: Option<String>,
    pub(crate) hint: Option<String>,
    /// {title, why, options: [{label, note, command}]}. Only the user can run the commands.
    pub(crate) fix: Value,
    pub(crate) ring: Option<TapRing>,
    /// Receivers: the AMS-81 stereo fold-down of `ring`.
    pub(crate) fold: Option<TapRing>,
    pub(crate) sample_rate: u32,
    pub(crate) channels: usize,
    pub(crate) packet_frames: usize,
    pub(crate) lost: u64,
    /// aoip: the multicast group that the point receives.
    pub(crate) group: Option<String>,
    /// aoip: the UDP port of the group.
    pub(crate) port: Option<u16>,
    /// aoip: the session name of the SDP (s=), as announced.
    pub(crate) sap: Option<String>,
    /// Receivers: the MXL flow in shared memory that holds what they receive (wbs-rxN). The router and each other
    /// reader take it from there (found by the Self-Test, 2026-12-11: "wbs-rx1 not found").
    pub(crate) out: Option<Published>,
    /// Receivers: the MXL flow of the fold-down (wbs-rxN-ams81).
    pub(crate) fold_out: Option<Published>,
}

impl TpState {
    /// Writes one packet into the ring. A receiver also writes the packet into its flow, and folds it (AMS-81)
    /// into its `fold` ring and flow, at the packet size and rate of the ring.
    ///
    /// Why: each source thread gives its packets to this one function, so that each source gets the same inserts,
    /// meters, flows and fold-down.
    pub(crate) fn write_planar(&mut self, slot: usize, planar: &[Vec<f32>]) {
        let Some(r) = self.ring.as_mut() else { return };
        // The module inserts (M466 …) are at the input of the receiver. All that follows hears them.
        let ins = wbs_plugin::services::inserts();
        let processed;
        let planar = if slot != TEST_POINT && ins.active(SLOTS[slot].name) {
            let mut p = planar.to_vec();
            ins.process(SLOTS[slot].name, r.sample_rate, &mut p);
            processed = p;
            &processed[..]
        } else {
            planar
        };
        r.write(planar);
        if slot != TEST_POINT {
            let rate = r.sample_rate;
            Published::write(&mut self.out, SLOTS[slot].flow_id, SLOTS[slot].title, rate, planar);
        }
        if SLOTS[slot].fold_flow_id.is_empty() {
            return;
        }
        let (pf, sr) = (r.packet_frames, r.sample_rate);
        if !self.fold.as_ref().is_some_and(|f| f.packet_frames == pf && f.sample_rate == sr) {
            self.fold = Some(TapRing::new(ams81::LOOP_CHANNELS, pf, sr, RING_SECONDS));
        }
        let lr = ams81::settings()[slot].loop_out(planar);
        if let Some(f) = self.fold.as_mut() {
            f.write(&lr);
        }
        let fold_label = format!("{} AMS-81", SLOTS[slot].title);
        Published::write(&mut self.fold_out, SLOTS[slot].fold_flow_id, &fold_label, sr, &lr);
    }
}

/// The receiver of one slot: what it takes (kind, reference, label), its state and its thread.
///
/// Why: the API keeps one of these for each running slot. A new source makes a new point, so that no state of the
/// old source stays.
pub(crate) struct TestPoint {
    pub(crate) slot: usize,
    pub(crate) kind: String,
    pub(crate) reference: String,
    pub(crate) label: String,
    pub(crate) st: Mutex<TpState>,
    pub(crate) stop: AtomicBool,
    /// The process id of parec or of the GStreamer pipeline. `stop` sends SIGTERM to it.
    pub(crate) child_pid: Mutex<Option<u32>>,
    thread: Mutex<Option<JoinHandle<()>>>,
    #[allow(dead_code)]
    started: f64,
}

/// A point that the API table and the point's thread share. Why: the thread holds the point while it runs.
pub(crate) type Shared = Arc<TestPoint>;

impl TestPoint {
    /// Makes a point that is not started. An empty label gives the reference. Why: `set_in` and the tests.
    pub(crate) fn new(slot: usize, kind: &str, reference: &str, label: &str) -> Shared {
        Arc::new(TestPoint {
            slot,
            kind: kind.to_string(),
            reference: reference.to_string(),
            label: if label.is_empty() { reference.to_string() } else { label.to_string() },
            st: Mutex::new(TpState {
                source: String::new(),
                status: "starting".into(),
                error: None,
                hint: None,
                fix: Value::Null,
                ring: None,
                fold: None,
                sample_rate: 48000,
                channels: 2,
                packet_frames: 0,
                lost: 0,
                group: None,
                port: None,
                sap: None,
                out: None,
                fold_out: None,
            }),
            stop: AtomicBool::new(false),
            child_pid: Mutex::new(None),
            thread: Mutex::new(None),
            started: now_f64(),
        })
    }

    // Lifecycle.

    /// Starts the thread of the point. Why: the source reads block, so each point has its own thread.
    pub(crate) fn start(self: &Shared) {
        let me = self.clone();
        let h = std::thread::Builder::new().name(format!("{}-{}", SLOTS[self.slot].name, self.kind)).spawn(move || me.run());
        if let Ok(h) = h {
            *lock(&self.thread) = Some(h);
        }
    }

    /// Stops the thread and its child process. Waits for the thread up to 1.5 s. Removes the flows of the point.
    ///
    /// Why: `stop_in` must free the socket, the process and the MXL flows before a new source starts.
    pub(crate) fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(pid) = *lock(&self.child_pid) {
            wbs_sys::kill(pid, wbs_sys::SIGTERM);
        }
        let h = lock(&self.thread).take();
        if let Some(h) = h {
            let end = Instant::now() + Duration::from_millis(1500);
            while !h.is_finished() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(10));
            }
            if h.is_finished() {
                let _ = h.join();
            }
        }
        // The flows of the point leave shared memory with it.
        let mut st = lock(&self.st);
        st.out = None;
        st.fold_out = None;
    }

    /// Gives true after `stop`. Why: each read loop ends when this is true.
    pub(crate) fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Sets the status to "error" with a message and a hint. Why: the face shows why a point does not run.
    pub(crate) fn fail(&self, msg: String, hint: Option<String>) {
        let mut s = lock(&self.st);
        s.status = "error".into();
        s.error = Some(msg);
        s.hint = hint;
    }

    /// Runs the source of the point's kind until it stops. Puts an error into the state.
    ///
    /// Why: the thread body. One kind is one source function: hw/pw, mxl, aoip/gst.
    fn run(self: Arc<Self>) {
        let r = match self.kind.as_str() {
            "hw" | "pw" => self.run_pipewire(),
            "mxl" => self.run_mxl(),
            // Local only (Tap #9): no network receiver joins a group.
            "aoip" | "gst" if !wbs_common::profile::receive() => {
                self.fail(wbs_common::profile::refuse_receive().unwrap_or_default(), None);
                Ok(())
            }
            "aoip" | "gst" => self.run_rtp(),
            _ => {
                self.fail(format!("'{}' points cannot be metered", self.kind), None);
                Ok(())
            }
        };
        if let Err(e) = r {
            self.fail(format!("{}: {}", e.class, e.msg), None);
        }
    }

    // MXL.

    /// Reads the MXL flow `reference` until the point stops.
    ///
    /// Why: an mxl point meters and receives a flow of the pool. The flow must be there at the start.
    fn run_mxl(&self) -> Result<(), PyErr> {
        let mxl = wbs_plugin::services::mxl();
        let flow = mxl
            .flow_info(&self.reference)
            .ok_or_else(|| PyErr::lookup(format!("MXL flow {} is not in any MXL domain", self.reference)))?;
        if flow.buffer_length == 0 || flow.sample_rate == 0 {
            return Err(PyErr { class: "ZeroDivisionError", msg: "integer modulo by zero".into() });
        }
        let mut rd = MxlReader::new(&self.reference, Instant::now());
        while !self.stopped() {
            let st = rd.poll(mxl, Instant::now());
            self.apply_mxl(&st);
            std::thread::sleep(rd.interval());
        }
        Ok(())
    }

    /// Puts the result of one MXL poll into the slot: the geometry, the status, the audio and the lost packets.
    ///
    /// Why: the reader does not change the slot. This function is the one place that does.
    pub(crate) fn apply_mxl(&self, st: &MxlStep) {
        if st.flow.is_none() && st.status.is_none() && st.audio.is_none() && st.lost == 0 {
            return;
        }
        let mut s = lock(&self.st);
        if let Some(f) = &st.flow {
            s.sample_rate = f.sample_rate;
            s.channels = f.channel_count;
            s.packet_frames = f.quantum;
            s.source = format!("{} \u{b7} {} (shared memory)", f.flow_id, f.domain_id);
            let same = s.ring.as_ref().is_some_and(|r| {
                (r.channels, r.packet_frames, r.sample_rate) == (f.channel_count, f.quantum, f.sample_rate)
            });
            if !same {
                s.ring = Some(TapRing::new(f.channel_count, f.quantum, f.sample_rate, RING_SECONDS));
                s.fold = None;
            }
        }
        if let Some((status, hint)) = &st.status {
            s.status = status.clone();
            s.hint = hint.clone();
            s.error = None;
        }
        s.lost += st.lost;
        if let Some(planar) = &st.audio {
            s.write_planar(self.slot, planar);
        }
    }

    // Views.

    /// Gives the info of the point (see `info_locked`). Why: the replies of the API.
    pub(crate) fn info(&self) -> Value {
        let s = lock(&self.st);
        self.info_locked(&s)
    }

    /// Gives the info of the point from a locked state: kind, ref, label, source, status, format, ring, packets.
    ///
    /// Why: the status and the snapshot replies share these keys. The keys are a contract with the XTM.
    fn info_locked(&self, s: &TpState) -> Value {
        let sr = s.sample_rate as f64;
        let mut m = Map::new();
        m.insert("kind".into(), json!(self.kind));
        m.insert("ref".into(), json!(self.reference));
        m.insert("label".into(), json!(self.label));
        m.insert("source".into(), json!(s.source));
        m.insert("status".into(), json!(s.status));
        m.insert("error".into(), json!(s.error));
        m.insert("hint".into(), json!(s.hint));
        m.insert("fix".into(), s.fix.clone());
        m.insert("sample_rate".into(), json!(s.sample_rate));
        m.insert("channel_count".into(), json!(s.channels));
        m.insert("packet_frames".into(), json!(s.packet_frames));
        m.insert(
            "packet_ms".into(),
            if s.packet_frames != 0 { json!(py::round(1000.0 * s.packet_frames as f64 / sr, 3)) } else { Value::Null },
        );
        m.insert("ring_frames".into(), json!(s.ring.as_ref().map(|r| r.length).unwrap_or(0)));
        m.insert(
            "ring_ms".into(),
            s.ring.as_ref().map(|r| json!(py::round(1000.0 * r.length as f64 / sr, 3))).unwrap_or(Value::Null),
        );
        m.insert("packets".into(), json!(s.ring.as_ref().map(|r| r.packets).unwrap_or(0)));
        m.insert("lost_packets".into(), json!(s.lost));
        Value::Object(m)
    }

    /// Gives the snapshot of the ring. Why: `ring_snapshot_in`.
    pub(crate) fn ring_snapshot(&self, bins: usize) -> Option<Value> {
        self.snapshot_of(bins, false)
    }

    /// Gives the snapshot of the AMS-81 fold-down ring, as its own flow. Why: `fold_snapshot_in`.
    pub(crate) fn fold_snapshot(&self, bins: usize) -> Option<Value> {
        self.snapshot_of(bins, true)
    }

    /// Gives the info of the point with the waveform and the meters of the ring or of the fold-down.
    ///
    /// Why: the MXL engine shows each ring as a flow, with its flow id, label, head and channels.
    fn snapshot_of(&self, bins: usize, fold: bool) -> Option<Value> {
        let select = if fold { ams81::settings().get(self.slot)?.select_name() } else { String::new() };
        let s = lock(&self.st);
        let r = if fold { s.fold.as_ref()? } else { s.ring.as_ref()? };
        let chans = r.snapshot(bins);
        let head = r.head as i64;
        let mut d = match self.info_locked(&s) {
            Value::Object(m) => m,
            _ => Map::new(),
        };
        let slot = &SLOTS[self.slot];
        if fold {
            d.insert("channel_count".into(), json!(r.channels));
            d.insert("flow_id".into(), json!(slot.fold_flow_id));
            d.insert("label".into(), json!(format!("{} \u{b7} AMS-81 {} \u{b7} {}", slot.title, select, self.label)));
        } else {
            d.insert("flow_id".into(), json!(slot.flow_id));
            d.insert("label".into(), json!(format!("{} \u{b7} {}", slot.title, self.label)));
        }
        d.insert("kind".into(), json!(slot.kind));
        d.insert("slot".into(), json!(slot.name));
        d.insert("buffer_length".into(), json!(r.length));
        d.insert("write_head".into(), json!(head));
        // The meters read one packet behind the writer.
        let meter_head = if r.length > 0 { (head - r.packet_frames as i64).rem_euclid(r.length as i64) } else { 0 };
        d.insert("meter_head".into(), json!(meter_head));
        d.insert("write_seq".into(), json!(r.packets));
        d.insert("channels".into(), Value::Array(chans));
        Some(Value::Object(d))
    }
}
