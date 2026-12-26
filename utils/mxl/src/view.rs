// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What the API (Application Programming Interface) shows of a flow: the waveform bins, the meters, the ring snapshot and the sample slices.
//!
//! Why a separate file: these views read the ring for the pages. They are a different job from the writers and the
//! files of the flow. `FlowViews` holds their state (the bins that the writers keep, the meters). lib.rs re-exports
//! `SNAPSHOT_WINDOW`. Users: write.rs, apps/mxl (/api/mxl, /api/status, the eye and the meters).

use std::time::{Duration, Instant};

use super::*;

/// The number of frames that a ring snapshot reads for each bin of channels 3 and up (one period of 300 hertz).
/// Why: the 720 bins cover channels 1 and 2 only, so the snapshot reads a short window for the other channels.
pub const SNAPSHOT_WINDOW: usize = 160;
/// A flow with no write for this long has a stopped writer: its meters and its lamps go dark. Why: a writer commits far
/// more often; the last block must not stand as the level.
pub const METER_STALL: Duration = Duration::from_millis(500);

/// The fall-back of a peak meter: it falls `PEAK_FALL_DECIBELS` in `PEAK_FALL_SECONDS` (IEC (International
/// Electrotechnical Commission) 60268-10, the type I peak programme meter).
const PEAK_FALL_DECIBELS: f64 = 20.0;
const PEAK_FALL_SECONDS: f64 = 1.7;

/// Gives the factor that a held peak (linear) is multiplied by after `frame_count` frames at `sample_rate` hertz.
///
/// Why: a meter falls in time. A fixed factor for each block makes the fall depend on the block size
/// (Ward-Beck-Audio-Tap#119). The engine's meters and the rack modules' meters use this one law.
pub fn peak_fall(frame_count: usize, sample_rate: u32) -> f64 {
    let seconds = frame_count as f64 / sample_rate.max(1) as f64;
    10f64.powf(-PEAK_FALL_DECIBELS / 20.0 * seconds / PEAK_FALL_SECONDS)
}

/// The bins as the answers give them, to 5 places. (Rounding keeps the order, so the minimum of rounded values is the
/// rounded minimum.)
fn round_bins(values: &[f64]) -> Vec<f64> {
    values.iter().map(|&value| wbs_values::round_to_places(value, 5)).collect()
}

/// The 720 minimum and maximum waveform bins of channels 1 and 2. Why: the eye (the polar visualizer) draws them.
pub(crate) struct Bins {
    pub first_channel_minimum: Vec<f64>,
    pub first_channel_maximum: Vec<f64>,
    pub second_channel_minimum: Vec<f64>,
    pub second_channel_maximum: Vec<f64>,
    pub last_bin: i64,
}

/// The meter state of a flow: its read position, and the peak and RMS (Root Mean Square) of each channel (linear).
///
/// Why: the API sends the meters of each flow without a new read of the whole ring.
pub(crate) struct Meter {
    pub head: usize,
    pub peak: Vec<f64>,
    pub rms: Vec<f64>,
    /// The phase correlation of a stereo flow, −1 … +1 (the green needle of the meters), about 300 milliseconds ballistics.
    pub phase: f64,
    /// When the read position last moved (None: not since the meters were cleared).
    pub advanced: Option<Instant>,
}

/// The bins and the meters of one flow.
pub(crate) struct FlowViews {
    pub bins: Mutex<Bins>,
    pub meter: Mutex<Meter>,
}

impl FlowViews {
    /// Gives the empty views of a flow of `channel_count` channels.
    pub(crate) fn new(channel_count: usize) -> FlowViews {
        FlowViews {
            bins: Mutex::new(Bins {
                first_channel_minimum: vec![0.0; BIN_COUNT],
                first_channel_maximum: vec![0.0; BIN_COUNT],
                second_channel_minimum: vec![0.0; BIN_COUNT],
                second_channel_maximum: vec![0.0; BIN_COUNT],
                last_bin: -1,
            }),
            meter: Mutex::new(Meter { head: 0, peak: vec![0.0; channel_count], rms: vec![0.0; channel_count], phase: 0.0, advanced: None }),
        }
    }

    /// Keeps the waveform bins of channels 1 and 2 for one block at ring position `head`.
    ///
    /// It allocates nothing: the writers call it on the audio thread, so the bins are kept as they are and the
    /// readers round them (WardBeckSystems/WBSps.ca-Site-building-tools#64).
    ///
    /// The writer resets a bin when the write head enters it for the first time. Thus each bin always holds the
    /// newest (about 13.9 milliseconds) ring data at that ring position.
    pub(crate) fn keep_block(&self, ring_length: usize, head: usize, first_channel: &[f64], second_channel: &[f64]) {
        let mut bins = self.bins.lock().unwrap();
        let frames_per_bin = ring_length as f64 / BIN_COUNT as f64;
        let mut frame_index = 0usize;
        let frame_count = first_channel.len();
        while frame_index < frame_count {
            let position = (head + frame_index) % ring_length;
            let bin_index = ((position as f64 / frames_per_bin) as usize) % BIN_COUNT;
            let bin_end = ring_length.min(((bin_index + 1) as f64 * frames_per_bin) as usize);
            let run = (frame_count - frame_index).min((bin_end as i64 - position as i64).max(1) as usize);
            let first_samples = &first_channel[frame_index..frame_index + run];
            let second_samples = &second_channel[frame_index..frame_index + run];
            if bin_index as i64 != bins.last_bin {
                bins.first_channel_minimum[bin_index] = 0.0;
                bins.first_channel_maximum[bin_index] = 0.0;
                bins.second_channel_minimum[bin_index] = 0.0;
                bins.second_channel_maximum[bin_index] = 0.0;
                bins.last_bin = bin_index as i64;
            }
            bins.first_channel_minimum[bin_index] = f64::min(bins.first_channel_minimum[bin_index], sequence_minimum(first_samples));
            bins.first_channel_maximum[bin_index] = f64::max(bins.first_channel_maximum[bin_index], sequence_maximum(first_samples));
            bins.second_channel_minimum[bin_index] = f64::min(bins.second_channel_minimum[bin_index], sequence_minimum(second_samples));
            bins.second_channel_maximum[bin_index] = f64::max(bins.second_channel_maximum[bin_index], sequence_maximum(second_samples));
            frame_index += run;
        }
    }

    /// Sets the bins and the meters of `channel_count` channels to zero, with the meter's read position at `head`.
    pub(crate) fn clear(&self, head: usize, channel_count: usize) {
        let mut guard = self.bins.lock().unwrap();
        let bins = &mut *guard;
        for bin_values in [
            &mut bins.first_channel_minimum,
            &mut bins.first_channel_maximum,
            &mut bins.second_channel_minimum,
            &mut bins.second_channel_maximum,
        ] {
            bin_values.iter_mut().for_each(|bin_value| *bin_value = 0.0);
        }
        bins.last_bin = -1;
        let mut meter = self.meter.lock().unwrap();
        meter.head = head;
        meter.advanced = None;
        meter.peak = vec![0.0; channel_count];
        meter.rms = vec![0.0; channel_count];
    }
}

impl Meter {
    /// Integrates the peak and the RMS (Root Mean Square) of one block of channel `channel`. `fall` is the factor of
    /// the held peak for the time since the last block (`peak_fall`).
    fn take_levels(&mut self, channel: usize, samples: &[f32], fall: f64) {
        let mut peak = f64::NEG_INFINITY;
        let mut square_sum = 0.0f64;
        for &sample in samples {
            let sample = sample as f64;
            peak = f64::max(peak, sample.abs());
            square_sum += sample * sample;
        }
        let rms = (square_sum / samples.len() as f64).sqrt();
        // Peak: instant attack, the fall of `peak_fall`. RMS: approximately 300 milliseconds ballistics.
        self.peak[channel] = f64::max(peak, self.peak[channel] * fall);
        self.rms[channel] += (rms - self.rms[channel]) * 0.35;
    }

    /// Integrates the phase correlation of one block of a stereo flow.
    fn take_phase(&mut self, left: &[f32], right: &[f32]) {
        // The Pearson correlation of L and R over the block: +1 mono, 0 not related, −1 out of phase.
        let (mut left_right, mut left_left, mut right_right) = (0.0f64, 0.0f64, 0.0f64);
        for (&left_sample, &right_sample) in left.iter().zip(right.iter()) {
            let (left_sample, right_sample) = (left_sample as f64, right_sample as f64);
            left_right += left_sample * right_sample;
            left_left += left_sample * left_sample;
            right_right += right_sample * right_sample;
        }
        let correlation = if left_left > 1e-9 && right_right > 1e-9 { (left_right / (left_left * right_right).sqrt()).clamp(-1.0, 1.0) } else { 0.0 };
        self.phase += (correlation - self.phase) * 0.35;
    }
}

impl MxlFlow {
    /// Gives the 720-bin radial waveform of the 10-second ring, phase-aligned to NTP (Network Time Protocol) and TAI (International Atomic Time).
    ///
    /// Why: the eye (the polar visualizer) draws the ring with it.
    pub fn get_waveform_bins(&self) -> Value {
        let tai_now = current_tai_ns();
        let ntp_seconds = util::now_f64();
        let header = self.header();
        let bins = self.views.bins.lock().unwrap();
        let rounded = |values: &[f64]| json_number_list(&round_bins(values));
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
            "second_of_10": json_number(wbs_values::round_to_places(ntp_seconds % 10.0, 4)),
            "head_sec": json_number(wbs_values::round_to_places(header.write_head as f64 / self.sample_rate as f64, 4)),
            "bins": BIN_COUNT,
            "ch0_min": rounded(&bins.first_channel_minimum),
            "ch0_max": rounded(&bins.first_channel_maximum),
            "ch1_min": rounded(&bins.second_channel_minimum),
            "ch1_max": rounded(&bins.second_channel_maximum),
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
        let mut meter = self.views.meter.lock().unwrap();
        if !self.is_born() {
            // An unborn flow has no audio to meter. The read position follows the head, so that a birth meters
            // only new audio.
            meter.head = head;
            return;
        }
        let mut available = (head + buffer_length - meter.head % buffer_length) % buffer_length;
        if available == 0 {
            // A writer that stopped must not hold its meters lit (Ward-Beck-Audio-Tap#135).
            if meter.advanced.is_some_and(|advanced| advanced.elapsed() >= METER_STALL) {
                meter.peak.fill(0.0);
                meter.rms.fill(0.0);
                meter.phase = 0.0;
                meter.advanced = None;
            }
            return;
        }
        meter.advanced = Some(Instant::now());
        // The skipped frames also count: the fall follows the time, not the number of frames that are read.
        let fall = peak_fall(available, self.sample_rate);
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
            meter.take_levels(channel, &samples, fall);
        }
        if let [left, right] = &pair[..] {
            meter.take_phase(left, right);
        }
        meter.head = (start + available) % buffer_length;
    }

    /// Gives the meter values (peak, RMS) of each channel, linear. Why: the API and the meters show them.
    pub fn meter_levels(&self) -> (Vec<f64>, Vec<f64>) {
        let meter = self.views.meter.lock().unwrap();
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
        let bins = self.views.bins.lock().unwrap();
        let (peak, rms, meter_head, phase) = {
            let meter = self.views.meter.lock().unwrap();
            (meter.peak.clone(), meter.rms.clone(), meter.head, meter.phase)
        };
        let pairs = [(&bins.first_channel_minimum, &bins.first_channel_maximum), (&bins.second_channel_minimum, &bins.second_channel_maximum)];
        let mut channels = Vec::new();
        for (channel, (minimums, maximums)) in pairs.iter().enumerate().take(self.channel_count) {
            let (lows, highs) = down(minimums, maximums);
            channels.push(json!({
                "min": json_number_list(&round_bins(&lows)),
                "max": json_number_list(&round_bins(&highs)),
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
            "phase": if self.channel_count == 2 { json_number(wbs_values::round_to_places(phase, 3)) } else { Value::Null },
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
            "lead_ms": json_number(wbs_values::round_to_places((lead_frames as f64 / self.sample_rate as f64) * 1000.0, 2)),
            "is_wrapped": is_wrapped,
            "slice1": {"start": tail, "length": first_slice_length},
            "slice2": if is_wrapped { json!({"start": 0, "length": second_slice_length}) } else { Value::Null },
            "samples_ch0": to_list(&first_channel),
            "samples_ch1": to_list(&second_channel),
            "tai_timestamp_ns": header.tai_timestamp_ns,
        })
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
                    minimums.push(wbs_values::round_to_places(f64::min(0.0, sequence_minimum(&window_samples)), 5));
                    maximums.push(wbs_values::round_to_places(f64::max(0.0, sequence_maximum(&window_samples)), 5));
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
