// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The CPU (Central Processing Unit) kernels give known answers; with the `gpu` feature, the GPU (Graphics Processing
//! Unit) kernels give the CPU answers.
//!
//! Why: a GPU kernel is only of use if it sounds and reads like the CPU path. The GPU tests pass over (and say so)
//! on a machine without a GPU, as the fallback would.

use wbs_gpu::{cpu, frames_in, GrainSink, BINS, FRAME, HOP, METER, SLOT};

/// A sine of `frequency` hertz at `amplitude`, `length` samples at 48 kilohertz, starting at phase `phase`.
fn sine(frequency: f32, amplitude: f32, length: usize, phase: f32) -> Vec<f32> {
    (0..length).map(|sample| amplitude * (2.0 * std::f32::consts::PI * frequency * sample as f32 / 48_000.0 + phase).sin()).collect()
}

/// A repeatable noise in −1 … 1. Why: tests without a random crate.
fn noise(length: usize, mut seed: u32) -> Vec<f32> {
    (0..length)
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
    let (input_count, output_count, block_samples) = (3, 2, 8);
    // input number `input` is all (input + 1)
    let inputs: Vec<f32> = (0..input_count * block_samples).map(|sample| (sample / block_samples + 1) as f32).collect();
    let gains = vec![1.0, 0.0, 0.5, 0.0, 2.0, 0.0];
    let mut outputs = vec![0.0; output_count * block_samples];
    cpu::mix(&gains, &inputs, &mut outputs, input_count, output_count, block_samples);
    assert!(outputs[..block_samples].iter().all(|value| (*value - 2.5).abs() < 1e-6), "{outputs:?}");
    assert!(outputs[block_samples..].iter().all(|value| (*value - 4.0).abs() < 1e-6), "{outputs:?}");
}

#[test]
fn stft_puts_a_bin_centred_sine_in_its_bin() {
    let bin = 64; // 3 kilohertz at 48 kilohertz / 1024
    let frequency = bin as f32 * 48_000.0 / FRAME as f32;
    let length = FRAME + 3 * HOP;
    let samples = sine(frequency, 1.0, length, 0.0);
    let frames = frames_in(length);
    assert_eq!(frames, 4);
    let mut magnitudes = vec![0.0; frames * BINS];
    cpu::stft_magnitude(&samples, 1, length, &mut magnitudes);
    for frame in 0..frames {
        let frame_bins = &magnitudes[frame * BINS..(frame + 1) * BINS];
        let top = (0..BINS).max_by(|first, second| frame_bins[*first].total_cmp(&frame_bins[*second])).unwrap();
        assert_eq!(top, bin);
        // Hann: a sine of amplitude 1 gives N/4 in its bin
        assert!((frame_bins[bin] - FRAME as f32 / 4.0).abs() < 1.0, "{}", frame_bins[bin]);
    }
}

#[test]
fn meter_reads_a_997_hertz_full_scale_sine_at_minus_3_loudness_units() {
    let sample_rate = 48_000.0;
    let samples = sine(997.0, 1.0, 48_000, 0.0);
    let mut meter = cpu::Meter::new(1, sample_rate);
    let mut out = [0.0; 2];
    let (mut sum_of_squares, mut sample_count) = (0.0f64, 0usize);
    for (block_index, block) in samples.chunks(480).enumerate() {
        meter.run(block, 480, &mut out);
        if block_index >= 20 {
            // after the filters settle
            sum_of_squares += out[0] as f64;
            sample_count += 480;
        }
    }
    let loudness = -0.691 + 10.0 * (sum_of_squares / sample_count as f64).log10();
    assert!((loudness + 3.01).abs() < 0.05, "{loudness}");
    assert!((out[1] - 1.0).abs() < 1e-3);
}


/// Fills a grain: channel `channel` gets `lengths[channel]` samples of its own noise, window `window_index` the noise
/// of channel `window_index`.
fn fill_grain(sink: &mut dyn GrainSink, lengths: &[usize], window_count: usize, grain_index: u32) {
    for (channel, &sample_count) in lengths.iter().enumerate() {
        sink.set_length(channel, sample_count);
        let samples = noise(sample_count, 1000 * grain_index + channel as u32 + 1);
        // in two pieces, as a ring that wraps gives them
        let split = sample_count / 3;
        sink.meter(channel, 0, &samples[..split]);
        sink.meter(channel, split, &samples[split..]);
    }
    for window_index in 0..window_count {
        sink.window(window_index, 0, &noise(FRAME, 77 + window_index as u32 + grain_index));
    }
}

#[test]
fn cpu_grain_meters_each_channel_over_its_own_samples_only() {
    // a channel with some new samples in a grain reads as the plain meter over those samples
    let lengths = [960usize, 0, 1024, 17];
    let mut grain = cpu::Grain::new(lengths.len(), 2, 48_000.0);
    let mut plain: Vec<cpu::Meter> = (0..lengths.len()).map(|_| cpu::Meter::new(1, 48_000.0)).collect();
    for grain_index in 0..3 {
        let (mut meters, mut magnitudes) = (vec![0.0; METER * lengths.len()], vec![0.0; 2 * BINS]);
        grain.run(|sink| fill_grain(sink, &lengths, 2, grain_index), &mut meters, &mut magnitudes);
        for (channel, &sample_count) in lengths.iter().enumerate() {
            let mut plain_out = [0.0; 2];
            plain[channel].run(&noise(sample_count, 1000 * grain_index + channel as u32 + 1), sample_count, &mut plain_out);
            assert!(
                (meters[METER * channel] - plain_out[0]).abs() <= 1e-4 * (1.0 + plain_out[0]),
                "ch {channel}: {} vs {}",
                meters[METER * channel],
                plain_out[0]
            );
            assert_eq!(meters[METER * channel + 1], plain_out[1]);
            // the true peak is never below the sample peak
            assert!(meters[METER * channel + 2] >= meters[METER * channel + 1]);
        }
        let mut want = vec![0.0; BINS];
        cpu::stft_magnitude(&noise(FRAME, 78 + grain_index), 1, FRAME, &mut want);
        assert_eq!(&magnitudes[BINS..], &want[..]);
    }
    assert_eq!(SLOT, FRAME);
}

/// √2 sin(π × sample / 2 + π/4): samples at ±1.0 (0 dBFS (decibels relative to Full Scale)), the crest between them at
/// +3.01 decibels. Why: the done-when of XTM (Ward-Beck XTM console) #116.
fn quarter(sample_count: usize) -> Vec<f32> {
    (0..sample_count)
        .map(|sample| (2f64.sqrt() * (std::f64::consts::FRAC_PI_2 * sample as f64 + std::f64::consts::FRAC_PI_4).sin()) as f32)
        .collect()
}

/// Runs `quarter` through a grain path, 960 samples a grain on 2 channels: gives (sample peak dBFS, true peak in
/// decibels) of the last grain.
fn quarter_through(mut run: impl FnMut(&dyn Fn(&mut dyn GrainSink), &mut [f32])) -> (f64, f64) {
    let samples = quarter(4 * 960);
    let mut meters = vec![0.0; METER * 2];
    for grain_index in 0..4 {
        let part = &samples[grain_index * 960..(grain_index + 1) * 960];
        run(
            &|sink: &mut dyn GrainSink| {
                for channel in 0..2 {
                    sink.set_length(channel, 960);
                    sink.meter(channel, 0, part);
                }
            },
            &mut meters,
        );
    }
    (20.0 * (meters[1] as f64).log10(), 20.0 * (meters[2] as f64).log10())
}

#[test]
fn cpu_grain_true_peak_of_a_quarter_rate_sine_is_plus_3_decibels_true_peak() {
    let mut grain = cpu::Grain::new(2, 0, 48_000.0);
    let (sample_peak, true_peak) = quarter_through(|fill, meters| grain.run(|sink| fill(sink), meters, &mut []));
    assert!(sample_peak.abs() <= 0.1, "sample peak {sample_peak}");
    assert!((true_peak - 3.0).abs() <= 0.1, "true peak {true_peak}");
}

#[cfg(feature = "gpu")]
mod gpu {
    use super::*;
    use wbs_gpu::gpu::{Gpu, GrainPlan, MeterPlan, MixPlan, StftPlan};

    fn gpu() -> Option<Gpu> {
        let device = Gpu::new();
        if device.is_none() {
            eprintln!("no GPU adapter: the GPU tests pass over (the CPU path is the fallback)");
        }
        device
    }

    fn close(got: &[f32], want: &[f32], tolerance: f32) {
        assert_eq!(got.len(), want.len());
        let worst = got.iter().zip(want).map(|(got_value, want_value)| (got_value - want_value).abs() / (1.0 + want_value.abs())).fold(0.0, f32::max);
        assert!(worst < tolerance, "worst relative error {worst}");
    }

    #[test]
    fn gpu_mix_is_the_cpu_mix() {
        let Some(device) = gpu() else { return };
        let (input_count, output_count, block_samples) = (70, 33, 48);
        let inputs = noise(input_count * block_samples, 7);
        let gains: Vec<f32> = noise(input_count * output_count, 9).iter().map(|value| if *value > 0.5 { *value } else { 0.0 }).collect();
        let (mut cpu_out, mut gpu_out) = (vec![0.0; output_count * block_samples], vec![0.0; output_count * block_samples]);
        cpu::mix(&gains, &inputs, &mut cpu_out, input_count, output_count, block_samples);
        let plan = MixPlan::new(&device, input_count, output_count, block_samples);
        plan.set_gains(&gains);
        plan.run(&inputs, &mut gpu_out);
        close(&gpu_out, &cpu_out, 1e-5);
    }

    #[test]
    fn gpu_stft_is_the_cpu_stft() {
        let Some(device) = gpu() else { return };
        let (channel_count, frames) = (5, 3);
        let length = FRAME + HOP * (frames - 1);
        let samples = noise(channel_count * length, 3);
        let (mut cpu_out, mut gpu_out) = (vec![0.0; channel_count * frames * BINS], vec![0.0; channel_count * frames * BINS]);
        cpu::stft_magnitude(&samples, channel_count, length, &mut cpu_out);
        StftPlan::new(&device, channel_count, frames).run(&samples, &mut gpu_out);
        close(&gpu_out, &cpu_out, 1e-3);
    }

    #[test]
    fn gpu_meter_is_the_cpu_meter_block_after_block() {
        let Some(device) = gpu() else { return };
        let (channel_count, block_samples) = (130, 240);
        let mut meter = cpu::Meter::new(channel_count, 48_000.0);
        let plan = MeterPlan::new(&device, channel_count, block_samples, 48_000.0);
        for block_index in 0..5 {
            let samples = noise(channel_count * block_samples, 11 + block_index);
            let (mut cpu_out, mut gpu_out) = (vec![0.0; 2 * channel_count], vec![0.0; 2 * channel_count]);
            meter.run(&samples, block_samples, &mut cpu_out);
            plan.run(&samples, &mut gpu_out);
            close(&gpu_out, &cpu_out, 1e-3);
        }
    }

    #[test]
    fn gpu_grain_true_peak_of_a_quarter_rate_sine_is_plus_3_decibels_true_peak() {
        let Some(device) = gpu() else { return };
        let mut plan = GrainPlan::new(&device, 2, 0, 48_000.0);
        let (sample_peak, true_peak) = quarter_through(|fill, meters| plan.run(|sink| fill(sink), meters, &mut []));
        assert!(sample_peak.abs() <= 0.1, "sample peak {sample_peak}");
        assert!((true_peak - 3.0).abs() <= 0.1, "true peak {true_peak}");
    }

    #[test]
    fn gpu_grain_is_the_cpu_grain_grain_after_grain() {
        let Some(device) = gpu() else { return };
        let lengths: Vec<usize> = (0..203).map(|channel| [960, 1024, 0, 899, 961][channel % 5]).collect();
        let (meter_channels, spectrum_windows) = (lengths.len(), 9);
        let mut cpu_grain = cpu::Grain::new(meter_channels, spectrum_windows, 48_000.0);
        let mut gpu_grain = GrainPlan::new(&device, meter_channels, spectrum_windows, 48_000.0);
        for grain_index in 0..4 {
            let (mut cpu_meters, mut gpu_meters) = (vec![0.0; METER * meter_channels], vec![0.0; METER * meter_channels]);
            let (mut cpu_spectra, mut gpu_spectra) = (vec![0.0; spectrum_windows * BINS], vec![0.0; spectrum_windows * BINS]);
            cpu_grain.run(|sink| fill_grain(sink, &lengths, spectrum_windows, grain_index), &mut cpu_meters, &mut cpu_spectra);
            gpu_grain.run(|sink| fill_grain(sink, &lengths, spectrum_windows, grain_index), &mut gpu_meters, &mut gpu_spectra);
            close(&gpu_meters, &cpu_meters, 1e-3);
            close(&gpu_spectra, &cpu_spectra, 1e-3);
        }
    }
}
