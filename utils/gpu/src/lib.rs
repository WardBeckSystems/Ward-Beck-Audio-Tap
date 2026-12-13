// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! EXPERIMENTAL. Batched audio DSP on the GPU (wgpu compute: Vulkan, Metal, DX12), beside a CPU reference.
//!
//! Three kernels, each the same on the CPU (`cpu`) and on the GPU (`gpu`, feature `gpu`):
//!
//! - **Mix matrix**: N inputs × M outputs, a gain for each crosspoint (the router, the intercom, the DAs).
//! - **STFT magnitude**: frames of 1024 samples, Hann window, hop 256, 513 bins (analyzers, spectral noise reduction).
//! - **Meter**: BS.1770 K-weighting, the sum of squares and the sample peak of each channel of a block (loudness and
//!   peak meters of many MXL flows).
//! - **Grain**: the meter and the STFT of one 20 ms grain of many flows from one upload, each channel with its own
//!   count of new samples (`cpu::Grain`, `gpu::GrainPlan`, both fed through `GrainSink`). The spectrolith worker
//!   (apps/spectrolith/worker, GPU audit R.1) runs it.
//!
//! No plugin of the Tap links this crate. It is not in the Tap's workspace. `examples/bench.rs` measures the CPU
//! against the GPU with the transfer included. The results and the verdict are in docs/GPU.md.
//!
//! Why: the user (2026-12-13) asked whether the DSP can run better on the GPU, "in the audio and MXL world". The
//! answer needs numbers from this machine, not a guess.
//!
//! Layout of every buffer: planar, channel after channel (`x[c * len + i]`), as the MXL rings give the samples.

pub mod cpu;
#[cfg(feature = "gpu")]
pub mod gpu;

/// Samples in one STFT frame. Why: the size of the M466S frame (Plugin-Core inserts/src/m466s.rs).
pub const FRAME: usize = 1024;
/// Samples between two frames (75 % overlap). Why: the M466S hop.
pub const HOP: usize = FRAME / 4;
/// Bins of a real frame: DC to Nyquist.
pub const BINS: usize = FRAME / 2 + 1;

/// The ten coefficients of the two K-weighting biquads at `fs` Hz: [b0 b1 b2 a1 a2] of the shelf, then of the high pass.
///
/// Why: the same analogue fit as the MXL-Explorer meter (modules/MXL-Explorer.WBSps.ca/rust/src/loudness.rs,
/// `k_weighting`), so that the GPU meter reads like the CPU meter at 44.1, 48 and 96 kHz.
pub fn k_weighting(fs: f64) -> [f32; 10] {
    let (f0, gain_db, q) = (1_681.974_450_955_533, 3.999_843_853_973_347, 0.707_175_236_955_419_6);
    let k = (std::f64::consts::PI * f0 / fs).tan();
    let vh = 10f64.powf(gain_db / 20.0);
    let vb = vh.powf(0.499_666_774_154_541_6);
    let a0 = 1.0 + k / q + k * k;
    let s = [(vh + vb * k / q + k * k) / a0, 2.0 * (k * k - vh) / a0, (vh - vb * k / q + k * k) / a0, 2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0];
    let (f0, q) = (38.135_470_876_024_44, 0.500_327_037_323_877_3);
    let k = (std::f64::consts::PI * f0 / fs).tan();
    let a0 = 1.0 + k / q + k * k;
    let h = [1.0, -2.0, 1.0, 2.0 * (k * k - 1.0) / a0, (1.0 - k / q + k * k) / a0];
    let mut c = [0f32; 10];
    for (o, v) in c.iter_mut().zip(s.iter().chain(h.iter())) {
        *o = *v as f32;
    }
    c
}

/// The samples of one channel's slot in a grain: up to FRAME new samples for the meter, or the FRAME-sample window of
/// a spectrum. Why: a 20 ms grain at 48 kHz is 960 samples; the 64 more let a reader that fell behind catch up.
pub const SLOT: usize = FRAME;

/// What a grain is filled through: the same calls for the CPU path and the GPU path.
///
/// Why: the worker copies each flow's new samples straight from its ring into the upload (the GPU's mapped staging
/// buffer, or the CPU path's buffer), once, without knowing which path runs.
pub trait GrainSink {
    /// Sets the count of new samples of meter channel `ch` (0 … SLOT; more is cut to SLOT).
    fn set_len(&mut self, ch: usize, n: usize);
    /// Puts `x` at sample `at` of meter channel `ch`'s slot.
    fn meter(&mut self, ch: usize, at: usize, x: &[f32]);
    /// Puts `x` at sample `at` of spectrum window `j` (FRAME samples, the newest last).
    fn window(&mut self, j: usize, at: usize, x: &[f32]);
}

/// Frames of one channel that `len` samples hold (0 if fewer than one frame).
/// Why: the STFT input of each channel is its history: FRAME + HOP × (frames − 1) samples.
pub fn frames_in(len: usize) -> usize {
    if len < FRAME {
        0
    } else {
        (len - FRAME) / HOP + 1
    }
}
