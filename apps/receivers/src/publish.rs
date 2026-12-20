// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MXL (Media eXchange Layer) flows that the receivers write: wbs-rxN and its fold-down wbs-rxN-ams81.
//!
//! Why a separate file: to write a flow on the media clock is one job, apart from the ring and the sources.
//! point.rs writes each packet through `Published::write`; lib.rs lists the flows in `devices`.

use std::sync::Arc;

/// The audio of a receiver as an MXL flow.
///
/// Why: the router and each other reader take a receiver's audio from the MXL pool (found by the Self-Test,
/// 2026-12-11: "wbs-rx1 not found"). The receiver writes on the TAI (International Atomic Time) media clock at a running cursor
/// (`wbs_mxl::ClockedWriter::write`). The packets come in bursts. The cursor keeps them without gaps, slews one sample
/// at a time toward "now", drops a backlog more than 40 milliseconds ahead and never goes back (Tap #62).
pub(crate) struct Published {
    pub(crate) flow: Arc<wbs_mxl::MxlFlow>,
    channels: usize,
    rate: u32,
    writer: wbs_mxl::ClockedWriter,
}

impl Published {
    /// Writes one packet into the flow `id`. Makes the flow again when the channels or the rate change.
    ///
    /// Why: each packet of a receiver goes into its flow, so that the readers get it at once.
    pub(crate) fn write(slot_out: &mut Option<Published>, id: &str, label: &str, rate: u32, planar: &[Vec<f32>]) {
        let channel_count = planar.len();
        let frame_count = planar.first().map(Vec::len).unwrap_or(0);
        if channel_count == 0 || frame_count == 0 || rate == 0 {
            return;
        }
        if !slot_out.as_ref().is_some_and(|published| published.channels == channel_count && published.rate == rate) {
            Self::close(slot_out, id);
            let mxl_engine = wbs_mxl::engine();
            let flow = Arc::new(wbs_mxl::MxlFlow::new(&mxl_engine.shm_base_dir(), &mxl_engine.domain_id(), id, label, rate, channel_count, rate as usize * 2, 256, "receiver"));
            flow.ensure_open();
            wbs_mxl::register_flow(flow.clone());
            *slot_out = Some(Published { flow, channels: channel_count, rate, writer: Default::default() });
        }
        let Some(published) = slot_out.as_mut() else { return };
        let channels: Vec<Vec<f64>> = planar.iter().map(|channel| channel.iter().map(|sample| *sample as f64).collect()).collect();
        published.writer.write(&published.flow, &channels);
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
