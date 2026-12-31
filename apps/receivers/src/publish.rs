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
    /// The last packet was dropped. Why: a run of dropped packets is one gap.
    dropping: bool,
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
            let flow = Arc::new(wbs_mxl::MxlFlow::new(&mxl_engine.shared_memory_base_folder(), &mxl_engine.domain_id(), id, label, rate, channel_count, rate as usize * 2, 256, "receiver"));
            flow.ensure_open();
            wbs_mxl::register_flow(flow.clone());
            *slot_out = Some(Published { flow, channels: channel_count, rate, writer: Default::default(), dropping: false });
        }
        let Some(published) = slot_out.as_mut() else { return };
        let channels: Vec<Vec<f64>> = planar.iter().map(|channel| channel.iter().map(|sample| *sample as f64).collect()).collect();
        let (slips, written_nanoseconds) = (published.writer.slips, published.flow.header().tai_timestamp_nanoseconds);
        let drops = published.writer.drops;
        published.writer.write(&published.flow, &channels);
        // packets that are too far ahead are dropped: that audio is lost, one gap for each run of them
        let dropped = published.writer.drops > drops;
        if dropped && !published.dropping {
            published.flow.count_underrun();
        }
        published.dropping = dropped;
        // the writer's jump back to "now" counts on the flow, where the slips of each flow are read (XTM.WBSps.ca#280);
        // as for each writer, a start after a stop is no slip
        if published.writer.slips > slips && wbs_common::current_tai_nanoseconds().saturating_sub(written_nanoseconds) as f64 <= wbs_mxl::DROPOUT_MAXIMUM_SECONDS * 1e9 {
            published.flow.count_underrun();
        }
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

/// The unit test of the slips that a receiver counts on its flow.
#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn a_jump_of_a_running_receiver_is_a_slip_of_its_flow_and_a_restart_is_not() {
        let mut published = None;
        let mut write = |wait: u64| {
            std::thread::sleep(Duration::from_millis(wait));
            Published::write(&mut published, "wbs-test-receiver-slips", "TEST", 48_000, &[vec![0.0; 48]]);
            published.as_ref().unwrap().flow.header().underrun_count
        };
        assert_eq!(write(0), 0);
        assert_eq!(write(200), 1, "a gap of 200 milliseconds: the writer jumps to now");
        assert_eq!(write(1_200), 1, "the sender had stopped: no slip, as for each writer");
    }

    #[test]
    fn a_run_of_dropped_packets_is_one_slip_of_its_flow() {
        let mut published = None;
        // 200 packets of 1 millisecond at once: those more than 40 milliseconds ahead of the clock are dropped
        for _ in 0..200 {
            Published::write(&mut published, "wbs-test-receiver-drops", "TEST", 48_000, &[vec![0.0; 48]]);
        }
        let published = published.as_ref().unwrap();
        assert!(published.writer.drops > 100);
        let underruns = u64::from(published.flow.header().underrun_count);
        // a loaded computer may let the clock catch up within the run, which starts a new one
        assert!((1..=3).contains(&underruns), "{underruns} slips for {} drops", published.writer.drops);
    }
}
