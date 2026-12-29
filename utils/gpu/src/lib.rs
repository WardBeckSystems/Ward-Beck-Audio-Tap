// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! EXPERIMENTAL. Batched audio DSP (Digital Signal Processing) on the GPU (Graphics Processing Unit) (wgpu compute:
//! Vulkan, Metal, DX12), beside a CPU (Central Processing Unit) reference.
//!
//! Three kernels, each the same on the CPU (`cpu`) and on the GPU (`gpu`, feature `gpu`):
//!
//! - **Mix matrix**: N inputs × M outputs, a gain for each crosspoint (the router, the intercom, the DAs).
//! - **STFT (Short-Time Fourier Transform) magnitude**: frames of 1024 samples, Hann window, hop 256, 513 bins (analyzers, spectral noise reduction).
//! - **Meter**: BS.1770 K-weighting, the sum of squares and the sample peak of each channel of a block (loudness and
//!   peak meters of many MXL (Media eXchange Layer) flows).
//! - **Grain**: the meter and the STFT of one 20 millisecond grain of many flows from one upload, each channel with its own
//!   count of new samples (`cpu::Grain`, `gpu::GrainPlan`, both fed through `GrainSink`). The spectrolith worker
//!   (apps/spectrolith/worker, GPU audit R.1) runs it.
//!
//! No plugin of the Tap links this crate. It is not in the Tap's workspace. `examples/bench.rs` measures the CPU
//! against the GPU with the transfer included. The results and the verdict are in docs/GPU.md.
//!
//! Why: the user (2026-12-13) asked whether the DSP can run better on the GPU, "in the audio and MXL world". The
//! answer needs numbers from this machine, not a guess.
//!
//! Layout of every buffer: planar, channel after channel (`samples[channel * length + sample]`), as the MXL rings give the samples.

pub mod cpu;
#[cfg(feature = "gpu")]
pub mod gpu;

/// Samples in one STFT frame. Why: the size of the M466S frame (Plugin-Core inserts/src/m466s.rs).
pub const FRAME: usize = 1024;
/// Samples between two frames (75 % overlap). Why: the M466S hop.
pub const HOP: usize = FRAME / 4;
/// Bins of a real frame: DC to Nyquist.
pub const BINS: usize = FRAME / 2 + 1;

/// The ten coefficients of the two K-weighting biquads at `sample_rate` hertz: [b0 b1 b2 a1 a2] of the shelf, then of
/// the high pass.
///
/// Why: the same analogue fit as the MXL-Explorer meter (modules/SUB MODULE - MXL-Explorer.WBSps.ca/rust/src/loudness.rs,
/// `k_weighting`), so that the GPU meter reads like the CPU meter at 44.1, 48 and 96 kHz.
pub fn loudness_weighting(sample_rate: f64) -> [f32; 10] {
    let (centre_frequency, gain_decibels, quality) = (1_681.974_450_955_533, 3.999_843_853_973_347, 0.707_175_236_955_419_6);
    let warped = (std::f64::consts::PI * centre_frequency / sample_rate).tan();
    let high_gain = 10f64.powf(gain_decibels / 20.0);
    let band_gain = high_gain.powf(0.499_666_774_154_541_6);
    let normaliser = 1.0 + warped / quality + warped * warped;
    let shelf = [
        (high_gain + band_gain * warped / quality + warped * warped) / normaliser,
        2.0 * (warped * warped - high_gain) / normaliser,
        (high_gain - band_gain * warped / quality + warped * warped) / normaliser,
        2.0 * (warped * warped - 1.0) / normaliser,
        (1.0 - warped / quality + warped * warped) / normaliser,
    ];
    let (centre_frequency, quality) = (38.135_470_876_024_44, 0.500_327_037_323_877_3);
    let warped = (std::f64::consts::PI * centre_frequency / sample_rate).tan();
    let normaliser = 1.0 + warped / quality + warped * warped;
    let high_pass = [1.0, -2.0, 1.0, 2.0 * (warped * warped - 1.0) / normaliser, (1.0 - warped / quality + warped * warped) / normaliser];
    let mut coefficients = [0f32; 10];
    for (coefficient, value) in coefficients.iter_mut().zip(shelf.iter().chain(high_pass.iter())) {
        *coefficient = *value as f32;
    }
    coefficients
}

/// The samples of one channel's slot in a grain: up to FRAME new samples for the meter, or the FRAME-sample window of
/// a spectrum. Why: a 20 millisecond grain at 48 kHz is 960 samples; the 64 more let a reader that fell behind catch up.
pub const SLOT: usize = FRAME;

/// What a grain is filled through: the same calls for the CPU path and the GPU path.
///
/// Why: the worker copies each flow's new samples straight from its ring into the upload (the GPU's mapped staging
/// buffer, or the CPU path's buffer), once, without knowing which path runs.
pub trait GrainSink {
    /// Sets the count of new samples of meter channel `channel` (0 … SLOT; more is cut to SLOT).
    fn set_length(&mut self, channel: usize, sample_count: usize);
    /// Puts `samples` at sample `at` of meter channel `channel`'s slot.
    fn meter(&mut self, channel: usize, at: usize, samples: &[f32]);
    /// Puts `samples` at sample `at` of spectrum window `window_index` (FRAME samples, the newest last).
    fn window(&mut self, window_index: usize, at: usize, samples: &[f32]);
}

/// Values of the grain meter for each channel: Σy² (K-weighted), the sample peak, the true peak (all linear).
///
/// Why: XTM (Ward-Beck XTM console) #116 (DSP audit 1.1): the spectrolith reads the true peak in decibels beside the
/// sample peak.
pub const METER: usize = 3;

/// The 48 coefficients of ITU-R BS.1770-4 Annex 2, `TRUE_PEAK_COEFFICIENTS[phase][tap]` (the tap is the sample that
/// many back).
///
/// Why: the true peak is the largest |y| of the 4× oversampled signal; the same table as the XTM's
/// `assembly/core/truePeak.ts` and MXL-Explorer's `truepeak.rs`, so every meter reads alike. grain.wgsl has it too.
pub const TRUE_PEAK_COEFFICIENTS: [[f32; 12]; 4] = [
    [0.0017089843750, 0.0109863281250, -0.0196533203125, 0.0332031250000, -0.0594482421875, 0.1373291015625, 0.9721679687500, -0.1022949218750, 0.0476074218750, -0.0266113281250, 0.0148925781250, -0.0083007812500],
    [-0.0291748046875, 0.0292968750000, -0.0517578125000, 0.0891113281250, -0.1665039062500, 0.4650878906250, 0.7797851562500, -0.2003173828125, 0.1015625000000, -0.0582275390625, 0.0330810546875, -0.0189208984375],
    [-0.0189208984375, 0.0330810546875, -0.0582275390625, 0.1015625000000, -0.2003173828125, 0.7797851562500, 0.4650878906250, -0.1665039062500, 0.0891113281250, -0.0517578125000, 0.0292968750000, -0.0291748046875],
    [-0.0083007812500, 0.0148925781250, -0.0266113281250, 0.0476074218750, -0.1022949218750, 0.9721679687500, 0.1373291015625, -0.0594482421875, 0.0332031250000, -0.0196533203125, 0.0109863281250, 0.0017089843750],
];

/// f32 values of one channel's true peak state: a ring of the last 12 samples, then its write position (as f32, so
/// the GPU buffer holds it too), padded to 16.
pub const TRUE_PEAK_STATE: usize = 16;

/// Pushes `sample` into the true peak state `history` (TRUE_PEAK_STATE floats) and gives its true peak magnitude: the
/// largest magnitude of the four phases and of `sample` itself.
///
/// Why: the CPU path of the grain meter; grain.wgsl does the same steps in the same order (f32).
#[inline]
pub fn true_peak_step(history: &mut [f32], sample: f32) -> f32 {
    let position = history[12] as usize % 12;
    history[position] = sample;
    let mut largest = sample.abs();
    for phase in &TRUE_PEAK_COEFFICIENTS {
        let mut interpolated = 0f32;
        for (tap, coefficient) in phase.iter().enumerate() {
            interpolated += coefficient * history[(position + 12 - tap) % 12];
        }
        largest = largest.max(interpolated.abs());
    }
    history[12] = ((position + 1) % 12) as f32;
    largest
}

/// Frames of one channel that `length` samples hold (0 if fewer than one frame).
/// Why: the STFT input of each channel is its history: FRAME + HOP × (frames − 1) samples.
pub fn frames_in(length: usize) -> usize {
    if length < FRAME {
        0
    } else {
        (length - FRAME) / HOP + 1
    }
}
