// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The ring of a slot: the audio of each channel, with waveform bins and peak / RMS (Root Mean Square) meters.
//!
//! Why a separate file: the ring is one job (store and meter the audio). It does not know the source.
//! point.rs writes into it; lib.rs and point.rs read the snapshots and the PCM (Pulse-Code Modulation) from it.

use crate::RING_PACKETS;
use serde_json::{json, Map, Value};
use wbs_common::PcmChunk;

/// A planar Float32 ring for each channel, with waveform bins and meters.
///
/// Why: each slot keeps its recent audio for the waveform, the meters and the /pcm route. The ring has a fixed
/// time (the live points: 10 s). When `seconds` is 0, it holds RING_PACKETS x packet_frames frames. Each write
/// updates the min/max bins and the peak/RMS meters. Thus a snapshot of a 480,000-frame x 8-channel ring costs
/// O(bins), not O(frames).
pub struct TapRing {
    pub channels: usize,
    pub packet_frames: usize,
    pub sample_rate: u32,
    pub length: usize,
    pub data: Vec<Vec<f32>>,
    pub head: usize,
    pub frames: u64,
    pub packets: u64,
    pub(crate) bin_count: usize,
    bin_minimums: Vec<Vec<f32>>,
    bin_maximums: Vec<Vec<f32>>,
    last_bin: i64,
    pub peak: Vec<f64>,
    pub rms: Vec<f64>,
    peak_fall: f64,
    rms_smoothing: f64,
}

impl TapRing {
    /// The number of waveform bins. Why: the XTM (Ward-Beck XTM console) waveform has 720 columns at the most.
    pub const BIN_COUNT: usize = 720;

    /// Makes an empty ring. `seconds` = 0 gives RING_PACKETS packets. Why: each new source or format needs a ring.
    pub fn new(channels: usize, packet_frames: usize, sample_rate: u32, seconds: f64) -> Self {
        let length = if seconds > 0.0 { (seconds * sample_rate as f64) as usize } else { RING_PACKETS * packet_frames };
        let bin_count = Self::BIN_COUNT.min(length);
        // Ballistics: the peak falls back in approximately 1.5 s. The RMS integrates over approximately 300 milliseconds.
        let packet_seconds = packet_frames.max(1) as f64 / sample_rate as f64;
        TapRing {
            channels,
            packet_frames,
            sample_rate,
            length,
            data: vec![vec![0.0; length]; channels],
            head: 0,
            frames: 0,
            packets: 0,
            bin_count,
            bin_minimums: vec![vec![0.0; bin_count]; channels],
            bin_maximums: vec![vec![0.0; bin_count]; channels],
            last_bin: -1,
            peak: vec![0.0; channels],
            rms: vec![0.0; channels],
            peak_fall: 0.92f64.powf(packet_seconds / 0.1),
            rms_smoothing: 1.0 - (-packet_seconds / 0.3).exp(),
        }
    }

    /// Gives the bin of the ring position `position`. Why: `write` updates the bins that the write head goes through.
    fn bin_of(&self, position: usize) -> usize {
        position * self.bin_count / self.length
    }

    /// Writes one packet (planar) at the write head and updates the meters and the bins.
    ///
    /// Why: each source thread writes each packet through this function. A packet longer than the ring keeps
    /// only its newest frames.
    pub fn write(&mut self, planar: &[Vec<f32>]) {
        let mut frame_count = planar.first().map(|channel| channel.len()).unwrap_or(0);
        if frame_count == 0 || self.length == 0 {
            return;
        }
        let mut offset = 0;
        if frame_count > self.length {
            offset = frame_count - self.length;
            frame_count = self.length;
        }
        let (head, length) = (self.head, self.length);
        let first = frame_count.min(length - head);
        for channel in 0..self.channels {
            let source = &planar[channel][offset..offset + frame_count];
            self.data[channel][head..head + first].copy_from_slice(&source[..first]);
            if first < frame_count {
                self.data[channel][..frame_count - first].copy_from_slice(&source[first..frame_count]);
            }
            // The meters of this packet.
            let packet_peak = source.iter().fold(0.0f64, |peak, &sample| peak.max((sample as f64).abs()));
            let mean_square = source.iter().map(|&sample| (sample as f64) * (sample as f64)).sum::<f64>() / frame_count as f64;
            self.peak[channel] = packet_peak.max(self.peak[channel] * self.peak_fall);
            self.rms[channel] += (mean_square.sqrt() - self.rms[channel]) * self.rms_smoothing;
        }
        // Bins: the write head resets a bin when it first goes into it.
        let mut written = 0;
        while written < frame_count {
            let position = (head + written) % length;
            let bin = self.bin_of(position);
            let bin_end = length.min(((bin + 1) * length).div_ceil(self.bin_count));
            let run = (frame_count - written).min(bin_end.saturating_sub(position).max(1));
            let fresh = bin as i64 != self.last_bin;
            self.last_bin = bin as i64;
            for channel in 0..self.channels {
                let segment = &planar[channel][offset + written..offset + written + run];
                let low = segment.iter().copied().fold(f32::INFINITY, f32::min);
                let high = segment.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                if fresh {
                    self.bin_minimums[channel][bin] = low;
                    self.bin_maximums[channel][bin] = high;
                } else {
                    if low < self.bin_minimums[channel][bin] {
                        self.bin_minimums[channel][bin] = low;
                    }
                    if high > self.bin_maximums[channel][bin] {
                        self.bin_maximums[channel][bin] = high;
                    }
                }
            }
            written += run;
        }
        self.head = (head + frame_count) % length;
        self.frames += frame_count as u64;
        self.packets += 1;
    }

    /// Gives each channel's waveform (`{min, max}`, `bins` columns) and meters (`{peak_db, rms_db}`).
    ///
    /// Why: the XTM draws the waveform and the meters of a slot from this snapshot. The key order is a contract.
    /// Silence is 0.0 also when the samples are -0.0 (`+ 0.0`): which zero a minimum gives differs between processors.
    pub fn snapshot(&self, bins: usize) -> Vec<Value> {
        let step = (self.bin_count / bins.max(1)).max(1);
        let decibels_of = |level: f64| if level > 1e-6 { wbs_values::round_to_places(20.0 * level.log10(), 2) } else { -120.0 };
        (0..self.channels)
            .map(|channel| {
                let (minimums, maximums) = (&self.bin_minimums[channel], &self.bin_maximums[channel]);
                let low: Vec<f64> = (0..self.bin_count).step_by(step).map(|start| wbs_values::round_to_places(minimums[start..(start + step).min(self.bin_count)].iter().copied().fold(f32::INFINITY, f32::min) as f64, 5) + 0.0).collect();
                let high: Vec<f64> = (0..self.bin_count).step_by(step).map(|start| wbs_values::round_to_places(maximums[start..(start + step).min(self.bin_count)].iter().copied().fold(f32::NEG_INFINITY, f32::max) as f64, 5) + 0.0).collect();
                let mut map = Map::new();
                map.insert("min".into(), json!(low));
                map.insert("max".into(), json!(high));
                map.insert("peak_db".into(), json!(decibels_of(self.peak[channel])));
                map.insert("rms_db".into(), json!(decibels_of(self.rms[channel])));
                Value::Object(map)
            })
            .collect()
    }

    /// Gives the new ring audio since `since` (planar f32 LE). At most the newest `maximum_frames` frames.
    ///
    /// Why: the /pcm route plays a slot. A cursor below 0 starts now and gives no frames.
    pub fn pcm_since(&self, since: i64, maximum_frames: usize) -> Option<PcmChunk> {
        let length = self.length as i64;
        if length == 0 {
            return None;
        }
        let write_head = self.head as i64;
        if since < 0 {
            return Some(PcmChunk { payload: vec![], cursor: write_head, channels: self.channels, sample_rate: self.sample_rate, frames: 0 });
        }
        let mut since = since;
        let mut available = (write_head - since).rem_euclid(length);
        if available > maximum_frames as i64 {
            since = (write_head - maximum_frames as i64).rem_euclid(length);
            available = maximum_frames as i64;
        }
        // This is the Python list slice (clamped) of the ring of each channel.
        let slice = |data: &[f32], start: i64, end: i64| -> Vec<f32> {
            let start = start.clamp(0, length) as usize;
            let end = end.clamp(0, length) as usize;
            if start < end { data[start..end].to_vec() } else { vec![] }
        };
        let mut out = Vec::new();
        for data in &self.data {
            let segment = if since + available <= length {
                slice(data, since, since + available)
            } else {
                let mut joined = slice(data, since, length);
                joined.extend(slice(data, 0, available - (length - since)));
                joined
            };
            for sample in segment {
                out.extend_from_slice(&sample.to_le_bytes());
            }
        }
        Some(PcmChunk { payload: out, cursor: write_head, channels: self.channels, sample_rate: self.sample_rate, frames: available as usize })
    }
}
