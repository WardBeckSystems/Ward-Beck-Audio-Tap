// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! One slot's receiver (`TestPoint`): its state, its thread, its MXL (Media eXchange Layer) source and its views.
//!
//! Why a separate file: the receiver of a slot is one job: it owns the state that its thread writes and the API (Application Programming Interface)
//! reads. The sources are in their own files: pipewire.rs (hardware, PipeWire), rtp.rs (aoip, GStreamer) and mxl_reader.rs (mxl).
//! lib.rs makes, starts, stops and reads the points.

use crate::mxl_reader::{MxlReader, MxlStep};
use crate::publish::Published;
use crate::sender_rate::SenderRate;
use crate::{ams81, lock, PointError, TapRing, RING_SECONDS, SLOTS, TEST_POINT};
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use wbs_common::now_seconds;

/// The live state of one point: its source, status, ring and flows.
///
/// Why: the point's thread writes this state and the API reads it, through the mutex of the point.
pub(crate) struct TestPointState {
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
    /// The rate of the sender, from the RTP (Real-time Transport Protocol) time stamps of the packets that rtp.rs reads.
    pub(crate) sender_rate: SenderRate,
    /// aoip: the multicast group that the point receives.
    pub(crate) group: Option<String>,
    /// aoip: the UDP (User Datagram Protocol) port of the group.
    pub(crate) port: Option<u16>,
    /// aoip: the session name of the SDP (Session Description Protocol) (s=), as announced.
    pub(crate) sap: Option<String>,
    /// Receivers: the MXL flow in shared memory that holds what they receive (wbs-rxN). The router and each other
    /// reader take it from there (found by the Self-Test, 2026-12-11: "wbs-rx1 not found").
    pub(crate) out: Option<Published>,
    /// Receivers: the MXL flow of the fold-down (wbs-rxN-ams81).
    pub(crate) fold_out: Option<Published>,
}

impl TestPointState {
    /// Writes one packet into the ring. A receiver also writes the packet into its flow, and folds it (AMS-81)
    /// into its `fold` ring and flow, at the packet size and rate of the ring.
    ///
    /// Why: each source thread gives its packets to this one function, so that each source gets the same inserts,
    /// meters, flows and fold-down.
    pub(crate) fn write_planar(&mut self, slot: usize, planar: &[Vec<f32>]) {
        let Some(ring) = self.ring.as_mut() else { return };
        // The module inserts (M466 …) are at the input of the receiver. All that follows hears them.
        let inserts = wbs_plugin::services::inserts();
        let processed;
        let planar = if slot != TEST_POINT && inserts.active(SLOTS[slot].name) {
            let mut copy = planar.to_vec();
            inserts.process(SLOTS[slot].name, ring.sample_rate, &mut copy);
            processed = copy;
            &processed[..]
        } else {
            planar
        };
        ring.write(planar);
        if slot != TEST_POINT {
            let rate = ring.sample_rate;
            Published::write(&mut self.out, SLOTS[slot].flow_id, SLOTS[slot].title, rate, planar);
        }
        if SLOTS[slot].fold_flow_id.is_empty() {
            return;
        }
        let (packet_frames, sample_rate) = (ring.packet_frames, ring.sample_rate);
        if !self.fold.as_ref().is_some_and(|fold| fold.packet_frames == packet_frames && fold.sample_rate == sample_rate) {
            self.fold = Some(TapRing::new(ams81::LOOP_CHANNELS, packet_frames, sample_rate, RING_SECONDS));
        }
        let loop_output = ams81::settings()[slot].loop_out(planar);
        if let Some(fold) = self.fold.as_mut() {
            fold.write(&loop_output);
        }
        let fold_label = format!("{} AMS-81", SLOTS[slot].title);
        Published::write(&mut self.fold_out, SLOTS[slot].fold_flow_id, &fold_label, sample_rate, &loop_output);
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
    pub(crate) state: Mutex<TestPointState>,
    pub(crate) stop: AtomicBool,
    /// It was on before a restart. Why: its source can come later than the Tap, so it waits without end.
    pub(crate) restored: AtomicBool,
    /// The process id of parec or of the GStreamer pipeline. `stop` sends SIGTERM to it.
    pub(crate) child_process_id: Mutex<Option<u32>>,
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
            state: Mutex::new(TestPointState {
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
                sender_rate: SenderRate::default(),
                group: None,
                port: None,
                sap: None,
                out: None,
                fold_out: None,
            }),
            stop: AtomicBool::new(false),
            restored: AtomicBool::new(false),
            child_process_id: Mutex::new(None),
            thread: Mutex::new(None),
            started: now_seconds(),
        })
    }

    // Lifecycle.

    /// Starts the thread of the point. Why: the source reads block, so each point has its own thread.
    pub(crate) fn start(self: &Shared) {
        let me = self.clone();
        let handle = std::thread::Builder::new().name(format!("{}-{}", SLOTS[self.slot].name, self.kind)).spawn(move || me.run());
        if let Ok(started) = handle {
            *lock(&self.thread) = Some(started);
        }
    }

    /// Stops the thread and its child process. Waits for the thread up to 1.5 s. Removes the flows of the point.
    ///
    /// Why: `stop_in` must free the socket, the process and the MXL flows before a new source starts.
    pub(crate) fn stop(&self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(process_id) = *lock(&self.child_process_id) {
            wbs_sys::kill(process_id, wbs_sys::SIGTERM);
        }
        let handle = lock(&self.thread).take();
        if let Some(running) = handle {
            let end = Instant::now() + Duration::from_millis(1500);
            while !running.is_finished() && Instant::now() < end {
                std::thread::sleep(Duration::from_millis(10));
            }
            if running.is_finished() {
                let _ = running.join();
            }
        }
        // The flows of the point leave shared memory with it.
        let mut state = lock(&self.state);
        state.out = None;
        state.fold_out = None;
    }

    /// Gives true after `stop`. Why: each read loop ends when this is true.
    pub(crate) fn stopped(&self) -> bool {
        self.stop.load(Ordering::Relaxed)
    }

    /// Sets the status to "error" with a message and a hint. Why: the face shows why a point does not run.
    pub(crate) fn fail(&self, message: String, hint: Option<String>) {
        let mut state = lock(&self.state);
        state.status = "error".into();
        state.error = Some(message);
        state.hint = hint;
    }

    /// Runs the source of the point's kind until it stops. Puts an error into the state.
    ///
    /// Why: the thread body. One kind is one source function: hw/pw, mxl, aoip/gst.
    fn run(self: Arc<Self>) {
        let result = match self.kind.as_str() {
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
        if let Err(error) = result {
            self.fail(error.message, None);
        }
    }

    // MXL.

    /// Reads the MXL flow `reference` until the point stops.
    ///
    /// Why: an mxl point meters and receives a flow of the pool. The flow must be there at the start, unless the point
    /// is restored after a restart: the reader then waits for it.
    fn run_mxl(&self) -> Result<(), PointError> {
        let mxl = wbs_plugin::services::mxl();
        match mxl.flow_information(&self.reference) {
            None if self.restored.load(Ordering::Relaxed) => {}
            None => return Err(PointError::new(format!("MXL flow {} is not in any MXL domain", self.reference))),
            Some(flow) if flow.buffer_length == 0 || flow.sample_rate == 0 => {
                return Err(PointError::new("the MXL flow has a ring of no length"));
            }
            Some(_) => {}
        }
        let mut reader = MxlReader::new(&self.reference, Instant::now());
        while !self.stopped() {
            let step = reader.poll(mxl, Instant::now());
            self.apply_mxl(&step);
            std::thread::sleep(reader.interval());
        }
        Ok(())
    }

    /// Puts the result of one MXL poll into the slot: the geometry, the status, the audio and the lost packets.
    ///
    /// Why: the reader does not change the slot. This function is the one place that does.
    pub(crate) fn apply_mxl(&self, step: &MxlStep) {
        if step.flow.is_none() && step.status.is_none() && step.audio.is_none() && step.lost == 0 {
            return;
        }
        let mut state = lock(&self.state);
        if let Some(flow) = &step.flow {
            state.sample_rate = flow.sample_rate;
            state.channels = flow.channel_count;
            state.packet_frames = flow.quantum;
            state.source = format!("{} \u{b7} {} (shared memory)", flow.flow_id, flow.domain_id);
            let same = state.ring.as_ref().is_some_and(|ring| {
                (ring.channels, ring.packet_frames, ring.sample_rate) == (flow.channel_count, flow.quantum, flow.sample_rate)
            });
            if !same {
                state.ring = Some(TapRing::new(flow.channel_count, flow.quantum, flow.sample_rate, RING_SECONDS));
                state.fold = None;
            }
        }
        if let Some((status, hint)) = &step.status {
            state.status = status.clone();
            state.hint = hint.clone();
            state.error = None;
        }
        state.lost += step.lost;
        if let Some(planar) = &step.audio {
            state.write_planar(self.slot, planar);
        }
    }

    // Views.

    /// Gives the information of the point (see `information_locked`). Why: the replies of the API.
    pub(crate) fn information(&self) -> Value {
        let state = lock(&self.state);
        self.information_locked(&state)
    }

    /// Gives the information of the point from a locked state: kind, reference (the reference), label, source, status, format, ring, packets.
    ///
    /// Why: the status and the snapshot replies share these keys. The keys are a contract with the XTM (Ward-Beck XTM console).
    fn information_locked(&self, state: &TestPointState) -> Value {
        let sample_rate = state.sample_rate as f64;
        let mut map = Map::new();
        map.insert("kind".into(), json!(self.kind));
        map.insert("ref".into(), json!(self.reference));
        map.insert("label".into(), json!(self.label));
        map.insert("source".into(), json!(state.source));
        map.insert("status".into(), json!(state.status));
        map.insert("error".into(), json!(state.error));
        map.insert("hint".into(), json!(state.hint));
        map.insert("fix".into(), state.fix.clone());
        map.insert("sample_rate".into(), json!(state.sample_rate));
        map.insert("channel_count".into(), json!(state.channels));
        map.insert("packet_frames".into(), json!(state.packet_frames));
        map.insert(
            "packet_ms".into(),
            if state.packet_frames != 0 { json!(wbs_values::round_to_places(1000.0 * state.packet_frames as f64 / sample_rate, 3)) } else { Value::Null },
        );
        map.insert("ring_frames".into(), json!(state.ring.as_ref().map(|ring| ring.length).unwrap_or(0)));
        map.insert(
            "ring_ms".into(),
            state.ring.as_ref().map(|ring| json!(wbs_values::round_to_places(1000.0 * ring.length as f64 / sample_rate, 3))).unwrap_or(Value::Null),
        );
        map.insert("packets".into(), json!(state.ring.as_ref().map(|ring| ring.packets).unwrap_or(0)));
        map.insert("lost_packets".into(), json!(state.lost));
        // How fast the sender's sample clock runs against the clock of this computer. Null for 2 minutes, for a
        // stream that stopped, and for a source with no RTP time stamps to read (XTM.WBSps.ca#280).
        map.insert("sender_drift_parts_per_million".into(), json!(state.sender_rate.parts_per_million(wbs_common::current_tai_nanoseconds())));
        Value::Object(map)
    }

    /// Gives the snapshot of the ring. Why: `ring_snapshot_in`.
    pub(crate) fn ring_snapshot(&self, bins: usize) -> Option<Value> {
        self.snapshot_of(bins, false)
    }

    /// Gives the snapshot of the AMS-81 fold-down ring, as its own flow. Why: `fold_snapshot_in`.
    pub(crate) fn fold_snapshot(&self, bins: usize) -> Option<Value> {
        self.snapshot_of(bins, true)
    }

    /// Gives the information of the point with the waveform and the meters of the ring or of the fold-down.
    ///
    /// Why: the MXL engine shows each ring as a flow, with its flow id, label, head and channels.
    fn snapshot_of(&self, bins: usize, fold: bool) -> Option<Value> {
        let select = if fold { ams81::settings().get(self.slot)?.select_name() } else { String::new() };
        let state = lock(&self.state);
        let ring = if fold { state.fold.as_ref()? } else { state.ring.as_ref()? };
        let channels = ring.snapshot(bins);
        let head = ring.head as i64;
        let mut map = match self.information_locked(&state) {
            Value::Object(object) => object,
            _ => Map::new(),
        };
        let slot = &SLOTS[self.slot];
        if fold {
            map.insert("channel_count".into(), json!(ring.channels));
            map.insert("flow_id".into(), json!(slot.fold_flow_id));
            map.insert("label".into(), json!(format!("{} \u{b7} AMS-81 {} \u{b7} {}", slot.title, select, self.label)));
        } else {
            map.insert("flow_id".into(), json!(slot.flow_id));
            map.insert("label".into(), json!(format!("{} \u{b7} {}", slot.title, self.label)));
        }
        map.insert("kind".into(), json!(slot.kind));
        map.insert("slot".into(), json!(slot.name));
        map.insert("buffer_length".into(), json!(ring.length));
        map.insert("write_head".into(), json!(head));
        // The meters read one packet behind the writer.
        let meter_head = if ring.length > 0 { (head - ring.packet_frames as i64).rem_euclid(ring.length as i64) } else { 0 };
        map.insert("meter_head".into(), json!(meter_head));
        map.insert("write_seq".into(), json!(ring.packets));
        map.insert("channels".into(), Value::Array(channels));
        Some(Value::Object(map))
    }
}
