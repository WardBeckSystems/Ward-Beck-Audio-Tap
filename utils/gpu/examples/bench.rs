// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The bench: the Tap's CPU DSP against the GPU kernels, at the sizes of a real plant, with the transfer included.
//!
//! Usage (with the gpu feature; run it niced, it is not the audio path):
//!
//!   nice -n 19 cargo run --release --features gpu --example bench -- [inserts|mix|stft|meter|all] [--quick]
//!
//! Each line gives, for one kernel and one size: the wall time of one call (p50, p99), the CPU time of the calling
//! process for one call (the driver threads included), "CPU %" = that CPU time over the block's length (the share of
//! one core the job needs in real time), and the real-time margin (block length / p99).
//!
//! CPU references are the Tap's own code: the insert DSP of Ward-Beck-Plugin-Core (wbs-inserts, as the FILTERS /
//! COMPRESSOR / ECHO racks run it), the BS.1770 meter of MXL-Explorer (loudness.rs, included as it is), the router's
//! sum (apps/router/src/mix.rs, included as it is) and the intercom's sparse mix (Microcom `Dest::mix`, the same loop).
//!
//! Why: docs/GPU.md needs measured numbers from this machine, not a guess.

use std::time::Instant;
use wbs_gpu::gpu::{Gpu, MeterPlan, MixPlan, StftPlan};
use wbs_gpu::{cpu, BINS, FRAME, HOP};

#[allow(dead_code)]
#[path = "../../../modules/MXL-Explorer.WBSps.ca/rust/src/loudness.rs"]
mod loudness;
// loudness.rs keeps a true peak interpolator for each channel (XTM#116)
#[path = "../../../modules/MXL-Explorer.WBSps.ca/rust/src/truepeak.rs"]
mod truepeak;
#[allow(dead_code)]
#[path = "../../../apps/router/src/mix.rs"]
mod router_mix;

const FS: f64 = 48_000.0;

/// CPU time of this process (all threads), seconds. Why: the GPU driver works in threads of its own.
fn proc_cpu() -> f64 {
    let mut ts = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: clock_gettime writes the timespec that we own.
    unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut ts) };
    ts.tv_sec as f64 + ts.tv_nsec as f64 * 1e-9
}

/// A repeatable noise. Why: realistic signal without a random crate.
fn noise(len: usize, mut seed: u32) -> Vec<f32> {
    (0..len)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed as f32 / u32::MAX as f32 * 2.0 - 1.0) * 0.25
        })
        .collect()
}

struct Stat {
    p50: f64,
    p99: f64,
    cpu: f64,
}

/// Runs `f` repeatedly (warm-up first) for about `budget` seconds; gives the wall p50 / p99 of one call (s) and the
/// mean CPU time of one call (s).
fn measure(budget: f64, mut f: impl FnMut()) -> Stat {
    for _ in 0..3 {
        f();
    }
    let (mut w, c0, start) = (Vec::new(), proc_cpu(), Instant::now());
    while (start.elapsed().as_secs_f64() < budget || w.len() < 20) && w.len() < 5000 {
        let t = Instant::now();
        f();
        w.push(t.elapsed().as_secs_f64());
    }
    let cpu = (proc_cpu() - c0) / w.len() as f64;
    w.sort_by(f64::total_cmp);
    let q = |p: f64| w[((w.len() as f64 * p) as usize).min(w.len() - 1)];
    Stat { p50: q(0.5), p99: q(0.99), cpu }
}

/// One row of a table: block length `blk` (s), `chans` channels processed per call.
fn row(kernel: &str, size: &str, path: &str, s: &Stat, blk: f64, chans: usize) {
    let mch = chans as f64 * blk * FS / s.p50 / 1e6; // million channel-samples per second
    println!(
        "| {kernel} | {size} | {path} | {:.3} | {:.3} | {:.1} | {:.1} | {:.0} |",
        s.p50 * 1e3,
        s.p99 * 1e3,
        s.cpu / blk * 100.0,
        blk / s.p99,
        mch
    );
}

fn header(title: &str) {
    println!("\n### {title}\n");
    println!("| kernel | size | path | p50 ms | p99 ms | CPU % of 1 core | real-time margin (block / p99) | M ch-samples/s |");
    println!("|---|---|---|---|---|---|---|---|");
}

/// The insert DSP of the racks, per channel: the cost ranking of step 1. Why: these run on every insert of every flow.
fn inserts(budget: f64) {
    println!("\n### Insert DSP (wbs-inserts, as the racks run it): 2 channels, 48 kHz, 1 ms blocks\n");
    println!("| module | p50 µs / block | p99 µs / block | CPU % of 1 core per stereo insert | stereo inserts per core |");
    println!("|---|---|---|---|---|");
    let t = 48;
    for m in wbs_inserts::MODULES {
        let Some(mut ins) = wbs_inserts::Insert::new(m.id) else { continue };
        // switch the module in if it has an in / insert key
        if let Some(s) = ins.dsp.settings().as_object() {
            let mut on = serde_json::Map::new();
            for k in ["insert", "in", "on", "enable", "enabled", "nr"] {
                if s.get(k).is_some_and(|v| v.is_boolean()) {
                    on.insert(k.into(), serde_json::Value::Bool(true));
                }
            }
            let _ = ins.dsp.set(&on);
        }
        let (mut l, mut r) = (noise(t, 1), noise(t, 2));
        let (kl, kr) = (noise(t, 3), noise(t, 4));
        let keyed = ins.dsp.keyed();
        let s = measure(budget, || {
            let mut ch: [&mut [f32]; 2] = [&mut l, &mut r];
            if keyed {
                ins.dsp.process_keyed(48_000, &mut ch, &[&kl, &kr]);
            } else {
                ins.dsp.process(48_000, &mut ch);
            }
        });
        let pct = s.cpu / 0.001 * 100.0;
        println!("| {} {} | {:.1} | {:.1} | {:.2} | {:.0} |", m.id, m.name, s.p50 * 1e6, s.p99 * 1e6, pct, 100.0 / pct.max(1e-9));
    }
}

fn mix(gpu: &Gpu, budget: f64, quick: bool) {
    header("Mix matrix: N inputs × N outputs (dense on the GPU; 8 crosspoints per output on the CPU sparse paths)");
    let sizes: &[usize] = if quick { &[256] } else { &[64, 256, 1024] };
    for &n in sizes {
        for &t in &[48usize, 240, 960] {
            let blk = t as f64 / FS;
            let size = format!("{n}×{n}, {} ms", t * 1000 / 48_000);
            let x = noise(n * t, 5);
            // dense gains (every crosspoint) and sparse gains (8 per output, the intercom / router density)
            let dense: Vec<f32> = noise(n * n, 6);
            let mut sparse = vec![0f32; n * n];
            for o in 0..n {
                for j in 0..8 {
                    sparse[o * n + (o * 7 + j * 13) % n] = 0.5;
                }
            }
            let mut y = vec![0f32; n * t];
            if n <= 256 || t <= 240 {
                let s = measure(budget, || cpu::mix(&dense, &x, &mut y, n, n, t));
                row("mix", &size, "CPU dense (every crosspoint)", &s, blk, n);
            }
            // Microcom Dest::mix: per output, the sum of its sources × gain (modules/Microcom-Simulator/rust/src/mix.rs:61)
            let dests: Vec<Vec<(usize, f32)>> = (0..n).map(|o| (0..8).map(|j| ((o * 7 + j * 13) % n, 0.5f32)).collect()).collect();
            let s = measure(budget, || {
                for (o, d) in dests.iter().enumerate() {
                    let out = &mut y[o * t..(o + 1) * t];
                    out.fill(0.0);
                    for &(src, g) in d {
                        for (a, v) in out.iter_mut().zip(&x[src * t..(src + 1) * t]) {
                            *a += v * g;
                        }
                    }
                }
            });
            row("mix", &size, "CPU sparse, 8 per output (Microcom Dest::mix)", &s, blk, n);
            // the router's unity sum (apps/router/src/mix.rs): each output the sum of 8 mono inputs, f64 accumulator
            let planar: Vec<Vec<Vec<f32>>> = (0..n).map(|i| vec![x[i * t..(i + 1) * t].to_vec()]).collect();
            let mut buf = Vec::new();
            let s = measure(budget, || {
                for d in &dests {
                    // the router hands mix_into the routed inputs of one output
                    let routed: Vec<&Vec<Vec<f32>>> = d.iter().map(|&(s, _)| &planar[s]).collect();
                    router_sum(&routed, t, &mut buf);
                }
            });
            row("mix", &size, "CPU sparse, 8 per output (router mix_into)", &s, blk, n);
            let p = MixPlan::new(gpu, n, n, t);
            p.set_gains(&dense);
            let s = measure(budget, || p.run(&x, &mut y));
            row("mix", &size, "GPU dense, transfer included", &s, blk, n);
            let s = measure(budget, || p.run_resident());
            row("mix", &size, "GPU dense, kernel + wait only", &s, blk, n);
        }
    }
}

/// The router's sum for one output from its routed inputs (`router_mix::mix_into` takes owned inputs; this gives it
/// borrowed ones): the same clear and the same f64 sum, without a copy of the inputs.
fn router_sum(routed: &[&Vec<Vec<f32>>], t: usize, buf: &mut Vec<Vec<f64>>) {
    router_mix::mix_into(&[], 1, t, buf);
    for input in routed {
        for (d, s) in buf.iter_mut().zip(input.iter()) {
            for (o, v) in d.iter_mut().zip(s) {
                *o += f64::from(*v);
            }
        }
    }
}

fn stft(gpu: &Gpu, budget: f64, quick: bool) {
    header("STFT magnitude: 1024-point frames, hop 256, Hann, 513 bins (frames per call = one block's hops)");
    let sizes: &[usize] = if quick { &[256] } else { &[64, 256, 1024] };
    for &c in sizes {
        for &(t, frames) in &[(48usize, 1usize), (240, 1), (960, 4)] {
            let blk = t as f64 / FS;
            let size = format!("{c} ch, {} ms ({frames} frame{})", t * 1000 / 48_000, if frames > 1 { "s" } else { "" });
            let len = FRAME + HOP * (frames - 1);
            let x = noise(c * len, 8);
            let mut mag = vec![0f32; c * frames * BINS];
            // a 1 ms block has a new frame only every 5.3 blocks: the cost per block is a fifth of one frame
            let per_block = if t < HOP { t as f64 / HOP as f64 } else { 1.0 };
            let s = measure(budget, || {
                cpu::stft_mag(&x, c, len, &mut mag);
            });
            row("stft", &size, "CPU (radix-2, as M466S)", &scale(s, per_block), blk, c);
            // the best CPU FFT (rustfft: AVX on this CPU), planned once
            let plan = rustfft::FftPlanner::<f32>::new().plan_fft_forward(FRAME);
            let w = cpu::hann();
            let mut buf = vec![rustfft::num_complex::Complex32::new(0.0, 0.0); FRAME];
            let mut scratch = vec![rustfft::num_complex::Complex32::new(0.0, 0.0); plan.get_inplace_scratch_len()];
            let s = measure(budget, || {
                for ch in 0..c {
                    for f in 0..frames {
                        let src = &x[ch * len + f * HOP..ch * len + f * HOP + FRAME];
                        for i in 0..FRAME {
                            buf[i] = rustfft::num_complex::Complex32::new(src[i] * w[i], 0.0);
                        }
                        plan.process_with_scratch(&mut buf, &mut scratch);
                        let o = &mut mag[(ch * frames + f) * BINS..(ch * frames + f + 1) * BINS];
                        for k in 0..BINS {
                            o[k] = buf[k].norm();
                        }
                    }
                }
            });
            row("stft", &size, "CPU rustfft (AVX), one core", &scale(s, per_block), blk, c);
            let p = StftPlan::new(gpu, c, frames);
            let s = measure(budget, || p.run(&x, &mut mag));
            row("stft", &size, "GPU, transfer included", &scale(s, per_block), blk, c);
            let s = measure(budget, || p.run_resident());
            row("stft", &size, "GPU, kernel + wait only", &scale(s, per_block), blk, c);
        }
        // the whole M466S noise reduction (frame, gains, inverse FFT, overlap-add) on c channels, 20 ms blocks
        let t = 960;
        let mut ins = wbs_inserts::Insert::new("M466S").unwrap();
        let mut bufs: Vec<Vec<f32>> = (0..c).map(|i| noise(t, 20 + i as u32)).collect();
        let s = measure(budget, || {
            let mut ch: Vec<&mut [f32]> = bufs.iter_mut().map(|b| b.as_mut_slice()).collect();
            ins.dsp.process(48_000, &mut ch);
        });
        row("M466S NR", &format!("{c} ch, 20 ms"), "CPU (the Tap's insert)", &s, t as f64 / FS, c);
    }
}

/// Scales the time of one call by `k` (the share of a call that one block needs). Why: an STFT of a 1 ms block
/// runs one frame every 5.3 blocks.
fn scale(s: Stat, k: f64) -> Stat {
    Stat { p50: s.p50 * k, p99: s.p99 * k, cpu: s.cpu * k }
}

fn meter(gpu: &Gpu, budget: f64, quick: bool) {
    header("Meter: K-weighting + Σy² + peak per channel (stereo flows: channels = 2 × flows)");
    let sizes: &[usize] = if quick { &[256] } else { &[64, 256, 1024, 4096] };
    for &c in sizes {
        for &t in &[48usize, 240, 960] {
            let blk = t as f64 / FS;
            let size = format!("{c} ch, {} ms", t * 1000 / 48_000);
            let x = noise(c * t, 9);
            // the MXL-Explorer meter: one Loudness per stereo flow, f64 biquads (loudness.rs)
            let mut meters: Vec<loudness::Loudness> = (0..c / 2).map(|_| loudness::Loudness::new(FS, 2)).collect();
            let flows: Vec<Vec<Vec<f32>>> = (0..c / 2).map(|f| vec![x[2 * f * t..(2 * f + 1) * t].to_vec(), x[(2 * f + 1) * t..(2 * f + 2) * t].to_vec()]).collect();
            let s = measure(budget, || {
                for (m, p) in meters.iter_mut().zip(&flows) {
                    m.feed(p);
                }
            });
            row("meter", &size, "CPU f64 (MXL-Explorer loudness.rs)", &s, blk, c);
            let mut m = cpu::Meter::new(c, FS);
            let mut out = vec![0f32; 2 * c];
            let s = measure(budget, || m.run(&x, t, &mut out));
            row("meter", &size, "CPU f32 (wbs-gpu cpu::Meter)", &s, blk, c);
            let p = MeterPlan::new(gpu, c, t, FS);
            let s = measure(budget, || p.run(&x, &mut out));
            row("meter", &size, "GPU, transfer included", &s, blk, c);
            let s = measure(budget, || p.run_resident());
            row("meter", &size, "GPU, kernel + wait only", &s, blk, c);
        }
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let quick = args.iter().any(|a| a == "--quick");
    let what = args.iter().find(|a| !a.starts_with("--")).cloned().unwrap_or_else(|| "all".into());
    let budget = if quick { 0.3 } else { 0.8 };
    let all = what == "all";
    if all || what == "inserts" {
        inserts(budget);
    }
    if !(all || ["mix", "stft", "meter"].contains(&what.as_str())) {
        return;
    }
    let Some(gpu) = Gpu::new() else {
        println!("\nno GPU adapter: only the CPU path runs on this machine");
        return;
    };
    println!("\nGPU: {}", gpu.name);
    if all || what == "mix" {
        mix(&gpu, budget, quick);
    }
    if all || what == "stft" {
        stft(&gpu, budget, quick);
    }
    if all || what == "meter" {
        meter(&gpu, budget, quick);
    }
}
