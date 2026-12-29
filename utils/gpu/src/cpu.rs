// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The CPU (Central Processing Unit) reference of the three kernels. They are also the fallback when no GPU (Graphics
//! Processing Unit) is there.
//!
//! Why a separate file: the GPU results are checked against these, and a host without a GPU runs these.

use crate::{frames_in, GrainSink, BINS, FRAME, HOP, SLOT};

/// Mixes `input_count` inputs into `output_count` outputs: `out[output] = Σ gains[output * input_count + input] ×
/// samples[input]`, `block_samples` samples each.
///
/// Why: the dense form of the router, intercom and DA matrices. Zero gains are skipped, so a sparse matrix costs
/// only its crosspoints that are on (as `Dest::mix` in modules/SUB MODULE - COMS.WBSps.ca/SUB MODULE - Microcom-Simulator/rust/src/mix.rs).
pub fn mix(gains: &[f32], samples: &[f32], out: &mut [f32], input_count: usize, output_count: usize, block_samples: usize) {
    assert!(gains.len() >= input_count * output_count && samples.len() >= input_count * block_samples && out.len() >= output_count * block_samples);
    for output in 0..output_count {
        let output_block = &mut out[output * block_samples..(output + 1) * block_samples];
        output_block.fill(0.0);
        for input in 0..input_count {
            let gain = gains[output * input_count + input];
            if gain == 0.0 {
                continue;
            }
            for (mixed, sample) in output_block.iter_mut().zip(&samples[input * block_samples..(input + 1) * block_samples]) {
                *mixed += gain * sample;
            }
        }
    }
}

/// An in-place radix-2 FFT (Fast Fourier Transform) of FRAME points (forward, unscaled).
///
/// Why: the same transform as the M466S and the M705E (Plugin-Core inserts/src/m466s.rs `fft`: bit reversal, then
/// the twiddles by recurrence), so that the bench times the Tap's own FFT; the GPU kernel gives the same bins.
pub fn fft(real: &mut [f32], imaginary: &mut [f32]) {
    let point_count = real.len();
    let mut reversed = 0;
    for index in 1..point_count {
        let mut bit = point_count >> 1;
        while reversed & bit != 0 {
            reversed ^= bit;
            bit >>= 1;
        }
        reversed |= bit;
        if index < reversed {
            real.swap(index, reversed);
            imaginary.swap(index, reversed);
        }
    }
    let mut span = 2;
    while span <= point_count {
        let angle = -2.0 * std::f64::consts::PI / span as f64;
        let (twiddle_real, twiddle_imaginary) = (angle.cos() as f32, angle.sin() as f32);
        for start in (0..point_count).step_by(span) {
            let (mut rotation_real, mut rotation_imaginary) = (1.0f32, 0.0f32);
            for offset in 0..span / 2 {
                let (top, bottom) = (start + offset, start + offset + span / 2);
                let (product_real, product_imaginary) = (
                    real[bottom] * rotation_real - imaginary[bottom] * rotation_imaginary,
                    real[bottom] * rotation_imaginary + imaginary[bottom] * rotation_real,
                );
                real[bottom] = real[top] - product_real;
                imaginary[bottom] = imaginary[top] - product_imaginary;
                real[top] += product_real;
                imaginary[top] += product_imaginary;
                let next_real = rotation_real * twiddle_real - rotation_imaginary * twiddle_imaginary;
                rotation_imaginary = rotation_real * twiddle_imaginary + rotation_imaginary * twiddle_real;
                rotation_real = next_real;
            }
        }
        span <<= 1;
    }
}

/// The Hann window of FRAME points. Why: the analyzers' window (periodic Hann).
pub fn hann() -> Vec<f32> {
    (0..FRAME).map(|point| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * point as f32 / FRAME as f32).cos()).collect()
}

/// STFT (Short-Time Fourier Transform) magnitude of `channel_count` channels of `length` samples each:
/// `out[(channel * frames + frame) * BINS + bin]`. Returns the frames per channel.
///
/// Why: the analyzers and spectral noise reduction need the magnitude of each bin of each frame.
pub fn stft_magnitude(samples: &[f32], channel_count: usize, length: usize, out: &mut [f32]) -> usize {
    let frames = frames_in(length);
    assert!(samples.len() >= channel_count * length && out.len() >= channel_count * frames * BINS);
    let window = hann();
    let (mut real, mut imaginary) = (vec![0f32; FRAME], vec![0f32; FRAME]);
    for channel in 0..channel_count {
        for frame in 0..frames {
            let frame_samples = &samples[channel * length + frame * HOP..channel * length + frame * HOP + FRAME];
            for point in 0..FRAME {
                real[point] = frame_samples[point] * window[point];
                imaginary[point] = 0.0;
            }
            fft(&mut real, &mut imaginary);
            let magnitudes = &mut out[(channel * frames + frame) * BINS..(channel * frames + frame + 1) * BINS];
            for bin in 0..BINS {
                magnitudes[bin] = (real[bin] * real[bin] + imaginary[bin] * imaginary[bin]).sqrt();
            }
        }
    }
    frames
}

/// A K-weighted meter for many channels: the filter state is kept from block to block.
///
/// Why: one meter object for all the flows of a batch, the same work as the GPU kernel.
pub struct Meter {
    pub coefficients: [f32; 10],
    /// the two state values of the shelf, then the two of the high pass, for each channel
    pub state: Vec<[f32; 4]>,
}

/// Filters `samples` through the K-weighting with `state` and gives (Σ y², the sample peak). Why: `run` and
/// `run_lengths` meter the same way.
fn meter_channel(coefficients: &[f32; 10], state: &mut [f32; 4], samples: &[f32]) -> (f32, f32) {
    let (mut sum_of_squares, mut peak) = (0f32, 0f32);
    for &sample in samples {
        peak = peak.max(sample.abs());
        let shelved = coefficients[0] * sample + state[0];
        state[0] = coefficients[1] * sample - coefficients[3] * shelved + state[1];
        state[1] = coefficients[2] * sample - coefficients[4] * shelved;
        let weighted = coefficients[5] * shelved + state[2];
        state[2] = coefficients[6] * shelved - coefficients[8] * weighted + state[3];
        state[3] = coefficients[7] * shelved - coefficients[9] * weighted;
        sum_of_squares += weighted * weighted;
    }
    (sum_of_squares, peak)
}

impl Meter {
    /// Makes a meter for `channel_count` channels at `sample_rate` hertz. Why: each channel has its own filter state.
    pub fn new(channel_count: usize, sample_rate: f64) -> Meter {
        Meter { coefficients: crate::loudness_weighting(sample_rate), state: vec![[0.0; 4]; channel_count] }
    }

    /// Meters one block of `block_samples` samples per channel: `out[2 * channel]` = Σ y² (K-weighted),
    /// `out[2 * channel + 1]` = the sample peak.
    ///
    /// Why: the sum of squares adds up into the 100 millisecond blocks of BS.1770; the peak feeds the bars.
    pub fn run(&mut self, samples: &[f32], block_samples: usize, out: &mut [f32]) {
        let coefficients = self.coefficients;
        for (channel, state) in self.state.iter_mut().enumerate() {
            let (sum_of_squares, peak) = meter_channel(&coefficients, state, &samples[channel * block_samples..(channel + 1) * block_samples]);
            out[2 * channel] = sum_of_squares;
            out[2 * channel + 1] = peak;
        }
    }
}

impl Meter {
    /// Meters one grain: channel `channel` has `lengths[channel]` new samples at `samples[channel * stride ..]`. `out`
    /// as in `run`.
    ///
    /// Why: in a grain, each flow brings its own count of new samples; each sample goes through the filter once.
    pub fn run_lengths(&mut self, samples: &[f32], stride: usize, lengths: &[u32], out: &mut [f32]) {
        let coefficients = self.coefficients;
        for (channel, state) in self.state.iter_mut().enumerate() {
            let sample_count = (lengths[channel] as usize).min(stride);
            let (sum_of_squares, peak) = meter_channel(&coefficients, state, &samples[channel * stride..channel * stride + sample_count]);
            out[2 * channel] = sum_of_squares;
            out[2 * channel + 1] = peak;
        }
    }
}

/// The CPU path of a grain: `meter_channels` meter channels and `spectrum_windows` spectrum windows, the twin of
/// `gpu::GrainPlan`.
///
/// Why: a host without a GPU (`Gpu::new()` is None) runs the same worker with this.
pub struct Grain {
    pub meter_channels: usize,
    pub spectrum_windows: usize,
    meter: Meter,
    /// the true peak state of each channel (TRUE_PEAK_STATE floats each, XTM (Ward-Beck XTM console) #116)
    true_peak: Vec<f32>,
    /// the K-weighted meter's two values a channel, before they go into `meters`
    two: Vec<f32>,
    lengths: Vec<u32>,
    samples: Vec<f32>,
    windows: Vec<f32>,
}

impl Grain {
    /// Makes the buffers for `meter_channels` meter channels and `spectrum_windows` windows at `sample_rate` hertz,
    /// the filter state at zero.
    pub fn new(meter_channels: usize, spectrum_windows: usize, sample_rate: f64) -> Grain {
        Grain {
            meter_channels,
            spectrum_windows,
            meter: Meter::new(meter_channels, sample_rate),
            true_peak: vec![0.0; meter_channels * crate::TRUE_PEAK_STATE],
            two: Vec::new(),
            lengths: vec![0; meter_channels],
            samples: vec![0.0; meter_channels * SLOT],
            windows: vec![0.0; spectrum_windows * FRAME],
        }
    }

    /// Fills the grain through `fill`, then meters it: `meters` (METER × meter channels: Σy², sample peak, true peak)
    /// and `magnitudes` (spectrum windows × BINS).
    pub fn run(&mut self, fill: impl FnOnce(&mut dyn GrainSink), meters: &mut [f32], magnitudes: &mut [f32]) {
        self.lengths.fill(0);
        fill(self);
        let mut two = std::mem::take(&mut self.two);
        two.resize(2 * self.meter_channels, 0.0);
        self.meter.run_lengths(&self.samples, SLOT, &self.lengths, &mut two);
        for channel in 0..self.meter_channels {
            let sample_count = (self.lengths[channel] as usize).min(SLOT);
            let history = &mut self.true_peak[channel * crate::TRUE_PEAK_STATE..(channel + 1) * crate::TRUE_PEAK_STATE];
            let true_peak = self.samples[channel * SLOT..channel * SLOT + sample_count]
                .iter()
                .fold(0f32, |largest, &sample| largest.max(crate::true_peak_step(history, sample)));
            meters[crate::METER * channel] = two[2 * channel];
            meters[crate::METER * channel + 1] = two[2 * channel + 1];
            meters[crate::METER * channel + 2] = true_peak;
        }
        self.two = two;
        if self.spectrum_windows > 0 {
            stft_magnitude(&self.windows, self.spectrum_windows, FRAME, &mut magnitudes[..self.spectrum_windows * BINS]);
        }
    }
}

impl GrainSink for Grain {
    fn set_length(&mut self, channel: usize, sample_count: usize) {
        self.lengths[channel] = sample_count.min(SLOT) as u32;
    }
    fn meter(&mut self, channel: usize, at: usize, samples: &[f32]) {
        self.samples[channel * SLOT + at..channel * SLOT + at + samples.len()].copy_from_slice(samples);
    }
    fn window(&mut self, window_index: usize, at: usize, samples: &[f32]) {
        self.windows[window_index * FRAME + at..window_index * FRAME + at + samples.len()].copy_from_slice(samples);
    }
}
