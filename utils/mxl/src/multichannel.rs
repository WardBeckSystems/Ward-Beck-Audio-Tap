// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Rings of any channel count: the planar writer and the ring snapshot for channels 3 and up.
//!
//! Why a separate file: the stereo writer and bins (flow.rs) cover channels 1 and 2 only. The extra work for wide
//! flows is one job. lib.rs re-exports `SNAPSHOT_WINDOW`. Users: every writer of a wide flow, view.rs.

use super::*;

/// The number of frames that a ring snapshot reads for each bin of channels 3 and up (one period of 300 hertz).
/// Why: the 720 bins cover channels 1 and 2 only, so the snapshot reads a short window for the other channels.
pub const SNAPSHOT_WINDOW: usize = 160;

impl MxlFlow {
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
        if self.clock_locked.load(Ordering::Relaxed) {
            let now = clock_position(current_tai_ns(), self.sample_rate, buffer_length);
            let want = (now + buffer_length - frame_count % buffer_length) % buffer_length;
            let slip = (head as i64 - want as i64).rem_euclid(buffer_length as i64);
            let slip = slip.min(buffer_length as i64 - slip) as f64 / self.sample_rate as f64;
            if slip > CLOCK_SLIP_MAXIMUM_SECONDS {
                head = want;
            }
        }
        for (channel, data) in channels.iter().enumerate().take(self.channel_count) {
            let data = &data[..frame_count];
            if head + frame_count <= buffer_length {
                self.write_segment(&maps, channel, head, data);
            } else {
                let first_length = buffer_length - head;
                self.write_segment(&maps, channel, head, &data[..first_length]);
                self.write_segment(&maps, channel, 0, &data[first_length..]);
            }
        }

        // An unborn flow keeps no bins (no history).
        if self.is_born() {
            let first_channel = &channels[0][..frame_count];
            let second_channel = &channels.get(1).unwrap_or(&channels[0])[..frame_count];
            let mut bins = self.bins.lock().unwrap();
            let frames_per_bin = buffer_length as f64 / BIN_COUNT as f64;
            let mut offset = 0usize;
            while offset < frame_count {
                let position = (head + offset) % buffer_length;
                let bin_index = ((position as f64 / frames_per_bin) as usize) % BIN_COUNT;
                let bin_end = buffer_length.min(((bin_index + 1) as f64 * frames_per_bin) as usize);
                let run = (frame_count - offset).min((bin_end as i64 - position as i64).max(1) as usize);
                let (first_slice, second_slice) = (&first_channel[offset..offset + run], &second_channel[offset..offset + run]);
                if bin_index as i64 != bins.last_bin {
                    bins.first_channel_minimum[bin_index] = 0.0;
                    bins.first_channel_maximum[bin_index] = 0.0;
                    bins.second_channel_minimum[bin_index] = 0.0;
                    bins.second_channel_maximum[bin_index] = 0.0;
                    bins.last_bin = bin_index as i64;
                }
                bins.first_channel_minimum[bin_index] = python_round(python_minimum(bins.first_channel_minimum[bin_index], sequence_minimum(first_slice)), 5);
                bins.first_channel_maximum[bin_index] = python_round(python_maximum(bins.first_channel_maximum[bin_index], sequence_maximum(first_slice)), 5);
                bins.second_channel_minimum[bin_index] = python_round(python_minimum(bins.second_channel_minimum[bin_index], sequence_minimum(second_slice)), 5);
                bins.second_channel_maximum[bin_index] = python_round(python_maximum(bins.second_channel_maximum[bin_index], sequence_maximum(second_slice)), 5);
                offset += run;
            }
        }

        let new_head = (head + frame_count) % buffer_length;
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

    /// Gives the ring snapshot entries for channels 3 and up. Each bin of width `step` is the minimum / maximum of a short
    /// window that is read at its ring position. Each entry also has the channel's meter.
    ///
    /// Why: the 720 bins cover channels 1 and 2 only. The radial view must show all channels of a wide flow.
    pub fn extra_channel_snapshots(&self, step: usize, peak: &[f64], rms: &[f64]) -> Vec<Value> {
        if self.channel_count <= 2 {
            return Vec::new();
        }
        let frames_per_bin = self.buffer_length as f64 / BIN_COUNT as f64;
        let starts: Vec<usize> = (0..BIN_COUNT).step_by(step.max(1)).map(|bin_index| (bin_index as f64 * frames_per_bin) as usize).collect();
        let window = SNAPSHOT_WINDOW.min(self.buffer_length);
        let maps = self.maps.read().unwrap();
        (2..self.channel_count)
            .map(|channel| {
                let (mut minimums, mut maximums) = (Vec::with_capacity(starts.len()), Vec::with_capacity(starts.len()));
                for &start in &starts {
                    let window_samples: Vec<f64> = self.read_channel(&maps, channel, start, window).into_iter().map(f64::from).collect();
                    minimums.push(python_round(python_minimum(0.0, sequence_minimum(&window_samples)), 5));
                    maximums.push(python_round(python_maximum(0.0, sequence_maximum(&window_samples)), 5));
                }
                json!({
                    "min": json_number_list(&minimums),
                    "max": json_number_list(&maximums),
                    "peak_db": json_number(to_decibels(peak.get(channel).copied().unwrap_or(0.0))),
                    "rms_db": json_number(to_decibels(rms.get(channel).copied().unwrap_or(0.0))),
                })
            })
            .collect()
    }
}
