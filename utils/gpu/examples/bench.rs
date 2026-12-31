// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The bench: the Tap's CPU (Central Processing Unit) DSP (Digital Signal Processing) against the GPU (Graphics
//! Processing Unit) kernels, at the sizes of a real plant, with the transfer included.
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
#[path = "../../../modules/SUB MODULE - MXL-Explorer.WBSps.ca/rust/src/loudness.rs"]
mod loudness;
// loudness.rs keeps a true peak interpolator for each channel (XTM (Ward-Beck XTM console) #116)
#[path = "../../../modules/SUB MODULE - MXL-Explorer.WBSps.ca/rust/src/truepeak.rs"]
mod truepeak;
#[allow(dead_code)]
#[path = "../../../apps/router/src/mix.rs"]
mod router_mix;

const SAMPLE_RATE: f64 = 48_000.0;

/// CPU time of this process (all threads), seconds. Why: the GPU driver works in threads of its own.
fn process_cpu_seconds() -> f64 {
    let mut time = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    // SAFETY: clock_gettime writes the timespec that we own.
    unsafe { libc::clock_gettime(libc::CLOCK_PROCESS_CPUTIME_ID, &mut time) };
    time.tv_sec as f64 + time.tv_nsec as f64 * 1e-9
}

/// A repeatable noise. Why: realistic signal without a random crate.
fn noise(length: usize, mut seed: u32) -> Vec<f32> {
    (0..length)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            (seed as f32 / u32::MAX as f32 * 2.0 - 1.0) * 0.25
        })
        .collect()
}

/// The times of one measured call, in seconds.
struct Timing {
    /// the median wall time
    median: f64,
    /// the 99th percentile wall time
    percentile_99: f64,
    /// the mean CPU time
    cpu: f64,
}

/// Runs `call` repeatedly (warm-up first) for about `budget` seconds; gives the wall median / 99th percentile of one
/// call (seconds) and the mean CPU time of one call (seconds).
fn measure(budget: f64, mut call: impl FnMut()) -> Timing {
    for _ in 0..3 {
        call();
    }
    let (mut wall_times, cpu_at_start, start) = (Vec::new(), process_cpu_seconds(), Instant::now());
    while (start.elapsed().as_secs_f64() < budget || wall_times.len() < 20) && wall_times.len() < 5000 {
        let call_start = Instant::now();
        call();
        wall_times.push(call_start.elapsed().as_secs_f64());
    }
    let cpu = (process_cpu_seconds() - cpu_at_start) / wall_times.len() as f64;
    wall_times.sort_by(f64::total_cmp);
    let quantile = |fraction: f64| wall_times[((wall_times.len() as f64 * fraction) as usize).min(wall_times.len() - 1)];
    Timing { median: quantile(0.5), percentile_99: quantile(0.99), cpu }
}

/// One row of a table: block length `block_seconds` (seconds), `channels` channels processed per call.
fn row(kernel: &str, size: &str, path: &str, timing: &Timing, block_seconds: f64, channels: usize) {
    let million_channel_samples = channels as f64 * block_seconds * SAMPLE_RATE / timing.median / 1e6; // a second
    println!(
        "| {kernel} | {size} | {path} | {:.3} | {:.3} | {:.1} | {:.1} | {:.0} |",
        timing.median * 1e3,
        timing.percentile_99 * 1e3,
        timing.cpu / block_seconds * 100.0,
        block_seconds / timing.percentile_99,
        million_channel_samples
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
    let block_samples = 48;
    for module in wbs_inserts::MODULES {
        let Some(mut insert) = wbs_inserts::InsertSlot::new(module.id) else { continue };
        // switch the module in if it has an in / insert key
        if let Some(settings) = insert.dsp.settings().as_object() {
            let mut switched_on = serde_json::Map::new();
            for key in ["insert", "in", "on", "enable", "enabled", "nr"] {
                if settings.get(key).is_some_and(|value| value.is_boolean()) {
                    switched_on.insert(key.into(), serde_json::Value::Bool(true));
                }
            }
            let _ = insert.dsp.set(&switched_on);
        }
        let (mut left, mut right) = (noise(block_samples, 1), noise(block_samples, 2));
        let (key_left, key_right) = (noise(block_samples, 3), noise(block_samples, 4));
        let keyed = insert.dsp.keyed();
        let timing = measure(budget, || {
            let mut channels: [&mut [f32]; 2] = [&mut left, &mut right];
            if keyed {
                insert.dsp.process_keyed(48_000, &mut channels, &[&key_left, &key_right]);
            } else {
                insert.dsp.process(48_000, &mut channels);
            }
        });
        let percent = timing.cpu / 0.001 * 100.0;
        println!(
            "| {} {} | {:.1} | {:.1} | {:.2} | {:.0} |",
            module.id,
            module.name,
            timing.median * 1e6,
            timing.percentile_99 * 1e6,
            percent,
            100.0 / percent.max(1e-9)
        );
    }
}

fn mix(gpu: &Gpu, budget: f64, quick: bool) {
    header("Mix matrix: N inputs × N outputs (dense on the GPU; 8 crosspoints per output on the CPU sparse paths)");
    let sizes: &[usize] = if quick { &[256] } else { &[64, 256, 1024] };
    for &channel_count in sizes {
        for &block_samples in &[48usize, 240, 960] {
            let block_seconds = block_samples as f64 / SAMPLE_RATE;
            let size = format!("{channel_count}×{channel_count}, {} ms", block_samples * 1000 / 48_000);
            let inputs = noise(channel_count * block_samples, 5);
            // dense gains (every crosspoint) and sparse gains (8 per output, the intercom / router density)
            let dense: Vec<f32> = noise(channel_count * channel_count, 6);
            let mut sparse = vec![0f32; channel_count * channel_count];
            for output in 0..channel_count {
                for source in 0..8 {
                    sparse[output * channel_count + (output * 7 + source * 13) % channel_count] = 0.5;
                }
            }
            let mut outputs = vec![0f32; channel_count * block_samples];
            if channel_count <= 256 || block_samples <= 240 {
                let timing = measure(budget, || cpu::mix(&dense, &inputs, &mut outputs, channel_count, channel_count, block_samples));
                row("mix", &size, "CPU dense (every crosspoint)", &timing, block_seconds, channel_count);
            }
            // Microcom `Dest::mix`: per output, the sum of its sources × gain (modules/SUB MODULE - COMS.WBSps.ca/SUB MODULE - Microcom-Simulator/rust/src/mix.rs:61)
            let destinations: Vec<Vec<(usize, f32)>> = (0..channel_count)
                .map(|output| (0..8).map(|source| ((output * 7 + source * 13) % channel_count, 0.5f32)).collect())
                .collect();
            let timing = measure(budget, || {
                for (output, destination) in destinations.iter().enumerate() {
                    let out = &mut outputs[output * block_samples..(output + 1) * block_samples];
                    out.fill(0.0);
                    for &(source, gain) in destination {
                        for (mixed, sample) in out.iter_mut().zip(&inputs[source * block_samples..(source + 1) * block_samples]) {
                            *mixed += sample * gain;
                        }
                    }
                }
            });
            row("mix", &size, "CPU sparse, 8 per output (Microcom Dest::mix)", &timing, block_seconds, channel_count);
            // the router's unity sum (apps/router/src/mix.rs): each output the sum of 8 mono inputs, f64 accumulator
            let planar: Vec<Vec<Vec<f32>>> =
                (0..channel_count).map(|input| vec![inputs[input * block_samples..(input + 1) * block_samples].to_vec()]).collect();
            let mut mixed_output = Vec::new();
            let timing = measure(budget, || {
                for destination in &destinations {
                    // the router hands mix_into the routed inputs of one output
                    let routed: Vec<&Vec<Vec<f32>>> = destination.iter().map(|&(source, _)| &planar[source]).collect();
                    router_sum(&routed, block_samples, &mut mixed_output);
                }
            });
            row("mix", &size, "CPU sparse, 8 per output (router mix_into)", &timing, block_seconds, channel_count);
            let plan = MixPlan::new(gpu, channel_count, channel_count, block_samples);
            plan.set_gains(&dense);
            let timing = measure(budget, || plan.run(&inputs, &mut outputs));
            row("mix", &size, "GPU dense, transfer included", &timing, block_seconds, channel_count);
            let timing = measure(budget, || plan.run_resident());
            row("mix", &size, "GPU dense, kernel + wait only", &timing, block_seconds, channel_count);
        }
    }
}

/// The router's sum for one output from its routed inputs (`router_mix::mix_into` takes owned inputs; this gives it
/// borrowed ones): the same clear and the same f64 sum, without a copy of the inputs.
fn router_sum(routed: &[&Vec<Vec<f32>>], block_samples: usize, mixed_output: &mut Vec<Vec<f64>>) {
    router_mix::mix_into(&[], 1, block_samples, mixed_output);
    for input in routed {
        for (output_channel, input_channel) in mixed_output.iter_mut().zip(input.iter()) {
            for (mixed, sample) in output_channel.iter_mut().zip(input_channel) {
                *mixed += f64::from(*sample);
            }
        }
    }
}

fn stft(gpu: &Gpu, budget: f64, quick: bool) {
    header("STFT magnitude: 1024-point frames, hop 256, Hann, 513 bins (frames per call = one block's hops)");
    let sizes: &[usize] = if quick { &[256] } else { &[64, 256, 1024] };
    for &channel_count in sizes {
        for &(block_samples, frames) in &[(48usize, 1usize), (240, 1), (960, 4)] {
            let block_seconds = block_samples as f64 / SAMPLE_RATE;
            let size = format!("{channel_count} ch, {} ms ({frames} frame{})", block_samples * 1000 / 48_000, if frames > 1 { "s" } else { "" });
            let length = FRAME + HOP * (frames - 1);
            let samples = noise(channel_count * length, 8);
            let mut magnitudes = vec![0f32; channel_count * frames * BINS];
            // a 1 millisecond block has a new frame only every 5.3 blocks: the cost per block is a fifth of one frame
            let per_block = if block_samples < HOP { block_samples as f64 / HOP as f64 } else { 1.0 };
            let timing = measure(budget, || {
                cpu::stft_magnitude(&samples, channel_count, length, &mut magnitudes);
            });
            row("stft", &size, "CPU (radix-2, as M466S)", &scale(timing, per_block), block_seconds, channel_count);
            // the best CPU FFT (Fast Fourier Transform) (rustfft: AVX (Advanced Vector Extensions) on this CPU), planned
            // once
            let plan = rustfft::FftPlanner::<f32>::new().plan_fft_forward(FRAME);
            let window = cpu::hann();
            let mut spectrum = vec![rustfft::num_complex::Complex32::new(0.0, 0.0); FRAME];
            let mut scratch = vec![rustfft::num_complex::Complex32::new(0.0, 0.0); plan.get_inplace_scratch_len()];
            let timing = measure(budget, || {
                for channel in 0..channel_count {
                    for frame in 0..frames {
                        let source = &samples[channel * length + frame * HOP..channel * length + frame * HOP + FRAME];
                        for point in 0..FRAME {
                            spectrum[point] = rustfft::num_complex::Complex32::new(source[point] * window[point], 0.0);
                        }
                        plan.process_with_scratch(&mut spectrum, &mut scratch);
                        let frame_magnitudes = &mut magnitudes[(channel * frames + frame) * BINS..(channel * frames + frame + 1) * BINS];
                        for bin in 0..BINS {
                            frame_magnitudes[bin] = spectrum[bin].norm();
                        }
                    }
                }
            });
            row("stft", &size, "CPU rustfft (AVX), one core", &scale(timing, per_block), block_seconds, channel_count);
            let gpu_plan = StftPlan::new(gpu, channel_count, frames);
            let timing = measure(budget, || gpu_plan.run(&samples, &mut magnitudes));
            row("stft", &size, "GPU, transfer included", &scale(timing, per_block), block_seconds, channel_count);
            let timing = measure(budget, || gpu_plan.run_resident());
            row("stft", &size, "GPU, kernel + wait only", &scale(timing, per_block), block_seconds, channel_count);
        }
        // the whole M466S noise reduction (frame, gains, inverse FFT, overlap-add) on all channels, 20 millisecond blocks
        let block_samples = 960;
        let mut insert = wbs_inserts::InsertSlot::new("M466S").unwrap();
        let mut channel_buffers: Vec<Vec<f32>> = (0..channel_count).map(|channel| noise(block_samples, 20 + channel as u32)).collect();
        let timing = measure(budget, || {
            let mut channels: Vec<&mut [f32]> = channel_buffers.iter_mut().map(|buffer| buffer.as_mut_slice()).collect();
            insert.dsp.process(48_000, &mut channels);
        });
        row("M466S NR", &format!("{channel_count} ch, 20 ms"), "CPU (the Tap's insert)", &timing, block_samples as f64 / SAMPLE_RATE, channel_count);
    }
}

/// Scales the time of one call by `share` (the share of a call that one block needs). Why: an STFT (Short-Time Fourier
/// Transform) of a 1 millisecond block runs one frame every 5.3 blocks.
fn scale(timing: Timing, share: f64) -> Timing {
    Timing { median: timing.median * share, percentile_99: timing.percentile_99 * share, cpu: timing.cpu * share }
}

fn meter(gpu: &Gpu, budget: f64, quick: bool) {
    header("Meter: K-weighting + Σy² + peak per channel (stereo flows: channels = 2 × flows)");
    let sizes: &[usize] = if quick { &[256] } else { &[64, 256, 1024, 4096] };
    for &channel_count in sizes {
        for &block_samples in &[48usize, 240, 960] {
            let block_seconds = block_samples as f64 / SAMPLE_RATE;
            let size = format!("{channel_count} ch, {} ms", block_samples * 1000 / 48_000);
            let samples = noise(channel_count * block_samples, 9);
            // the MXL (Media eXchange Layer) Explorer meter: one Loudness per stereo flow, f64 biquads (loudness.rs)
            let mut meters: Vec<loudness::Loudness> = (0..channel_count / 2).map(|_| loudness::Loudness::new(SAMPLE_RATE, 2)).collect();
            let flows: Vec<Vec<Vec<f32>>> = (0..channel_count / 2)
                .map(|flow| {
                    vec![
                        samples[2 * flow * block_samples..(2 * flow + 1) * block_samples].to_vec(),
                        samples[(2 * flow + 1) * block_samples..(2 * flow + 2) * block_samples].to_vec(),
                    ]
                })
                .collect();
            let timing = measure(budget, || {
                for (flow_meter, planar) in meters.iter_mut().zip(&flows) {
                    flow_meter.feed(planar);
                }
            });
            row("meter", &size, "CPU f64 (MXL-Explorer loudness.rs)", &timing, block_seconds, channel_count);
            let mut cpu_meter = cpu::Meter::new(channel_count, SAMPLE_RATE);
            let mut out = vec![0f32; 2 * channel_count];
            let timing = measure(budget, || cpu_meter.run(&samples, block_samples, &mut out));
            row("meter", &size, "CPU f32 (wbs-gpu cpu::Meter)", &timing, block_seconds, channel_count);
            let plan = MeterPlan::new(gpu, channel_count, block_samples, SAMPLE_RATE);
            let timing = measure(budget, || plan.run(&samples, &mut out));
            row("meter", &size, "GPU, transfer included", &timing, block_seconds, channel_count);
            let timing = measure(budget, || plan.run_resident());
            row("meter", &size, "GPU, kernel + wait only", &timing, block_seconds, channel_count);
        }
    }
}

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let quick = arguments.iter().any(|argument| argument == "--quick");
    let what = arguments.iter().find(|argument| !argument.starts_with("--")).cloned().unwrap_or_else(|| "all".into());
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
