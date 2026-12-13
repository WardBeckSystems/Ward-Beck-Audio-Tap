// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The CPU kernels give known answers; with the `gpu` feature, the GPU kernels give the CPU answers.
//!
//! Why: a GPU kernel is only of use if it sounds and reads like the CPU path. The GPU tests pass over (and say so)
//! on a machine without a GPU, as the fallback would.

use wbs_gpu::{cpu, frames_in, BINS, FRAME, HOP};

/// A sine of `hz` at `amp`, `len` samples at 48 kHz, starting at phase `ph`.
fn sine(hz: f32, amp: f32, len: usize, ph: f32) -> Vec<f32> {
    (0..len).map(|i| amp * (2.0 * std::f32::consts::PI * hz * i as f32 / 48_000.0 + ph).sin()).collect()
}

/// A repeatable noise in −1 … 1. Why: tests without a random crate.
fn noise(len: usize, mut seed: u32) -> Vec<f32> {
    (0..len)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as f32 / u32::MAX as f32 * 2.0 - 1.0
        })
        .collect()
}

#[test]
fn mix_sums_each_crosspoint_at_its_gain() {
    let (n, m, t) = (3, 2, 8);
    let x: Vec<f32> = (0..n * t).map(|i| (i / t + 1) as f32).collect(); // input i is all (i + 1)
    let g = vec![1.0, 0.0, 0.5, 0.0, 2.0, 0.0];
    let mut y = vec![0.0; m * t];
    cpu::mix(&g, &x, &mut y, n, m, t);
    assert!(y[..t].iter().all(|v| (*v - 2.5).abs() < 1e-6), "{y:?}");
    assert!(y[t..].iter().all(|v| (*v - 4.0).abs() < 1e-6), "{y:?}");
}

#[test]
fn stft_puts_a_bin_centred_sine_in_its_bin() {
    let k = 64; // 3 kHz at 48 kHz / 1024
    let hz = k as f32 * 48_000.0 / FRAME as f32;
    let len = FRAME + 3 * HOP;
    let x = sine(hz, 1.0, len, 0.0);
    let frames = frames_in(len);
    assert_eq!(frames, 4);
    let mut mag = vec![0.0; frames * BINS];
    cpu::stft_mag(&x, 1, len, &mut mag);
    for f in 0..frames {
        let b = &mag[f * BINS..(f + 1) * BINS];
        let top = (0..BINS).max_by(|a, c| b[*a].total_cmp(&b[*c])).unwrap();
        assert_eq!(top, k);
        // Hann: a sine of amplitude 1 gives N/4 in its bin
        assert!((b[k] - FRAME as f32 / 4.0).abs() < 1.0, "{}", b[k]);
    }
}

#[test]
fn meter_reads_a_997_hz_full_scale_sine_at_minus_3_lufs() {
    let fs = 48_000.0;
    let x = sine(997.0, 1.0, 48_000, 0.0);
    let mut m = cpu::Meter::new(1, fs);
    let mut out = [0.0; 2];
    let (mut acc, mut n) = (0.0f64, 0usize);
    for (i, b) in x.chunks(480).enumerate() {
        m.run(b, 480, &mut out);
        if i >= 20 {
            // after the filters settle
            acc += out[0] as f64;
            n += 480;
        }
    }
    let lufs = -0.691 + 10.0 * (acc / n as f64).log10();
    assert!((lufs + 3.01).abs() < 0.05, "{lufs}");
    assert!((out[1] - 1.0).abs() < 1e-3);
}

#[cfg(feature = "gpu")]
mod gpu {
    use super::*;
    use wbs_gpu::gpu::{Gpu, MeterPlan, MixPlan, StftPlan};

    fn gpu() -> Option<Gpu> {
        let g = Gpu::new();
        if g.is_none() {
            eprintln!("no GPU adapter: the GPU tests pass over (the CPU path is the fallback)");
        }
        g
    }

    fn close(a: &[f32], b: &[f32], tol: f32) {
        assert_eq!(a.len(), b.len());
        let worst = a.iter().zip(b).map(|(x, y)| (x - y).abs() / (1.0 + y.abs())).fold(0.0, f32::max);
        assert!(worst < tol, "worst relative error {worst}");
    }

    #[test]
    fn gpu_mix_is_the_cpu_mix() {
        let Some(g) = gpu() else { return };
        let (n, m, t) = (70, 33, 48);
        let x = noise(n * t, 7);
        let gains: Vec<f32> = noise(n * m, 9).iter().map(|v| if *v > 0.5 { *v } else { 0.0 }).collect();
        let (mut a, mut b) = (vec![0.0; m * t], vec![0.0; m * t]);
        cpu::mix(&gains, &x, &mut a, n, m, t);
        let p = MixPlan::new(&g, n, m, t);
        p.set_gains(&gains);
        p.run(&x, &mut b);
        close(&b, &a, 1e-5);
    }

    #[test]
    fn gpu_stft_is_the_cpu_stft() {
        let Some(g) = gpu() else { return };
        let (c, frames) = (5, 3);
        let len = FRAME + HOP * (frames - 1);
        let x = noise(c * len, 3);
        let (mut a, mut b) = (vec![0.0; c * frames * BINS], vec![0.0; c * frames * BINS]);
        cpu::stft_mag(&x, c, len, &mut a);
        StftPlan::new(&g, c, frames).run(&x, &mut b);
        close(&b, &a, 1e-3);
    }

    #[test]
    fn gpu_meter_is_the_cpu_meter_block_after_block() {
        let Some(g) = gpu() else { return };
        let (c, t) = (130, 240);
        let mut m = cpu::Meter::new(c, 48_000.0);
        let p = MeterPlan::new(&g, c, t, 48_000.0);
        for blk in 0..5 {
            let x = noise(c * t, 11 + blk);
            let (mut a, mut b) = (vec![0.0; 2 * c], vec![0.0; 2 * c]);
            m.run(&x, t, &mut a);
            p.run(&x, &mut b);
            close(&b, &a, 1e-3);
        }
    }
}
