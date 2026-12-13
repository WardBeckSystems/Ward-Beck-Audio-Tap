// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MXL reader of an mxl point: it follows the write head of one flow, also when its writer stops and starts
//! again.
//!
//! Why a separate file: the reader is one job (find new audio in a flow). It does not change the slot. It gives
//! an `MxlStep`, and point.rs puts the step into the slot. Thus the tests can drive the reader with a fake MXL.

use crate::RING_SECONDS;
use std::time::{Duration, Instant};
use wbs_plugin::services::{FlowInfo, Mxl};

/// The time after which a writer is "stopped" when its head does not move.
///
/// Why: a writer that stops must show "waiting" on the face, not "running" with old audio.
pub const MXL_STALL: Duration = Duration::from_secs(1);
/// The interval between two look-ups of the flow's geometry (ring length, channels, rate, grain).
///
/// Why: a writer can start again with a new geometry under the same id.
const MXL_RECHECK: Duration = Duration::from_secs(2);

/// The result of one poll of an MXL flow.
///
/// Why: the reader gives its result as data, and point.rs applies it to the slot. Thus the tests can check each
/// step.
#[derive(Default)]
pub(crate) struct MxlStep {
    /// The flow, when the reader found it (again). The slot takes its geometry.
    pub(crate) flow: Option<FlowInfo>,
    /// A new (status, hint).
    pub(crate) status: Option<(String, Option<String>)>,
    /// New frames, planar.
    pub(crate) audio: Option<Vec<Vec<f32>>>,
    /// The packets that the reader could not read because it was too far behind (overrun).
    pub(crate) lost: u64,
}

/// Reads behind the write head of one flow.
///
/// Why: the slot stays on the flow id. When the flow goes away or its head stops, the reader waits. When the
/// writer comes back, the reader finds the flow again (the ring length and the channels can change). It starts
/// at the new head, so that it does not play old audio from the ring again.
pub(crate) struct MxlReader {
    pub(crate) id: String,
    info: Option<FlowInfo>,
    live: bool,
    shown: Option<(String, Option<String>)>,
    cursor: usize,
    index: Option<u64>,
    last_move: Instant,
    last_read: Instant,
    last_check: Instant,
    pub(crate) stalls: u64,
    pub(crate) restarts: u64,
}

/// The hint while the flow is not in shared memory. Why: the face tells the user why the slot waits.
pub(crate) const MXL_GONE: &str = "writer gone: the flow left MXL shared memory; resumes when it is back";
/// The hint while the head does not move. Why: the face tells the user why the slot waits.
pub(crate) const MXL_STOPPED: &str = "writer stopped: its write head has not moved for over 1 s; resumes when it moves";

impl MxlReader {
    /// Makes a reader of the flow `id`. It finds the flow at the first poll. Why: `run_mxl` starts one per point.
    pub(crate) fn new(id: &str, now: Instant) -> Self {
        MxlReader {
            id: id.to_string(),
            info: None,
            live: false,
            shown: None,
            cursor: 0,
            index: None,
            last_move: now,
            last_read: now,
            last_check: now,
            stalls: 0,
            restarts: 0,
        }
    }

    /// Gives the poll interval: one grain while the flow is live, 50 ms while the reader waits for the writer.
    ///
    /// Why: one grain keeps the latency low. 50 ms keeps the load low while there is nothing to read.
    pub(crate) fn interval(&self) -> Duration {
        match &self.info {
            Some(f) if self.live && f.sample_rate > 0 => {
                Duration::from_secs_f64((f.quantum.max(1) as f64 / f.sample_rate as f64).clamp(0.0005, 0.05))
            }
            _ => Duration::from_millis(50),
        }
    }

    /// Puts the status into the step, but only when it changes. Why: the slot logs and shows only changes.
    fn show(&mut self, out: &mut MxlStep, status: &str, hint: Option<&str>) {
        let st = (status.to_string(), hint.map(str::to_string));
        if self.shown.as_ref() != Some(&st) {
            self.shown = Some(st.clone());
            out.status = Some(st);
        }
    }

    /// Sets the reader to "waiting" with a hint and counts a stall. Why: the writer is gone or stopped.
    fn wait(&mut self, out: &mut MxlStep, hint: &str) {
        if self.live {
            self.live = false;
            self.stalls += 1;
        }
        self.show(out, "waiting", Some(hint));
    }

    /// Starts (again) at the writer's head. Why: the reader must not read old audio.
    fn resume(&mut self, out: &mut MxlStep, w: usize, index: Option<u64>, now: Instant) {
        self.live = true;
        self.cursor = w;
        self.index = index;
        self.last_move = now;
        self.last_read = now;
        self.show(out, "running", None);
    }

    /// Polls the flow one time: finds the flow, finds a restart or an overrun, and reads the new frames.
    ///
    /// Why: `run_mxl` calls this at each interval. The function has no side effect on the slot.
    pub(crate) fn poll(&mut self, mxl: &dyn Mxl, now: Instant) -> MxlStep {
        let mut out = MxlStep::default();
        let Some(head) = mxl.write_head(&self.id) else {
            self.info = None;
            self.wait(&mut out, MXL_GONE);
            return out;
        };
        let idx = mxl.write_index(&self.id);
        // Find the flow (again): the first time, after the flow was gone, and at each MXL_RECHECK.
        if self.info.is_none() || now.duration_since(self.last_check) >= MXL_RECHECK {
            self.last_check = now;
            let Some(f) = mxl.flow_info(&self.id).filter(|f| f.buffer_length > 0 && f.sample_rate > 0) else {
                self.info = None;
                self.wait(&mut out, MXL_GONE);
                return out;
            };
            let geom = |f: &FlowInfo| (f.buffer_length, f.channel_count, f.sample_rate, f.quantum);
            let was = self.info.as_ref().map(geom);
            if was != Some(geom(&f)) {
                if was.is_some() {
                    self.restarts += 1; // The same id with a new ring: the writer started again in place.
                }
                let w = head % f.buffer_length;
                self.info = Some(f.clone());
                out.flow = Some(f);
                self.resume(&mut out, w, idx, now);
                return out;
            }
        }
        let Some(f) = self.info.clone() else { return out };
        let (l, q) = (f.buffer_length, f.quantum.max(1));
        let w = head % l;
        let avail = (w + l - self.cursor % l) % l;
        let expect = now.duration_since(self.last_read).as_secs_f64() * f.sample_rate as f64;
        // The head index jumps: the writer started again (the index goes back, or goes further than the time
        // explains). The index is more than a ring ahead in time: the reader is too far behind (overrun).
        let (jumped, lost) = match (idx, self.index) {
            (Some(i), Some(p)) if i < p => (true, 0),
            (Some(i), Some(p)) if i - p > l as u64 => {
                let d = i - p;
                if d as f64 <= expect * 2.0 + q as f64 { (true, (d - l as u64).div_ceil(q as u64).max(1)) } else { (true, 0) }
            }
            (Some(_), Some(_)) => (false, 0),
            // No index: a head much further than the time allows is a restart.
            _ => (avail > l / 4 && avail as f64 > expect * 4.0 + 4.0 * q as f64, 0),
        };
        if jumped {
            if lost == 0 {
                self.restarts += 1;
            }
            out.lost = lost;
            self.resume(&mut out, w, idx, now);
            return out;
        }
        if avail == 0 {
            if self.live && now.duration_since(self.last_move) > MXL_STALL {
                self.wait(&mut out, MXL_STOPPED);
            }
            return out;
        }
        if !self.live {
            self.resume(&mut out, w, idx, now);
            return out;
        }
        let n = avail.min((RING_SECONDS * f.sample_rate as f64) as usize);
        let start = (w + l - n % l) % l;
        let planar = mxl.read_planar(&self.id, start, n);
        if planar.len() == f.channel_count && planar.iter().all(|p| p.len() == n) {
            out.audio = Some(planar);
        }
        self.cursor = w;
        self.index = idx;
        self.last_move = now;
        self.last_read = now;
        out
    }
}
