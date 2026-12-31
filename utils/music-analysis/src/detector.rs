// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tempo detector: mono audio in, tempo and beat phase out.
//!
//! Why a separate file: the detector is the DSP (Digital Signal Processing) job, with no flows and no threads. The watches of
//! apps/bpm and its example bpm_file use it for a flow, and tempo.rs for a file.

use std::collections::VecDeque;

/// The window of the tempo measurement, in seconds. Why: the user asked for the tempo of the last 5 s.
pub const WINDOW_SECONDS: f64 = 5.0;
/// The rate of the onset envelope, in frames each second. Why: 5 millisecond frames are fine enough for the beat phase.
const ENVELOPE_RATE_HERTZ: f64 = 200.0;
/// The lowest tempo of the search, in BPM. Why: it sets the longest lag of the autocorrelation.
const MINIMUM_BPM: f64 = 60.0;
/// The highest tempo of the search, in BPM. Why: it sets the shortest lag of the autocorrelation.
const MAXIMUM_BPM: f64 = 200.0;
/// The state of a one-pole low-pass filter. Why: the detector splits the audio into three bands with two of them.
#[derive(Default, Clone, Copy)]
struct OnePole(f32);
impl OnePole {
    /// Filters one sample with the coefficient `coefficient`. Why: `push` runs it on each sample.
    fn run(&mut self, sample: f32, coefficient: f32) -> f32 {
        self.0 += coefficient * (sample - self.0);
        self.0
    }
}

/// A tempo reading. Why: the watches keep it and GET /api/bpm gives it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    /// Beats a minute.
    pub bpm: f64,
    /// 0 … 1: how clearly the window repeats at that tempo.
    pub confidence: f64,
    /// Seconds from the newest envelope frame back to the last beat.
    pub beat_ago_seconds: f64,
}

/// The tempo detector: mono audio in, tempo out.
///
/// Why: each watch runs one detector. The example bpm_file runs one on a file.
pub struct Detector {
    sample_rate: u32,
    hop: usize,
    low_coefficient: f32,
    high_coefficient: f32,
    low_band: OnePole,
    middle_low_pass: OnePole,
    band_energy: [f32; 3],
    samples_in_frame: usize,
    last_level: [f32; 3],
    envelope: VecDeque<f32>,
    /// The mean square of the audio in the window. Why: silence has no tempo.
    power: VecDeque<f32>,
}

impl Detector {
    /// Makes a detector for the sample rate (at least 8 kilohertz for the filters). Why: a watch makes one for each flow rate.
    pub fn new(sample_rate: u32) -> Self {
        let rate = sample_rate.max(8000) as f32;
        let coefficient_for = |corner_frequency: f32| 1.0 - (-2.0 * std::f32::consts::PI * corner_frequency / rate).exp();
        Detector {
            sample_rate,
            hop: (sample_rate as f64 / ENVELOPE_RATE_HERTZ).round().max(1.0) as usize,
            low_coefficient: coefficient_for(150.0),
            high_coefficient: coefficient_for(2500.0),
            low_band: OnePole::default(),
            middle_low_pass: OnePole::default(),
            band_energy: [0.0; 3],
            samples_in_frame: 0,
            last_level: [0.0; 3],
            envelope: VecDeque::new(),
            power: VecDeque::new(),
        }
    }

    /// Gives the sample rate. Why: the watch makes a new detector when the rate of the flow changes.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Gives the number of envelope frames in the window. Why: `push` keeps only the window.
    fn window_frames(&self) -> usize {
        (WINDOW_SECONDS * ENVELOPE_RATE_HERTZ) as usize
    }

    /// Gives the seconds of envelope held, up to the window. Why: the status shows "filling" while it is short.
    pub fn seconds_in(&self) -> f64 {
        self.envelope.len() as f64 / ENVELOPE_RATE_HERTZ
    }

    /// Adds mono samples: it splits them into three bands and adds one onset frame each 5 milliseconds.
    /// Why: the watch pushes each new block of the flow.
    pub fn push(&mut self, mono: &[f32]) {
        for &sample in mono {
            let low = self.low_band.run(sample, self.low_coefficient);
            let below_high = self.middle_low_pass.run(sample, self.high_coefficient);
            let (middle, high) = (below_high - low, sample - below_high);
            self.band_energy[0] += low * low;
            self.band_energy[1] += middle * middle;
            self.band_energy[2] += high * high;
            self.samples_in_frame += 1;
            if self.samples_in_frame == self.hop {
                let mut flux = 0.0;
                let mut frame_power = 0.0;
                for band in 0..3 {
                    let band_power = self.band_energy[band] / self.hop as f32;
                    frame_power += band_power;
                    let level = (1.0 + 1000.0 * band_power).ln();
                    flux += (level - self.last_level[band]).max(0.0);
                    self.last_level[band] = level;
                    self.band_energy[band] = 0.0;
                }
                self.samples_in_frame = 0;
                self.envelope.push_back(flux);
                self.power.push_back(frame_power);
                while self.envelope.len() > self.window_frames() {
                    self.envelope.pop_front();
                    self.power.pop_front();
                }
            }
        }
    }

    /// Gives the tempo of the last 5 s. Gives `None` when the audio is too short (less than 3 s), silent, or does not
    /// repeat. Why: the watch reads it two times each second.
    pub fn reading(&self) -> Option<Reading> {
        let frame_count = self.envelope.len();
        if frame_count < self.window_frames() * 3 / 5 {
            return None; // At least 3 seconds.
        }
        let mean_power = self.power.iter().sum::<f32>() / frame_count as f32;
        if mean_power < 1e-7 {
            return None; // Below about −70 dBFS (decibels relative to full scale).
        }
        let mean = self.envelope.iter().sum::<f32>() / frame_count as f32;
        let centred: Vec<f64> = self.envelope.iter().map(|&value| (value - mean) as f64).collect();
        let autocorrelation = |lag: usize| -> f64 { (lag..frame_count).map(|frame_index| centred[frame_index] * centred[frame_index - lag]).sum::<f64>() / (frame_count - lag) as f64 };
        let zero = autocorrelation(0);
        if zero <= 0.0 {
            return None;
        }
        let shortest_lag = (60.0 * ENVELOPE_RATE_HERTZ / MAXIMUM_BPM).floor() as usize;
        let longest_lag = (60.0 * ENVELOPE_RATE_HERTZ / MINIMUM_BPM).ceil() as usize;
        let autocorrelations: Vec<f64> = (0..=longest_lag * 2 + 1).map(|lag| if lag < frame_count { autocorrelation(lag) } else { 0.0 }).collect();
        let mut best = (0usize, f64::MIN);
        for lag in shortest_lag..=longest_lag {
            let bpm = 60.0 * ENVELOPE_RATE_HERTZ / lag as f64;
            // The period and the double period support a tempo. Prefer the octave near 120 BPM.
            let score = autocorrelations[lag] + 0.5 * autocorrelations[(lag * 2).min(autocorrelations.len() - 1)];
            let prior = (-0.5 * ((bpm / 120.0).log2() / 0.6).powi(2)).exp();
            let weighted_score = score * prior;
            if weighted_score > best.1 {
                best = (lag, weighted_score);
            }
        }
        let lag = best.0;
        if lag == 0 || autocorrelations[lag] <= 0.0 {
            return None;
        }
        // Find the parabolic peak between whole lags.
        let (before, at, after) = (autocorrelations[lag - 1], autocorrelations[lag], autocorrelations[(lag + 1).min(autocorrelations.len() - 1)]);
        let curvature = before - 2.0 * at + after;
        let fraction = if curvature.abs() > 1e-12 { (0.5 * (before - after) / curvature).clamp(-0.5, 0.5) } else { 0.0 };
        let period = lag as f64 + fraction;
        let bpm = 60.0 * ENVELOPE_RATE_HERTZ / period;
        let confidence = (autocorrelations[lag] / zero).clamp(0.0, 1.0);
        // The phase: the comb at that period that sums the most onset energy. Its newest tooth is the last beat.
        let period_frames = period.round().max(1.0) as usize;
        let mut best_phase = (0usize, f64::MIN);
        for offset in 0..period_frames {
            let mut comb_sum = 0.0;
            let mut tooth = 0.0;
            loop {
                let back = (offset as f64 + tooth * period).round() as usize;
                if back >= frame_count {
                    break;
                }
                comb_sum += centred[frame_count - 1 - back];
                tooth += 1.0;
            }
            if comb_sum > best_phase.1 {
                best_phase = (offset, comb_sum);
            }
        }
        Some(Reading { bpm, confidence, beat_ago_seconds: best_phase.0 as f64 / ENVELOPE_RATE_HERTZ })
    }
}

/// The unit tests of the detector.
#[cfg(test)]
mod tests {
    use super::*;

    /// Makes a kick track at `bpm` for `seconds`, with off-beat hats from 90 BPM. Below 90 BPM, hats between the kicks
    /// are eighth notes at the double tempo, and the detector correctly hears the double.
    fn clicks(bpm: f64, seconds: f64, sample_rate: u32) -> Vec<f32> {
        let hats = if bpm >= 90.0 { 0.3 } else { 0.0 };
        let sample_count = (seconds * sample_rate as f64) as usize;
        let beat = 60.0 / bpm * sample_rate as f64;
        let mut seed = 1u32;
        (0..sample_count)
            .map(|sample_index| {
                let position = (sample_index as f64) % beat;
                let half = (sample_index as f64 + beat / 2.0) % beat;
                let kick = if position < 0.08 * sample_rate as f64 { (-position / (0.02 * sample_rate as f64)).exp() * (2.0 * std::f64::consts::PI * 60.0 * position / sample_rate as f64).sin() } else { 0.0 };
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let noise = (seed >> 9) as f64 / (1u32 << 23) as f64 - 1.0;
                let hat = if half < 0.03 * sample_rate as f64 { hats * (-half / (0.005 * sample_rate as f64)).exp() * noise } else { 0.0 };
                (0.8 * kick + hat) as f32
            })
            .collect()
    }

    /// Gives the reading of 8 s of the kick track at `bpm`.
    fn tempo(bpm: f64) -> Reading {
        let mut detector = Detector::new(48000);
        for block in clicks(bpm, 8.0, 48000).chunks(480) {
            detector.push(block);
        }
        detector.reading().expect("a tempo")
    }

    /// Checks that the detector finds tempos from 72 to 160 BPM within 1.5 BPM.
    #[test]
    fn finds_common_tempos() {
        for bpm in [72.0, 90.0, 120.0, 128.0, 140.0, 160.0] {
            let reading = tempo(bpm);
            assert!((reading.bpm - bpm).abs() < 1.5, "{bpm} read as {}", reading.bpm);
            assert!(reading.confidence > 0.2, "{bpm} confidence {}", reading.confidence);
        }
    }

    /// Checks that silence has no tempo.
    #[test]
    fn silence_has_no_tempo() {
        let mut detector = Detector::new(48000);
        detector.push(&vec![0.0; 48000 * 6]);
        assert!(detector.reading().is_none());
    }

    /// Checks that 2 s of audio give no tempo.
    #[test]
    fn needs_three_seconds() {
        let mut detector = Detector::new(48000);
        detector.push(&clicks(120.0, 2.0, 48000));
        assert!(detector.reading().is_none());
    }
}
