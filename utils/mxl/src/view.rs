// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What the API (Application Programming Interface) shows of a flow: the waveform bins, the meters, the ring snapshot and the sample slices.
//!
//! Why a separate file: these views read the ring for the pages. They are a different job from the writers and the
//! files of the flow (flow.rs). Users: apps/mxl (/api/mxl, /api/status, the eye and the meters).

use super::*;

impl MxlFlow {
    /// Gives the 720-bin radial waveform of the 10-second ring, phase-aligned to NTP (Network Time Protocol) and TAI (International Atomic Time).
    ///
    /// Why: the eye (the polar visualizer) draws the ring with it.
    pub fn get_waveform_bins(&self) -> Value {
        let tai_now = current_tai_ns();
        let ntp_seconds = util::now_f64();
        let header = self.header();
        let bins = self.bins.lock().unwrap();
        json!({
            "flow_id": self.flow_id,
            "sample_rate": self.sample_rate,
            "channel_count": self.channel_count,
            "buffer_length": self.buffer_length,
            "duration_sec": json_number(self.buffer_length as f64 / self.sample_rate as f64),
            "write_head": header.write_head,
            "write_seq": header.write_seq,
            "tai_timestamp_ns": tai_now,
            "ntp_sec": json_number(ntp_seconds),
            "second_of_10": json_number(python_round(ntp_seconds % 10.0, 4)),
            "head_sec": json_number(python_round(header.write_head as f64 / self.sample_rate as f64, 4)),
            "bins": BIN_COUNT,
            "ch0_min": json_number_list(&bins.first_channel_minimum),
            "ch0_max": json_number_list(&bins.first_channel_maximum),
            "ch1_min": json_number_list(&bins.second_channel_minimum),
            "ch1_max": json_number_list(&bins.second_channel_maximum),
        })
    }

    /// Moves the meter's read position to the write head. It reads the ring through the PROT_READ map and
    /// integrates the peak and the RMS (Root Mean Square) of each channel. It reads at most `max_frames`; older frames are skipped.
    ///
    /// Why: the engine meters every flow at each tick, with the same ballistics for all flows.
    pub fn meter_read(&self, maximum_frames: usize) {
        self.ensure_open();
        let head = self.write_head();
        let buffer_length = self.buffer_length;
        let mut meter = self.meter.lock().unwrap();
        if !self.is_born() {
            // An unborn flow has no audio to meter. The read position follows the head, so that a birth meters
            // only new audio.
            meter.head = head;
            return;
        }
        let mut available = (head + buffer_length - meter.head % buffer_length) % buffer_length;
        if available == 0 {
            return;
        }
        if available > maximum_frames {
            meter.head = (head + buffer_length - maximum_frames % buffer_length) % buffer_length;
            available = maximum_frames;
        }
        let start = meter.head;
        let maps = self.maps.read().unwrap();
        let mut pair: Vec<Vec<f32>> = Vec::new();
        for channel in 0..self.channel_count {
            let samples = self.read_channel(&maps, channel, start, available);
            if self.channel_count == 2 {
                pair.push(samples.clone());
            }
            let mut peak = f64::NEG_INFINITY;
            let mut square_sum = 0.0f64;
            for &sample in &samples {
                let sample = sample as f64;
                peak = python_maximum(peak, sample.abs());
                square_sum += sample * sample;
            }
            let rms = (square_sum / available as f64).sqrt();
            // Peak: instant attack, approximately 1.5 s fall. RMS: approximately 300 milliseconds ballistics.
            meter.peak[channel] = python_maximum(peak, meter.peak[channel] * 0.92);
            meter.rms[channel] += (rms - meter.rms[channel]) * 0.35;
        }
        if let [left, right] = &pair[..] {
            // The Pearson correlation of L and R over the block: +1 mono, 0 not related, −1 out of phase.
            let (mut left_right, mut left_left, mut right_right) = (0.0f64, 0.0f64, 0.0f64);
            for (&left_sample, &right_sample) in left.iter().zip(right.iter()) {
                let (left_sample, right_sample) = (left_sample as f64, right_sample as f64);
                left_right += left_sample * right_sample;
                left_left += left_sample * left_sample;
                right_right += right_sample * right_sample;
            }
            let correlation = if left_left > 1e-9 && right_right > 1e-9 { (left_right / (left_left * right_right).sqrt()).clamp(-1.0, 1.0) } else { 0.0 };
            meter.phase += (correlation - meter.phase) * 0.35;
        }
        meter.head = (start + available) % buffer_length;
    }

    /// Gives the meter values (peak, RMS) of each channel, linear. Why: the API and the meters show them.
    pub fn meter_levels(&self) -> (Vec<f64>, Vec<f64>) {
        let meter = self.meter.lock().unwrap();
        (meter.peak.clone(), meter.rms.clone())
    }

    /// Gives the real ring state for the radial view: the heads, the meters and the min/max bins of each channel,
    /// with `bins` bins for each channel.
    ///
    /// Why: the radial view of a flow draws what is in the ring, not a model of it.
    pub fn ring_snapshot(&self, bins: usize) -> Value {
        let step = (BIN_COUNT / bins.max(1)).max(1);
        let down = |minimums: &[f64], maximums: &[f64]| {
            let mut lows = Vec::new();
            let mut highs = Vec::new();
            let mut bin = 0;
            while bin < BIN_COUNT {
                let end = (bin + step).min(BIN_COUNT);
                lows.push(sequence_minimum(&minimums[bin..end]));
                highs.push(sequence_maximum(&maximums[bin..end]));
                bin += step;
            }
            (lows, highs)
        };
        let bins = self.bins.lock().unwrap();
        let (peak, rms, meter_head, phase) = {
            let meter = self.meter.lock().unwrap();
            (meter.peak.clone(), meter.rms.clone(), meter.head, meter.phase)
        };
        let pairs = [(&bins.first_channel_minimum, &bins.first_channel_maximum), (&bins.second_channel_minimum, &bins.second_channel_maximum)];
        let mut channels = Vec::new();
        for (channel, (minimums, maximums)) in pairs.iter().enumerate().take(self.channel_count) {
            let (lows, highs) = down(minimums, maximums);
            channels.push(json!({
                "min": json_number_list(&lows),
                "max": json_number_list(&highs),
                "peak_db": json_number(to_decibels(peak[channel])),
                "rms_db": json_number(to_decibels(rms[channel])),
            }));
        }
        channels.extend(self.extra_channel_snapshots(step, &peak, &rms));
        json!({
            "flow_id": self.flow_id,
            "label": self.label,
            "kind": self.kind,
            "sample_rate": self.sample_rate,
            "channel_count": self.channel_count,
            "buffer_length": self.buffer_length,
            "write_head": self.write_head(),
            "meter_head": meter_head,
            "phase": if self.channel_count == 2 { json_number(python_round(phase, 3)) } else { Value::Null },
            "write_seq": self.write_seq(),
            "born": self.is_born(),
            "channels": channels,
        })
    }

    /// Gives samples like mxlFlowReaderGetSamples(): an mxlWrappedMultiBufferSlice, split in two at the ring end.
    ///
    /// Why: the API shows how an MXL (Media eXchange Layer) reader sees the ring (the lead and the two slices).
    pub fn get_samples(&self, tail_index: i64, count: usize) -> Value {
        let header = self.header();
        let write_head = header.write_head as usize;
        let buffer_length = self.buffer_length;
        let tail = tail_index.rem_euclid(buffer_length as i64) as usize;
        let count = count.min(buffer_length);
        let lead_frames = (write_head + buffer_length - tail) % buffer_length;
        let is_wrapped = tail + count > buffer_length;
        let (first_slice_length, second_slice_length) = if is_wrapped { (buffer_length - tail, count - (buffer_length - tail)) } else { (count, 0) };
        let (first_channel, second_channel) = {
            let maps = self.maps.read().unwrap();
            (self.read_channel(&maps, 0, tail, count), self.read_channel(&maps, 1, tail, count))
        };
        let to_list = |samples: &[f32]| Value::Array(samples.iter().map(|&sample| json_number(sample as f64)).collect());
        json!({
            "flow_id": self.flow_id,
            "sample_rate": self.sample_rate,
            "channel_count": self.channel_count,
            "buffer_length": self.buffer_length,
            "quantum": self.quantum,
            "write_head": write_head,
            "tail_index": tail,
            "requested_count": count,
            "lead_frames": lead_frames,
            "lead_ms": json_number(python_round((lead_frames as f64 / self.sample_rate as f64) * 1000.0, 2)),
            "is_wrapped": is_wrapped,
            "slice1": {"start": tail, "length": first_slice_length},
            "slice2": if is_wrapped { json!({"start": 0, "length": second_slice_length}) } else { Value::Null },
            "samples_ch0": to_list(&first_channel),
            "samples_ch1": to_list(&second_channel),
            "tai_timestamp_ns": header.tai_timestamp_ns,
        })
    }
}
