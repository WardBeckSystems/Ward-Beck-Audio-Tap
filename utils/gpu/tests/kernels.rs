// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The CPU kernels give known answers; with the `gpu` feature, the GPU kernels give the CPU answers.
//!
//! Why: a GPU kernel is only of use if it sounds and reads like the CPU path. The GPU tests pass over (and say so)
//! on a machine without a GPU, as the fallback would.

use wbs_gpu::{cpu, frames_in, GrainSink, BINS, FRAME, HOP, METER, SLOT};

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


/// Fills a grain: channel ch gets `lens[ch]` samples of its own noise, window j the noise of channel j.
fn fill_grain(g: &mut dyn GrainSink, lens: &[usize], s: usize, blk: u32) {
    for (ch, &n) in lens.iter().enumerate() {
        g.set_len(ch, n);
        let x = noise(n, 1000 * blk + ch as u32 + 1);
        // in two pieces, as a ring that wraps gives them
        let h = n / 3;
        g.meter(ch, 0, &x[..h]);
        g.meter(ch, h, &x[h..]);
    }
    for j in 0..s {
        g.window(j, 0, &noise(FRAME, 77 + j as u32 + blk));
    }
}

#[test]
fn cpu_grain_meters_each_channel_over_its_own_samples_only() {
    // a channel with n new samples in a grain reads as the plain meter over those n samples
    let lens = [960usize, 0, 1024, 17];
    let mut g = cpu::Grain::new(lens.len(), 2, 48_000.0);
    let mut plain: Vec<cpu::Meter> = (0..lens.len()).map(|_| cpu::Meter::new(1, 48_000.0)).collect();
    for blk in 0..3 {
        let (mut m, mut mag) = (vec![0.0; METER * lens.len()], vec![0.0; 2 * BINS]);
        g.run(|s| fill_grain(s, &lens, 2, blk), &mut m, &mut mag);
        for (ch, &n) in lens.iter().enumerate() {
            let mut o = [0.0; 2];
            plain[ch].run(&noise(n, 1000 * blk + ch as u32 + 1), n, &mut o);
            assert!((m[METER * ch] - o[0]).abs() <= 1e-4 * (1.0 + o[0]), "ch {ch}: {} vs {}", m[METER * ch], o[0]);
            assert_eq!(m[METER * ch + 1], o[1]);
            // the true peak is never below the sample peak
            assert!(m[METER * ch + 2] >= m[METER * ch + 1]);
        }
        let mut want = vec![0.0; BINS];
        cpu::stft_mag(&noise(FRAME, 78 + blk), 1, FRAME, &mut want);
        assert_eq!(&mag[BINS..], &want[..]);
    }
    assert_eq!(SLOT, FRAME);
}

/// √2 sin(πn/2 + π/4): samples at ±1.0 (0 dBFS), the crest between them at +3.01 dB. Why: the done-when of XTM#116.
fn quarter(n: usize) -> Vec<f32> {
    (0..n).map(|i| (2f64.sqrt() * (std::f64::consts::FRAC_PI_2 * i as f64 + std::f64::consts::FRAC_PI_4).sin()) as f32).collect()
}

/// Runs `quarter` through a grain path, 960 samples a grain on 2 channels: gives (sample peak dBFS, true peak dBTP)
/// of the last grain.
fn quarter_through(mut run: impl FnMut(&dyn Fn(&mut dyn GrainSink), &mut [f32])) -> (f64, f64) {
    let x = quarter(4 * 960);
    let mut m = vec![0.0; METER * 2];
    for g in 0..4 {
        let part = &x[g * 960..(g + 1) * 960];
        run(&|s: &mut dyn GrainSink| {
            for ch in 0..2 {
                s.set_len(ch, 960);
                s.meter(ch, 0, part);
            }
        }, &mut m);
    }
    (20.0 * (m[1] as f64).log10(), 20.0 * (m[2] as f64).log10())
}

#[test]
fn cpu_grain_true_peak_of_a_quarter_rate_sine_is_plus_3_dbtp() {
    let mut g = cpu::Grain::new(2, 0, 48_000.0);
    let (sp, tp) = quarter_through(|f, m| g.run(|s| f(s), m, &mut []));
    assert!(sp.abs() <= 0.1, "sample peak {sp}");
    assert!((tp - 3.0).abs() <= 0.1, "true peak {tp}");
}

#[cfg(feature = "gpu")]
mod gpu {
    use super::*;
    use wbs_gpu::gpu::{Gpu, GrainPlan, MeterPlan, MixPlan, StftPlan};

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

    #[test]
    fn gpu_grain_true_peak_of_a_quarter_rate_sine_is_plus_3_dbtp() {
        let Some(g) = gpu() else { return };
        let mut p = GrainPlan::new(&g, 2, 0, 48_000.0);
        let (sp, tp) = quarter_through(|f, m| p.run(|s| f(s), m, &mut []));
        assert!(sp.abs() <= 0.1, "sample peak {sp}");
        assert!((tp - 3.0).abs() <= 0.1, "true peak {tp}");
    }

    #[test]
    fn gpu_grain_is_the_cpu_grain_grain_after_grain() {
        let Some(g) = gpu() else { return };
        let lens: Vec<usize> = (0..203).map(|i| [960, 1024, 0, 899, 961][i % 5]).collect();
        let (c, s) = (lens.len(), 9);
        let mut a = cpu::Grain::new(c, s, 48_000.0);
        let mut b = GrainPlan::new(&g, c, s, 48_000.0);
        for blk in 0..4 {
            let (mut ma, mut mb) = (vec![0.0; METER * c], vec![0.0; METER * c]);
            let (mut sa, mut sb) = (vec![0.0; s * BINS], vec![0.0; s * BINS]);
            a.run(|x| fill_grain(x, &lens, s, blk), &mut ma, &mut sa);
            b.run(|x| fill_grain(x, &lens, s, blk), &mut mb, &mut sb);
            close(&mb, &ma, 1e-3);
            close(&sb, &sa, 1e-3);
        }
    }
}
