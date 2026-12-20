// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! BS.1770 loudness of one flow from its grains: momentary (400 milliseconds), short-term (3 s) and integrated (gated).
//!
//! The K-weighting and the sums of squares come from the grain (wbs-gpu, on the GPU (Graphics Processing Unit) or the CPU (Central Processing Unit)). Here: the channel
//! weights, the 100 milliseconds blocks, the 400 milliseconds gating blocks (75 % overlap) and the two gates of the integrated loudness
//! (absolute −70 LUFS (Loudness Units relative to Full Scale), relative −10 LU). The gating blocks go into a histogram of 0.1 LU bins, so that a flow keeps
//! a fixed size whatever the length of the programme (no history of samples or blocks past 3 s).
//!
//! Why: GPU audit R.1 asks for the BS.1770 meters of 1,000 flows; BS.1770 is the K-weighting and the mean square
//! and, for the integrated loudness, the gating. The GPU does the per-sample work; this is a few additions a grain.

/// Bins of the gating histogram: −70 … +10 LUFS in 0.1 LU.
const HISTOGRAM_BINS: usize = 800;
const HISTOGRAM_LOWEST: f64 = -70.0;
const HISTOGRAM_STEP: f64 = 0.1;
/// 100 milliseconds blocks kept: 3 s for the short-term loudness.
const KEEP: usize = 30;

/// The channel weights of BS.1770 (table 3): 1.0 each; for 6 channels (L R C LFE (Low-Frequency Effects) Ls Rs) the LFE 0 and Ls, Rs 1.41.
/// Why: the same weights as the MXL-Explorer meter.
pub fn weights(channels: usize) -> Vec<f32> {
    if channels == 6 {
        vec![1.0, 1.0, 1.0, 0.0, 1.41, 1.41]
    } else {
        vec![1.0; channels]
    }
}

/// LUFS of a mean square. Why: BS.1770 (2): L = −0.691 + 10 log10(Σ G z).
pub fn lufs(mean_square: f64) -> f64 {
    if mean_square > 0.0 {
        -0.691 + 10.0 * mean_square.log10()
    } else {
        f64::NEG_INFINITY
    }
}

/// The loudness state of one flow. Why: each flow keeps its own blocks and its own histogram.
pub struct Loud {
    block: usize,
    accumulated: f64,
    frames: usize,
    blocks: [(f64, usize); KEEP],
    closed: usize,
    histogram: Vec<u32>,
}

impl Loud {
    /// A meter at `rate` hertz. Why: the block is 100 milliseconds of samples.
    pub fn new(rate: u32) -> Loud {
        Loud { block: (rate as usize / 10).max(1), accumulated: 0.0, frames: 0, blocks: [(0.0, 0); KEEP], closed: 0, histogram: Vec::new() }
    }

    /// Feeds one grain: `energy` = Σ over the channels of G × Σ y² (K-weighted), `n` new samples a channel.
    ///
    /// Why: a grain's samples go into the 100 milliseconds block that is open; a block closes when it holds 100 milliseconds.
    pub fn feed(&mut self, energy: f64, frames: usize) {
        if frames == 0 {
            return;
        }
        self.accumulated += energy;
        self.frames += frames;
        if self.frames >= self.block {
            self.blocks[self.closed % KEEP] = (self.accumulated, self.frames);
            self.closed += 1;
            self.accumulated = 0.0;
            self.frames = 0;
            if let Some(level) = self.window(4) {
                if level > HISTOGRAM_LOWEST {
                    if self.histogram.is_empty() {
                        self.histogram = vec![0; HISTOGRAM_BINS];
                    }
                    let bin = (((level - HISTOGRAM_LOWEST) / HISTOGRAM_STEP) as usize).min(HISTOGRAM_BINS - 1);
                    self.histogram[bin] += 1;
                }
            }
        }
    }

    /// The loudness of the last `k` closed blocks, None until they are there.
    fn window(&self, block_count: usize) -> Option<f64> {
        if self.closed < block_count {
            return None;
        }
        let (mut energy, mut frames) = (0.0, 0usize);
        for index in 0..block_count {
            let (block_energy, block_frames) = self.blocks[(self.closed - 1 - index) % KEEP];
            energy += block_energy;
            frames += block_frames;
        }
        Some(lufs(energy / frames as f64))
    }

    /// Momentary loudness (400 milliseconds, no gate).
    pub fn momentary(&self) -> Option<f64> {
        self.window(4)
    }

    /// Short-term loudness (3 s, no gate).
    pub fn short_term(&self) -> Option<f64> {
        self.window(KEEP)
    }

    /// Integrated loudness: the gating blocks above −70 LUFS, then those above (their mean − 10 LU). None while no
    /// block passed. Each bin counts as its centre (an error of 0.05 LU at most).
    ///
    /// Why: BS.1770 section 2.8, in a fixed size per flow.
    pub fn integrated(&self) -> Option<f64> {
        if self.histogram.is_empty() {
            return None;
        }
        let mean_square_of_bin = |bin: usize| 10f64.powf((HISTOGRAM_LOWEST + (bin as f64 + 0.5) * HISTOGRAM_STEP + 0.691) / 10.0);
        let (mut energy, mut count) = (0.0, 0u64);
        for (bin, &bin_count) in self.histogram.iter().enumerate() {
            if bin_count > 0 {
                energy += bin_count as f64 * mean_square_of_bin(bin);
                count += bin_count as u64;
            }
        }
        if count == 0 {
            return None;
        }
        let gate = lufs(energy / count as f64) - 10.0;
        let (mut energy, mut count) = (0.0, 0u64);
        for (bin, &bin_count) in self.histogram.iter().enumerate() {
            // a bin whose centre is above the gate passes
            if bin_count > 0 && HISTOGRAM_LOWEST + (bin as f64 + 0.5) * HISTOGRAM_STEP > gate {
                energy += bin_count as f64 * mean_square_of_bin(bin);
                count += bin_count as u64;
            }
        }
        (count > 0).then(|| lufs(energy / count as f64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wbs_gpu::GrainSink;

    /// The reference: BS.1770-4 to the letter, in f64, with the standard's own 48 kHz coefficients (not the
    /// analogue fit that the kernels use), over the whole signal: (momentary of the last 400 milliseconds, integrated).
    fn reference(channels: &[Vec<f32>], gains: &[f32]) -> (f64, f64) {
        let shelf = ([1.53512485958697, -2.69169618940638, 1.19839281085285], [-1.69065929318241, 0.73248077421585]);
        let high_pass = ([1.0, -2.0, 1.0], [-1.99004745483398, 0.99007225036621]);
        let filter = |samples: &[f32]| -> Vec<f64> {
            let mut out = Vec::with_capacity(samples.len());
            let (mut shelf_state_1, mut shelf_state_2, mut high_pass_state_1, mut high_pass_state_2) = (0.0, 0.0, 0.0, 0.0);
            for &sample in samples {
                let value = sample as f64;
                let shelved = shelf.0[0] * value + shelf_state_1;
                shelf_state_1 = shelf.0[1] * value - shelf.1[0] * shelved + shelf_state_2;
                shelf_state_2 = shelf.0[2] * value - shelf.1[1] * shelved;
                let high_passed = high_pass.0[0] * shelved + high_pass_state_1;
                high_pass_state_1 = high_pass.0[1] * shelved - high_pass.1[0] * high_passed + high_pass_state_2;
                high_pass_state_2 = high_pass.0[2] * shelved - high_pass.1[1] * high_passed;
                out.push(high_passed);
            }
            out
        };
        let filtered: Vec<Vec<f64>> = channels.iter().map(|channel| filter(channel)).collect();
        let length = filtered[0].len();
        let (step, gate) = (4800, 19200);
        let mut blocks = Vec::new();
        let mut start = 0;
        while start + gate <= length {
            let mean_square: f64 = filtered.iter().zip(gains).map(|(channel_samples, &weight)| weight as f64 * channel_samples[start..start + gate].iter().map(|value| value * value).sum::<f64>() / gate as f64).sum();
            blocks.push(mean_square);
            start += step;
        }
        let above_absolute: Vec<f64> = blocks.iter().copied().filter(|&mean_square| lufs(mean_square) > -70.0).collect();
        let relative_gate = lufs(above_absolute.iter().sum::<f64>() / above_absolute.len() as f64) - 10.0;
        let kept: Vec<f64> = above_absolute.iter().copied().filter(|&mean_square| lufs(mean_square) > relative_gate).collect();
        (lufs(*blocks.last().unwrap()), lufs(kept.iter().sum::<f64>() / kept.len() as f64))
    }

    /// A sine of `hertz` at `decibels` dBFS peak, `seconds` long at 48 kHz, starting at sample `from`.
    fn sine(hertz: f64, decibels: f64, seconds: f64, from: usize) -> Vec<f32> {
        let amplitude = 10f64.powf(decibels / 20.0);
        (from..from + (48_000.0 * seconds) as usize).map(|index| (amplitude * (2.0 * std::f64::consts::PI * hertz * index as f64 / 48_000.0).sin()) as f32).collect()
    }

    /// Runs `channels` through a grain path (`run`) in grains of uneven size and a Loud: (momentary, integrated).
    fn through(channels: &[Vec<f32>], mut run: impl FnMut(&mut dyn FnMut(&mut dyn GrainSink), &mut [f32])) -> (f64, f64) {
        let channel_count = channels.len();
        let gains = weights(channel_count);
        let mut loud = Loud::new(48_000);
        let mut meters = vec![0.0; wbs_gpu::METER * channel_count];
        let (mut at, mut chunk_index) = (0, 0);
        let length = channels[0].len();
        while at < length {
            let frames = [960, 1024, 896, 960, 1000][chunk_index % 5].min(length - at);
            let mut fill = |sink: &mut dyn GrainSink| {
                for (channel, samples) in channels.iter().enumerate() {
                    sink.set_length(channel, frames);
                    sink.meter(channel, 0, &samples[at..at + frames]);
                }
            };
            run(&mut fill, &mut meters);
            let energy: f64 = (0..channel_count).map(|channel| gains[channel] as f64 * meters[wbs_gpu::METER * channel] as f64).sum();
            loud.feed(energy, frames);
            at += frames;
            chunk_index += 1;
        }
        (loud.momentary().unwrap(), loud.integrated().unwrap())
    }

    fn cpu_path(channels: &[Vec<f32>]) -> (f64, f64) {
        let mut grain = wbs_gpu::cpu::Grain::new(channels.len(), 0, 48_000.0);
        through(channels, |fill, meters| grain.run(|sink| fill(sink), meters, &mut []))
    }

    /// A programme with a level step and a quiet part, stereo: 10 s of 997 hertz at −20 dBFS, 5 s of 200 hertz at −30
    /// dBFS, 5 s at −80 dBFS (below the absolute gate), 5 s of 3 kHz at −24 dBFS.
    fn programme() -> Vec<Vec<f32>> {
        let mut left = sine(997.0, -20.0, 10.0, 0);
        left.extend(sine(200.0, -30.0, 5.0, 0));
        left.extend(sine(997.0, -80.0, 5.0, 0));
        left.extend(sine(3000.0, -24.0, 5.0, 0));
        let right: Vec<f32> = left.iter().map(|value| value * 0.7).collect();
        vec![left, right]
    }

    #[test]
    fn stereo_997_hertz_at_minus_20_reads_minus_20_loudness_units() {
        // BS.1770: a 0 dBFS 997 hertz sine in one channel reads −3.01; the same in two channels +3.01 decibels on that
        let samples = sine(997.0, -20.0, 5.0, 0);
        let channels = vec![samples.clone(), samples];
        let (momentary, integrated) = cpu_path(&channels);
        assert!((momentary + 20.0).abs() < 0.05, "momentary {momentary}");
        assert!((integrated + 20.0).abs() < 0.1, "integrated {integrated}");
        let (reference_momentary, reference_integrated) = reference(&channels, &weights(2));
        assert!((reference_momentary + 20.0).abs() < 0.05 && (reference_integrated + 20.0).abs() < 0.05, "reference {reference_momentary} {reference_integrated}");
    }

    #[test]
    fn the_gates_read_as_the_reference_on_a_programme_with_steps() {
        let channels = programme();
        let (reference_momentary, reference_integrated) = reference(&channels, &weights(2));
        let (momentary, integrated) = cpu_path(&channels);
        eprintln!("programme: reference M {reference_momentary:.3} I {reference_integrated:.3}; CPU path M {momentary:.3} I {integrated:.3}");
        assert!((momentary - reference_momentary).abs() < 0.1, "momentary {momentary} reference {reference_momentary}");
        assert!((integrated - reference_integrated).abs() < 0.1, "integrated {integrated} reference {reference_integrated}");
        // the quiet part is gated out: without the gates the reading would be lower
        assert!(reference_integrated > -24.0, "{reference_integrated}");
    }

    #[test]
    fn surround_weights_leave_the_lfe_out() {
        let weights_of_six = weights(6);
        assert_eq!(weights_of_six[3], 0.0);
        assert_eq!(weights_of_six[4], 1.41);
        assert_eq!(weights(2), vec![1.0, 1.0]);
    }

    #[cfg(feature = "gpu")]
    #[test]
    fn the_gpu_path_reads_as_the_reference() {
        let Some(gpu) = wbs_gpu::gpu::Gpu::new() else {
            eprintln!("no GPU adapter: passed over");
            return;
        };
        let channels = programme();
        let mut plan = wbs_gpu::gpu::GrainPlan::new(&gpu, 2, 0, 48_000.0);
        let (momentary, integrated) = through(&channels, |fill, meters| plan.run(|sink| fill(sink), meters, &mut []));
        let (reference_momentary, reference_integrated) = reference(&channels, &weights(2));
        let (cpu_momentary, cpu_integrated) = cpu_path(&channels);
        eprintln!("programme on {}: GPU path M {momentary:.3} I {integrated:.3}; reference M {reference_momentary:.3} I {reference_integrated:.3}; CPU path M {cpu_momentary:.3} I {cpu_integrated:.3}", gpu.name);
        assert!((momentary - reference_momentary).abs() < 0.1 && (integrated - reference_integrated).abs() < 0.1, "GPU {momentary} {integrated} reference {reference_momentary} {reference_integrated}");
        assert!((momentary - cpu_momentary).abs() < 0.01 && (integrated - cpu_integrated).abs() < 0.01, "GPU {momentary} {integrated} CPU {cpu_momentary} {cpu_integrated}");
    }
}
