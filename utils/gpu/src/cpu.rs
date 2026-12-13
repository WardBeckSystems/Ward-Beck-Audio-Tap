// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The CPU reference of the three kernels. They are also the fallback when no GPU is there.
//!
//! Why a separate file: the GPU results are checked against these, and a host without a GPU runs these.

use crate::{frames_in, GrainSink, BINS, FRAME, HOP, SLOT};

/// Mixes `n` inputs into `m` outputs: `out[o] = Σ g[o * n + i] × x[i]`, `t` samples each.
///
/// Why: the dense form of the router, intercom and DA matrices. Zero gains are skipped, so a sparse matrix costs
/// only its crosspoints that are on (as `Dest::mix` in modules/Microcom-Simulator/rust/src/mix.rs).
pub fn mix(g: &[f32], x: &[f32], out: &mut [f32], n: usize, m: usize, t: usize) {
    assert!(g.len() >= n * m && x.len() >= n * t && out.len() >= m * t);
    for o in 0..m {
        let y = &mut out[o * t..(o + 1) * t];
        y.fill(0.0);
        for i in 0..n {
            let k = g[o * n + i];
            if k == 0.0 {
                continue;
            }
            for (a, b) in y.iter_mut().zip(&x[i * t..(i + 1) * t]) {
                *a += k * b;
            }
        }
    }
}

/// An in-place radix-2 FFT of FRAME points (forward, unscaled).
///
/// Why: the same transform as the M466S and the AEC-1 (Plugin-Core inserts/src/m466s.rs `fft`: bit reversal, then
/// the twiddles by recurrence), so that the bench times the Tap's own FFT; the GPU kernel gives the same bins.
pub fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    let mut j = 0;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j |= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2;
    while len <= n {
        let a = -2.0 * std::f64::consts::PI / len as f64;
        let (wr, wi) = (a.cos() as f32, a.sin() as f32);
        for s in (0..n).step_by(len) {
            let (mut cr, mut ci) = (1.0f32, 0.0f32);
            for k in 0..len / 2 {
                let (p, q) = (s + k, s + k + len / 2);
                let (tr, ti) = (re[q] * cr - im[q] * ci, re[q] * ci + im[q] * cr);
                re[q] = re[p] - tr;
                im[q] = im[p] - ti;
                re[p] += tr;
                im[p] += ti;
                let c = cr * wr - ci * wi;
                ci = cr * wi + ci * wr;
                cr = c;
            }
        }
        len <<= 1;
    }
}

/// The Hann window of FRAME points. Why: the analyzers' window (periodic Hann).
pub fn hann() -> Vec<f32> {
    (0..FRAME).map(|i| 0.5 - 0.5 * (2.0 * std::f32::consts::PI * i as f32 / FRAME as f32).cos()).collect()
}

/// STFT magnitude of `c` channels of `len` samples each: `out[(ch * frames + f) * BINS + k]`.
/// Returns the frames per channel.
///
/// Why: the analyzers and spectral noise reduction need the magnitude of each bin of each frame.
pub fn stft_mag(x: &[f32], c: usize, len: usize, out: &mut [f32]) -> usize {
    let frames = frames_in(len);
    assert!(x.len() >= c * len && out.len() >= c * frames * BINS);
    let w = hann();
    let (mut re, mut im) = (vec![0f32; FRAME], vec![0f32; FRAME]);
    for ch in 0..c {
        for f in 0..frames {
            let s = &x[ch * len + f * HOP..ch * len + f * HOP + FRAME];
            for i in 0..FRAME {
                re[i] = s[i] * w[i];
                im[i] = 0.0;
            }
            fft(&mut re, &mut im);
            let o = &mut out[(ch * frames + f) * BINS..(ch * frames + f + 1) * BINS];
            for k in 0..BINS {
                o[k] = (re[k] * re[k] + im[k] * im[k]).sqrt();
            }
        }
    }
    frames
}

/// A K-weighted meter for many channels: the filter state is kept from block to block.
///
/// Why: one meter object for all the flows of a batch, the same work as the GPU kernel.
pub struct Meter {
    pub coef: [f32; 10],
    /// z1, z2 of the shelf, z1, z2 of the high pass, for each channel
    pub state: Vec<[f32; 4]>,
}

impl Meter {
    /// Makes a meter for `c` channels at `fs` Hz. Why: each channel has its own filter state.
    pub fn new(c: usize, fs: f64) -> Meter {
        Meter { coef: crate::k_weighting(fs), state: vec![[0.0; 4]; c] }
    }

    /// Meters one block of `t` samples per channel: `out[2 * ch]` = Σ y² (K-weighted), `out[2 * ch + 1]` = peak |x|.
    ///
    /// Why: the sum of squares adds up into the 100 ms blocks of BS.1770; the peak feeds the bars.
    pub fn run(&mut self, x: &[f32], t: usize, out: &mut [f32]) {
        let k = self.coef;
        for (ch, z) in self.state.iter_mut().enumerate() {
            let (mut acc, mut peak) = (0f32, 0f32);
            for &v in &x[ch * t..(ch + 1) * t] {
                peak = peak.max(v.abs());
                let y = k[0] * v + z[0];
                z[0] = k[1] * v - k[3] * y + z[1];
                z[1] = k[2] * v - k[4] * y;
                let h = k[5] * y + z[2];
                z[2] = k[6] * y - k[8] * h + z[3];
                z[3] = k[7] * y - k[9] * h;
                acc += h * h;
            }
            out[2 * ch] = acc;
            out[2 * ch + 1] = peak;
        }
    }
}

impl Meter {
    /// Meters one grain: channel `ch` has `lens[ch]` new samples at `x[ch * stride ..]`. `out` as in `run`.
    ///
    /// Why: in a grain, each flow brings its own count of new samples; each sample goes through the filter once.
    pub fn run_lens(&mut self, x: &[f32], stride: usize, lens: &[u32], out: &mut [f32]) {
        let k = self.coef;
        for (ch, z) in self.state.iter_mut().enumerate() {
            let (mut acc, mut peak) = (0f32, 0f32);
            let n = (lens[ch] as usize).min(stride);
            for &v in &x[ch * stride..ch * stride + n] {
                peak = peak.max(v.abs());
                let y = k[0] * v + z[0];
                z[0] = k[1] * v - k[3] * y + z[1];
                z[1] = k[2] * v - k[4] * y;
                let h = k[5] * y + z[2];
                z[2] = k[6] * y - k[8] * h + z[3];
                z[3] = k[7] * y - k[9] * h;
                acc += h * h;
            }
            out[2 * ch] = acc;
            out[2 * ch + 1] = peak;
        }
    }
}

/// The CPU path of a grain: `c` meter channels and `s` spectrum windows, the twin of `gpu::GrainPlan`.
///
/// Why: a host without a GPU (`Gpu::new()` is None) runs the same worker with this.
pub struct Grain {
    pub c: usize,
    pub s: usize,
    meter: Meter,
    /// the true peak state of each channel (TP_STATE floats each, XTM#116)
    tp: Vec<f32>,
    /// the K-weighted meter's two values a channel, before they go into `meters`
    two: Vec<f32>,
    lens: Vec<u32>,
    x: Vec<f32>,
    win: Vec<f32>,
}

impl Grain {
    /// Makes the buffers for `c` meter channels and `s` windows at `fs` Hz, the filter state at zero.
    pub fn new(c: usize, s: usize, fs: f64) -> Grain {
        Grain { c, s, meter: Meter::new(c, fs), tp: vec![0.0; c * crate::TP_STATE], two: Vec::new(), lens: vec![0; c], x: vec![0.0; c * SLOT], win: vec![0.0; s * FRAME] }
    }

    /// Fills the grain through `fill`, then meters it: `meters` (METER × c: Σy², sample peak, true peak) and `mags`
    /// (s × BINS).
    pub fn run(&mut self, fill: impl FnOnce(&mut dyn GrainSink), meters: &mut [f32], mags: &mut [f32]) {
        self.lens.fill(0);
        fill(self);
        let mut two = std::mem::take(&mut self.two);
        two.resize(2 * self.c, 0.0);
        self.meter.run_lens(&self.x, SLOT, &self.lens, &mut two);
        for ch in 0..self.c {
            let n = (self.lens[ch] as usize).min(SLOT);
            let h = &mut self.tp[ch * crate::TP_STATE..(ch + 1) * crate::TP_STATE];
            let tp = self.x[ch * SLOT..ch * SLOT + n].iter().fold(0f32, |m, &v| m.max(crate::tp_step(h, v)));
            meters[crate::METER * ch] = two[2 * ch];
            meters[crate::METER * ch + 1] = two[2 * ch + 1];
            meters[crate::METER * ch + 2] = tp;
        }
        self.two = two;
        if self.s > 0 {
            stft_mag(&self.win, self.s, FRAME, &mut mags[..self.s * BINS]);
        }
    }
}

impl GrainSink for Grain {
    fn set_len(&mut self, ch: usize, n: usize) {
        self.lens[ch] = n.min(SLOT) as u32;
    }
    fn meter(&mut self, ch: usize, at: usize, x: &[f32]) {
        self.x[ch * SLOT + at..ch * SLOT + at + x.len()].copy_from_slice(x);
    }
    fn window(&mut self, j: usize, at: usize, x: &[f32]) {
        self.win[j * FRAME + at..j * FRAME + at + x.len()].copy_from_slice(x);
    }
}
