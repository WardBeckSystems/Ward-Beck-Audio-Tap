// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The spectrum of overlapping blocks of a sound.

use rustfft::num_complex::Complex;
use rustfft::{Fft, FftPlanner};
use std::sync::Arc;

/// Cuts a sound into blocks that overlap by half, and gives the amplitude of each frequency in each block.
pub struct Spectrum {
    transform: Arc<dyn Fft<f32>>,
    window: Vec<f32>,
    waiting: Vec<f32>,
    values: Vec<Complex<f32>>,
    amplitudes: Vec<f32>,
}

impl Spectrum {
    /// `size`: the samples of one block.
    pub fn new(size: usize) -> Spectrum {
        let window = (0..size).map(|sample| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * sample as f32 / size as f32).cos()).collect();
        Spectrum { transform: FftPlanner::new().plan_fft_forward(size), window, waiting: Vec::with_capacity(2 * size), values: Vec::with_capacity(size), amplitudes: Vec::with_capacity(size / 2) }
    }

    /// Adds samples and gives each finished block to `take`: its amplitudes, where a full sine wave has 1. The number in
    /// the list times the sample rate, divided by the size of the block, is the frequency.
    pub fn push(&mut self, mono: &[f32], mut take: impl FnMut(&[f32])) {
        let size = self.window.len();
        self.waiting.extend_from_slice(mono);
        let mut start = 0;
        while self.waiting.len() - start >= size {
            self.values.clear();
            self.values.extend(self.waiting[start..].iter().zip(&self.window).map(|(sample, weight)| Complex::new(sample * weight, 0.0)));
            self.transform.process(&mut self.values);
            self.amplitudes.clear();
            // The mean of the window is a half, and the other half of the wave is in the negative frequencies.
            self.amplitudes.extend(self.values[..size / 2].iter().map(|value| value.norm() * 4.0 / size as f32));
            take(&self.amplitudes);
            start += size / 2;
        }
        self.waiting.drain(..start);
    }
}
