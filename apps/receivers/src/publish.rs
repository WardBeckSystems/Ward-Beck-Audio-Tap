// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MXL flows that the receivers write: wbs-rxN and its fold-down wbs-rxN-ams81.
//!
//! Why a separate file: to write a flow on the media clock is one job, apart from the ring and the sources.
//! point.rs writes each packet through `Published::write`; lib.rs lists the flows in `devices`.

use std::sync::Arc;

/// The audio of a receiver as an MXL flow.
///
/// Why: the router and each other reader take a receiver's audio from the MXL pool (found by the Self-Test,
/// 2026-12-11: "wbs-rx1 not found"). The receiver writes on the TAI media clock at a running cursor. The packets
/// come in bursts. The cursor keeps them without gaps, and goes back to "now" when it drifts more than 100 ms.
pub(crate) struct Published {
    pub(crate) flow: Arc<wbs_mxl::MxlFlow>,
    channels: usize,
    rate: u32,
    cursor: u64,
}

impl Published {
    /// Writes one packet into the flow `id`. Makes the flow again when the channels or the rate change.
    ///
    /// Why: each packet of a receiver goes into its flow, so that the readers get it at once.
    pub(crate) fn write(slot_out: &mut Option<Published>, id: &str, label: &str, rate: u32, planar: &[Vec<f32>]) {
        let ch = planar.len();
        let n = planar.first().map(Vec::len).unwrap_or(0);
        if ch == 0 || n == 0 || rate == 0 {
            return;
        }
        if !slot_out.as_ref().is_some_and(|p| p.channels == ch && p.rate == rate) {
            Self::close(slot_out, id);
            let e = wbs_mxl::engine();
            let f = Arc::new(wbs_mxl::MxlFlow::new(&e.shm_base_dir(), &e.domain_id(), id, label, rate, ch, rate as usize * 2, 256, "receiver"));
            f.ensure_open();
            wbs_mxl::register_flow(f.clone());
            *slot_out = Some(Published { flow: f, channels: ch, rate, cursor: 0 });
        }
        let Some(p) = slot_out.as_mut() else { return };
        let now = (wbs_common::current_tai_ns() as u128 * rate as u128 / 1_000_000_000) as u64;
        let live = now.saturating_sub(n as u64);
        if p.cursor == 0 || p.cursor.abs_diff(live) > rate as u64 / 10 {
            p.cursor = live;
        }
        let chans: Vec<Vec<f64>> = planar.iter().map(|c| c.iter().map(|v| *v as f64).collect()).collect();
        wbs_mxl::write_planar_at(&p.flow, p.cursor, &chans);
        p.cursor += n as u64;
    }

    /// Removes the flow. Why: a new format needs a new flow; the drop removes the old one from shared memory.
    fn close(slot_out: &mut Option<Published>, _id: &str) {
        slot_out.take();
    }
}

/// Removes the flow from shared memory when the receiver stops or is made again.
///
/// Why: a flow of a stopped receiver must not stay in the MXL pool.
impl Drop for Published {
    fn drop(&mut self) {
        wbs_mxl::unregister_flow(&self.flow.flow_id);
        self.flow.close();
    }
}
