// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The meters of one audio stream: sample peak and true peak of each channel, and the programme loudness of ITU
//! (International Telecommunication Union) BS.1770: momentary (400 milliseconds), short term (3 seconds) and integrated with its
//! gates, in LUFS (Loudness Units relative to Full Scale). The samples are at 48 kilohertz.

use std::collections::VecDeque;

use wbs_gpu::{true_peak_step, TRUE_PEAK_STATE};

/// The samples of one block step: 100 milliseconds.
const STEP: usize = 4800;
/// The gates of the integrated loudness.
const ABSOLUTE_GATE: f64 = -70.0;
const RELATIVE_GATE: f64 = -10.0;
/// What silence reads.
pub const FLOOR: f64 = -120.0;

/// One second-order filter of the K weighting (BS.1770 gives the two at 48 kilohertz).
#[derive(Clone, Copy, Default)]
struct Filter {
    state: [f64; 2],
}

impl Filter {
    fn step(&mut self, sample: f64, forward: [f64; 3], back: [f64; 2]) -> f64 {
        let out = forward[0] * sample + self.state[0];
        self.state[0] = forward[1] * sample - back[0] * out + self.state[1];
        self.state[1] = forward[2] * sample - back[1] * out;
        out
    }
}

#[derive(Clone, Default)]
struct Channel {
    shelf: Filter,
    high_pass: Filter,
    history: [f32; TRUE_PEAK_STATE],
    sum: f64,
    weight: f64,
}

/// The meters of one stream.
pub struct Meters {
    channels: Vec<Channel>,
    /// samples in the step that is being summed
    filled: usize,
    /// the weighted mean squares of the last 30 steps
    steps: VecDeque<f64>,
    /// gated 400 millisecond blocks, counted by loudness in tenths from -70
    histogram: Vec<u64>,
    /// the largest of the current read period, decibels
    peak: f32,
    true_peak: f32,
}

/// Loudness of a weighted mean square.
fn loudness(mean_square: f64) -> f64 {
    if mean_square <= 0.0 {
        FLOOR
    } else {
        (-0.691 + 10.0 * mean_square.log10()).max(FLOOR)
    }
}

/// The mean square that gives a loudness.
fn mean_square_of(loudness: f64) -> f64 {
    10f64.powf((loudness + 0.691) / 10.0)
}

fn decibels(linear: f32) -> f64 {
    if linear <= 0.0 {
        FLOOR
    } else {
        (20.0 * f64::from(linear).log10()).max(FLOOR)
    }
}

impl Meters {
    pub fn new(channel_count: usize) -> Self {
        let channels = (0..channel_count)
            .map(|position| {
                // 5.1 in the order L, R, C, LFE (Low-Frequency Effects), Ls, Rs: the LFE is out, the surrounds count more
                let weight = match (channel_count, position) {
                    (6, 3) => 0.0,
                    (6, 4 | 5) => 1.41,
                    _ => 1.0,
                };
                Channel { weight, ..Channel::default() }
            })
            .collect();
        Self { channels, filled: 0, steps: VecDeque::new(), histogram: vec![0; 800], peak: 0.0, true_peak: 0.0 }
    }

    /// Takes planar samples, one list for each channel.
    pub fn push(&mut self, planar: &[Vec<f32>]) {
        let frames = planar.iter().map(Vec::len).min().unwrap_or(0);
        for frame in 0..frames {
            for (channel, samples) in self.channels.iter_mut().zip(planar) {
                // One sample that is not finite stays in the filters, and the loudness then stays without a number.
                let sample = if samples[frame].is_finite() { samples[frame] } else { 0.0 };
                self.peak = self.peak.max(sample.abs());
                self.true_peak = self.true_peak.max(true_peak_step(&mut channel.history, sample));
                let shelved = channel.shelf.step(f64::from(sample), [1.53512485958697, -2.69169618940638, 1.19839281085285], [-1.69065929318241, 0.73248077421585]);
                let weighted = channel.high_pass.step(shelved, [1.0, -2.0, 1.0], [-1.99004745483398, 0.99007225036621]);
                channel.sum += weighted * weighted;
            }
            self.filled += 1;
            if self.filled == STEP {
                self.close_step();
            }
        }
    }

    fn close_step(&mut self) {
        let mean_square = self.channels.iter_mut().map(|channel| channel.weight * std::mem::take(&mut channel.sum) / STEP as f64).sum();
        self.filled = 0;
        self.steps.push_back(mean_square);
        if self.steps.len() > 30 {
            self.steps.pop_front();
        }
        if self.steps.len() >= 4 {
            let block = loudness(self.mean_of_last(4));
            if block >= ABSOLUTE_GATE {
                let bin = (((block - ABSOLUTE_GATE) * 10.0) as usize).min(self.histogram.len() - 1);
                self.histogram[bin] += 1;
            }
        }
    }

    fn mean_of_last(&self, count: usize) -> f64 {
        let count = count.min(self.steps.len()).max(1);
        self.steps.iter().rev().take(count).sum::<f64>() / count as f64
    }

    /// The loudness of the last 400 milliseconds.
    pub fn momentary(&self) -> f64 {
        loudness(self.mean_of_last(4))
    }

    /// The loudness of the last 3 seconds.
    pub fn short_term(&self) -> f64 {
        loudness(self.mean_of_last(30))
    }

    /// The gated loudness since the start.
    pub fn integrated(&self) -> f64 {
        let centre = |bin: usize| ABSOLUTE_GATE + (bin as f64 + 0.5) / 10.0;
        let mean = |from: f64| {
            let (mut sum, mut count) = (0.0, 0u64);
            for (bin, blocks) in self.histogram.iter().enumerate().filter(|(bin, _)| centre(*bin) >= from) {
                sum += mean_square_of(centre(bin)) * *blocks as f64;
                count += blocks;
            }
            (count > 0).then(|| sum / count as f64)
        };
        let Some(first) = mean(ABSOLUTE_GATE) else { return FLOOR };
        mean(loudness(first) + RELATIVE_GATE).map_or(FLOOR, loudness)
    }

    /// Sample peak and true peak since the last call, decibels full scale.
    pub fn take_peaks(&mut self) -> (f64, f64) {
        (decibels(std::mem::take(&mut self.peak)), decibels(std::mem::take(&mut self.true_peak)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 997 hertz sine at -20 decibels on both channels reads -20 LUFS (BS.1770: one channel at full scale is -3.01).
    #[test]
    fn a_tone_reads_its_loudness_and_peaks() {
        let tone: Vec<f32> = (0..48_000 * 4).map(|number| (0.1 * (std::f64::consts::TAU * 997.0 * number as f64 / 48_000.0).sin()) as f32).collect();
        let mut meters = Meters::new(2);
        meters.push(&[tone.clone(), tone]);
        for value in [meters.momentary(), meters.short_term(), meters.integrated()] {
            assert!((value + 20.0).abs() < 0.2, "{value}");
        }
        let (peak, true_peak) = meters.take_peaks();
        assert!((peak + 20.0).abs() < 0.05 && (true_peak + 20.0).abs() < 0.2, "{peak} {true_peak}");
        assert_eq!(meters.take_peaks(), (FLOOR, FLOOR));
    }

    /// Samples that are not finite count as silence, and the meters go on.
    #[test]
    fn samples_that_are_not_finite_do_not_stop_the_meters() {
        let mut meters = Meters::new(1);
        meters.push(&[vec![f32::NAN, f32::INFINITY, f32::NEG_INFINITY]]);
        meters.push(&[(0..48_000 * 4).map(|number| if number % 96 < 48 { 0.1 } else { -0.1 }).collect()]);
        for value in [meters.momentary(), meters.short_term(), meters.integrated()] {
            assert!(value.is_finite() && value > -30.0, "{value}");
        }
        assert!(meters.take_peaks().0 < -19.0);
    }
}
