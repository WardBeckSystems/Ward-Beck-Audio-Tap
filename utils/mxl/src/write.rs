// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The writers of samples into a flow's ring, of any channel count.
//!
//! Why a separate file: every writer places a block (clock.rs), stores it, keeps the bins (view.rs) and commits the
//! head. That is one job, apart from the flow's files and its readers. Users: every plugin that writes a flow.

use super::*;

impl MxlFlow {
    /// Gives true when a write can go ahead (wbs_common::demand::may_write). While the Tap sleeps, the writer waits
    /// and writes nothing. The house timecode (wbs-ltc-*) is always written (TC100 UTC (Coordinated Universal Time) is always on).
    ///
    /// Why: no writes while nothing needs the Tap, except the timecode that all recordings carry.
    pub fn may_write(&self) -> bool {
        self.flow_id.starts_with("wbs-ltc") || util::demand::may_write()
    }

    /// Sets the phase lock of the write head to TAI on or off (on by default outside tests).
    ///
    /// Why: a writer that sets its own head position (for example a test) turns the lock off.
    pub fn set_clock_locked(&self, on: bool) {
        self.clock.locked.store(on, Ordering::Relaxed);
    }

    /// Writes de-interleaved stereo samples (changed to Float32) into the ring. Then it updates the 720 minimum and
    /// maximum bins, moves the write head and writes the head, the sequence and the TAI time into the header.
    ///
    /// Why: this is the writer of the stereo flows (the program bus and the stereo generators).
    pub fn write_frames(&self, first_channel: &[f64], second_channel: &[f64]) {
        if !self.may_write() {
            return;
        }
        self.ensure_open();
        let frame_count = first_channel.len().min(second_channel.len());
        if frame_count == 0 {
            return;
        }
        let _write_guard = self.write_lock.lock().unwrap();
        let maps = self.maps.read().unwrap();
        let mut head = self.write_head.load(Ordering::Acquire);
        let ring_length = self.buffer_length;
        head = self.clock_head(&maps, head, frame_count);
        let channels = [&first_channel[..frame_count], &second_channel[..frame_count]];
        self.store_block(&maps, head, channels);
        // An unborn flow keeps no bins (no history).
        if self.is_born() {
            self.views.keep_block(ring_length, head, channels[0], channels[1]);
        }

        self.commit_block(&maps, head, frame_count);
    }

    /// Does `write_frames` for any channel count. It writes one planar block (one slice for each ring channel, all
    /// with the same length) into the ring. Then it keeps the waveform bins of channels 1 and 2, moves the write
    /// head and writes the header.
    ///
    /// Why: the wide flows (8-channel generators, receivers, racks) need one writer for all channels.
    pub fn write_planar(&self, channels: &[Vec<f64>]) {
        if !self.may_write() {
            return;
        }
        self.ensure_open();
        let frame_count = channels.iter().take(self.channel_count).map(|channel| channel.len()).min().unwrap_or(0);
        if frame_count == 0 {
            return;
        }
        let _write_guard = self.write_lock.lock().unwrap();
        let maps = self.maps.read().unwrap();
        let mut head = self.write_head.load(Ordering::Acquire);
        let buffer_length = self.buffer_length;
        // A slip of this writer moves the head to the clock and counts no dropout.
        if let Some(slip) = self.clock.slip(head, frame_count, self.sample_rate, buffer_length) {
            head = slip.head;
        }
        self.store_block(&maps, head, channels.iter().map(|channel| &channel[..frame_count]));

        // An unborn flow keeps no bins (no history).
        if self.is_born() {
            let second_channel = channels.get(1).unwrap_or(&channels[0]);
            self.views.keep_block(buffer_length, head, &channels[0][..frame_count], &second_channel[..frame_count]);
        }
        self.commit_block(&maps, head, frame_count);
    }

    /// Writes `values` (as Float32 LE) into channel `channel` at ring position `position`. The segment must not pass the ring end.
    ///
    /// Why: the writers split a write at the ring end into two segments.
    #[doc(hidden)]
    /// An unborn flow drops the samples (it has no ring yet).
    pub(crate) fn write_segment(&self, maps: &Maps, channel: usize, position: usize, values: &[f64]) {
        if !self.is_born() {
            return;
        }
        let offset = channel * self.buffer_length * 4 + position * 4;
        // Each sample straight into the map: no buffer on the heap (docs/ELASTIC-DSP.md R4).
        for (sample_index, &value) in values.iter().enumerate() {
            unsafe {
                std::ptr::write_unaligned(
                    maps.data_writer.add(offset + sample_index * 4) as *mut [u8; 4],
                    (value as f32).to_le_bytes(),
                )
            };
        }
    }

    /// Writes one block, one slice for each channel, at ring position `head`. It splits a block at the ring end.
    fn store_block<'a>(&self, maps: &Maps, head: usize, channels: impl IntoIterator<Item = &'a [f64]>) {
        let ring_length = self.buffer_length;
        for (channel, data) in channels.into_iter().enumerate().take(self.channel_count) {
            if head + data.len() <= ring_length {
                self.write_segment(maps, channel, head, data);
            } else {
                let first_length = ring_length - head;
                self.write_segment(maps, channel, head, &data[..first_length]);
                self.write_segment(maps, channel, 0, &data[first_length..]);
            }
        }
    }

    /// Moves the write head past the `frame_count` frames at `head`, writes the head, the sequence and the TAI
    /// (International Atomic Time) time into the header, and wakes the readers.
    fn commit_block(&self, maps: &Maps, head: usize, frame_count: usize) {
        let new_head = (head + frame_count) % self.buffer_length;
        self.write_head.store(new_head, Ordering::Release);
        let sequence = self.write_sequence.fetch_add(1, Ordering::AcqRel) + 1;
        let tai = current_tai_ns();
        unsafe {
            std::ptr::copy_nonoverlapping((new_head as u32).to_le_bytes().as_ptr(), maps.header_writer.add(8), 4);
            std::ptr::copy_nonoverlapping(sequence.to_le_bytes().as_ptr(), maps.header_writer.add(16), 8);
            std::ptr::copy_nonoverlapping(tai.to_le_bytes().as_ptr(), maps.header_writer.add(24), 8);
        }
        // The head is in the header: wake the readers that wait for it (wake.rs).
        wake::commit(maps.header_writer);
    }

    /// Gives the head for `frame_count` new frames on a clock-locked flow: `head`, or the clock's place when the writer
    /// slipped more than `CLOCK_SLIP_MAXIMUM_SECONDS`. A slip counts as a dropout in the header: behind the clock (a gap) is an
    /// underrun, ahead of it is an overrun.
    ///
    /// Why: a writer that slips loses or repeats audio. Before Tap #17 nothing counted it (docs/ELASTIC-DSP.md R6);
    /// the counts are in the shared header, so every process and GET /api/mxl see them (GET, the
    /// HTTP (Hypertext Transfer Protocol) read).
    fn clock_head(&self, maps: &Maps, head: usize, frame_count: usize) -> usize {
        let Some(slip) = self.clock.slip(head, frame_count, self.sample_rate, self.buffer_length) else {
            return head;
        };
        // The first write of a flow (sequence 0) starts on the clock: that is no dropout. Nor is a slip of more than
        // DROPOUT_MAXIMUM_SECONDS: the writer had stopped (the Tap asleep, a generator off), and starts again on the clock.
        if self.write_sequence.load(Ordering::Acquire) > 0 && slip.seconds <= DROPOUT_MAXIMUM_SECONDS {
            self.clock.count_dropout(maps, slip.ahead);
        }
        slip.head
    }

    /// Counts one underrun from a reader that writes this flow: it fell more than a block behind its input and jumped
    /// to the live edge, so this flow has a gap.
    ///
    /// Why: the module loops (wbs-rackio `dropouts`) count their jumps on the flow that carries the gap, where every
    /// process sees it.
    pub fn count_underrun(&self) {
        let maps = self.maps.read().unwrap();
        self.clock.count_dropout(&maps, false);
    }

    /// Silences the ring: sets the shared-memory data, the waveform bins and the meters to zero.
    ///
    /// Why: a stopped generator must leave silence, not its last 10 seconds of audio.
    pub fn clear(&self) {
        self.ensure_open();
        let _write_guard = self.write_lock.lock().unwrap();
        {
            let maps = self.maps.read().unwrap();
            if self.is_born() {
                unsafe { std::ptr::write_bytes(maps.data_writer, 0, self.files.data_size) };
            }
        }
        self.views.clear(self.write_head(), self.channel_count);
    }
}

/// Writes planar samples of any channel count into `flow`'s ring, with the head phase-locked to TAI.
///
/// Why: the generators write their flows with it. The waveform bins take channels 1 and 2
/// (channel 1 two times for a mono flow).
pub fn write_planar(flow: &MxlFlow, channels: &[Vec<f64>]) {
    if !flow.may_write() {
        return;
    }
    flow.ensure_open();
    let frame_count = channels.iter().map(|channel| channel.len()).min().unwrap_or(0);
    if frame_count == 0 || channels.is_empty() {
        return;
    }
    let _write_guard = flow.write_lock.lock().unwrap();
    let maps = flow.maps.read().unwrap();
    let ring_length = flow.buffer_length;
    let mut head = flow.write_head.load(Ordering::Acquire);
    head = flow.clock_head(&maps, head, frame_count);
    flow.store_block(&maps, head, channels.iter().map(|channel| &channel[..frame_count]));
    if flow.is_born() {
        let second_channel = &channels[channels.len().min(2) - 1];
        flow.views.keep_block(ring_length, head, &channels[0][..frame_count], &second_channel[..frame_count]);
    }
    flow.commit_block(&maps, head, frame_count);
}

/// Writes planar samples whose first sample is sample `start` of the TAI media clock (samples since the epoch at
/// the flow's rate). The head goes to the position of these samples first.
///
/// Why: the ring position and the AES67 (Audio Engineering Society standard 67) timestamps are then the samples' own time. The LTC (Linear
/// Timecode) generators need this,
/// because each of their samples is a time of day.
pub fn write_planar_at(flow: &MxlFlow, start: u64, channels: &[Vec<f64>]) {
    flow.ensure_open();
    flow.write_head.store((start % flow.buffer_length as u64) as usize, Ordering::Release);
    write_planar(flow, channels);
}
