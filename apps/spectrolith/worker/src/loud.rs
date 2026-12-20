// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! BS.1770 loudness of one flow from its grains: momentary (400 ms), short-term (3 s) and integrated (gated).
//!
//! The K-weighting and the sums of squares come from the grain (wbs-gpu, on the GPU or the CPU). Here: the channel
//! weights, the 100 ms blocks, the 400 ms gating blocks (75 % overlap) and the two gates of the integrated loudness
//! (absolute −70 LUFS, relative −10 LU). The gating blocks go into a histogram of 0.1 LU bins, so that a flow keeps
//! a fixed size whatever the length of the programme (no history of samples or blocks past 3 s).
//!
//! Why: GPU audit R.1 asks for the BS.1770 meters of 1,000 flows; BS.1770 is the K-weighting and the mean square
//! and, for the integrated loudness, the gating. The GPU does the per-sample work; this is a few additions a grain.

/// Bins of the gating histogram: −70 … +10 LUFS in 0.1 LU.
const HIST: usize = 800;
const HIST_LO: f64 = -70.0;
const HIST_STEP: f64 = 0.1;
/// 100 ms blocks kept: 3 s for the short-term loudness.
const KEEP: usize = 30;

/// The channel weights of BS.1770 (table 3): 1.0 each; for 6 channels (L R C LFE Ls Rs) the LFE 0 and Ls, Rs 1.41.
/// Why: the same weights as the MXL-Explorer meter.
pub fn weights(channels: usize) -> Vec<f32> {
    if channels == 6 {
        vec![1.0, 1.0, 1.0, 0.0, 1.41, 1.41]
    } else {
        vec![1.0; channels]
    }
}

/// LUFS of a mean square. Why: BS.1770 (2): L = −0.691 + 10 log10(Σ G z).
pub fn lufs(ms: f64) -> f64 {
    if ms > 0.0 {
        -0.691 + 10.0 * ms.log10()
    } else {
        f64::NEG_INFINITY
    }
}

/// The loudness state of one flow. Why: each flow keeps its own blocks and its own histogram.
pub struct Loud {
    block: usize,
    acc: f64,
    n: usize,
    blocks: [(f64, usize); KEEP],
    closed: usize,
    hist: Vec<u32>,
}

impl Loud {
    /// A meter at `rate` Hz. Why: the block is 100 ms of samples.
    pub fn new(rate: u32) -> Loud {
        Loud { block: (rate as usize / 10).max(1), acc: 0.0, n: 0, blocks: [(0.0, 0); KEEP], closed: 0, hist: Vec::new() }
    }

    /// Feeds one grain: `energy` = Σ over the channels of G × Σ y² (K-weighted), `n` new samples a channel.
    ///
    /// Why: a grain's samples go into the 100 ms block that is open; a block closes when it holds 100 ms.
    pub fn feed(&mut self, energy: f64, n: usize) {
        if n == 0 {
            return;
        }
        self.acc += energy;
        self.n += n;
        if self.n >= self.block {
            self.blocks[self.closed % KEEP] = (self.acc, self.n);
            self.closed += 1;
            self.acc = 0.0;
            self.n = 0;
            if let Some(l) = self.window(4) {
                if l > HIST_LO {
                    if self.hist.is_empty() {
                        self.hist = vec![0; HIST];
                    }
                    let b = (((l - HIST_LO) / HIST_STEP) as usize).min(HIST - 1);
                    self.hist[b] += 1;
                }
            }
        }
    }

    /// The loudness of the last `k` closed blocks, None until they are there.
    fn window(&self, k: usize) -> Option<f64> {
        if self.closed < k {
            return None;
        }
        let (mut e, mut n) = (0.0, 0usize);
        for i in 0..k {
            let (a, b) = self.blocks[(self.closed - 1 - i) % KEEP];
            e += a;
            n += b;
        }
        Some(lufs(e / n as f64))
    }

    /// Momentary loudness (400 ms, no gate).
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
        if self.hist.is_empty() {
            return None;
        }
        let z = |b: usize| 10f64.powf((HIST_LO + (b as f64 + 0.5) * HIST_STEP + 0.691) / 10.0);
        let (mut e, mut n) = (0.0, 0u64);
        for (b, &c) in self.hist.iter().enumerate() {
            if c > 0 {
                e += c as f64 * z(b);
                n += c as u64;
            }
        }
        if n == 0 {
            return None;
        }
        let gate = lufs(e / n as f64) - 10.0;
        let (mut e, mut n) = (0.0, 0u64);
        for (b, &c) in self.hist.iter().enumerate() {
            // a bin whose centre is above the gate passes
            if c > 0 && HIST_LO + (b as f64 + 0.5) * HIST_STEP > gate {
                e += c as f64 * z(b);
                n += c as u64;
            }
        }
        (n > 0).then(|| lufs(e / n as f64))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use wbs_gpu::GrainSink;

    /// The reference: BS.1770-4 to the letter, in f64, with the standard's own 48 kHz coefficients (not the
    /// analogue fit that the kernels use), over the whole signal: (momentary of the last 400 ms, integrated).
    fn reference(chans: &[Vec<f32>], g: &[f32]) -> (f64, f64) {
        let shelf = ([1.53512485958697, -2.69169618940638, 1.19839281085285], [-1.69065929318241, 0.73248077421585]);
        let hp = ([1.0, -2.0, 1.0], [-1.99004745483398, 0.99007225036621]);
        let filt = |x: &[f32]| -> Vec<f64> {
            let mut out = Vec::with_capacity(x.len());
            let (mut a1, mut a2, mut b1, mut b2) = (0.0, 0.0, 0.0, 0.0);
            for &v in x {
                let v = v as f64;
                let y = shelf.0[0] * v + a1;
                a1 = shelf.0[1] * v - shelf.1[0] * y + a2;
                a2 = shelf.0[2] * v - shelf.1[1] * y;
                let h = hp.0[0] * y + b1;
                b1 = hp.0[1] * y - hp.1[0] * h + b2;
                b2 = hp.0[2] * y - hp.1[1] * h;
                out.push(h);
            }
            out
        };
        let ys: Vec<Vec<f64>> = chans.iter().map(|c| filt(c)).collect();
        let len = ys[0].len();
        let (step, gate) = (4800, 19200);
        let mut blocks = Vec::new();
        let mut j = 0;
        while j + gate <= len {
            let z: f64 = ys.iter().zip(g).map(|(y, &w)| w as f64 * y[j..j + gate].iter().map(|v| v * v).sum::<f64>() / gate as f64).sum();
            blocks.push(z);
            j += step;
        }
        let abs: Vec<f64> = blocks.iter().copied().filter(|&z| lufs(z) > -70.0).collect();
        let rel = lufs(abs.iter().sum::<f64>() / abs.len() as f64) - 10.0;
        let kept: Vec<f64> = abs.iter().copied().filter(|&z| lufs(z) > rel).collect();
        (lufs(*blocks.last().unwrap()), lufs(kept.iter().sum::<f64>() / kept.len() as f64))
    }

    /// A sine of `hz` at `db` dBFS peak, `secs` long at 48 kHz, starting at sample `from`.
    fn sine(hz: f64, db: f64, secs: f64, from: usize) -> Vec<f32> {
        let a = 10f64.powf(db / 20.0);
        (from..from + (48_000.0 * secs) as usize).map(|i| (a * (2.0 * std::f64::consts::PI * hz * i as f64 / 48_000.0).sin()) as f32).collect()
    }

    /// Runs `chans` through a grain path (`run`) in grains of uneven size and a Loud: (momentary, integrated).
    fn through(chans: &[Vec<f32>], mut run: impl FnMut(&mut dyn FnMut(&mut dyn GrainSink), &mut [f32])) -> (f64, f64) {
        let c = chans.len();
        let g = weights(c);
        let mut loud = Loud::new(48_000);
        let mut meters = vec![0.0; wbs_gpu::METER * c];
        let (mut at, mut k) = (0, 0);
        let len = chans[0].len();
        while at < len {
            let n = [960, 1024, 896, 960, 1000][k % 5].min(len - at);
            let mut fill = |s: &mut dyn GrainSink| {
                for (ch, x) in chans.iter().enumerate() {
                    s.set_length(ch, n);
                    s.meter(ch, 0, &x[at..at + n]);
                }
            };
            run(&mut fill, &mut meters);
            let e: f64 = (0..c).map(|ch| g[ch] as f64 * meters[wbs_gpu::METER * ch] as f64).sum();
            loud.feed(e, n);
            at += n;
            k += 1;
        }
        (loud.momentary().unwrap(), loud.integrated().unwrap())
    }

    fn cpu_path(chans: &[Vec<f32>]) -> (f64, f64) {
        let mut g = wbs_gpu::cpu::Grain::new(chans.len(), 0, 48_000.0);
        through(chans, |fill, m| g.run(|s| fill(s), m, &mut []))
    }

    /// A programme with a level step and a quiet part, stereo: 10 s of 997 Hz at −20 dBFS, 5 s of 200 Hz at −30
    /// dBFS, 5 s at −80 dBFS (below the absolute gate), 5 s of 3 kHz at −24 dBFS.
    fn programme() -> Vec<Vec<f32>> {
        let mut l = sine(997.0, -20.0, 10.0, 0);
        l.extend(sine(200.0, -30.0, 5.0, 0));
        l.extend(sine(997.0, -80.0, 5.0, 0));
        l.extend(sine(3000.0, -24.0, 5.0, 0));
        let r: Vec<f32> = l.iter().map(|v| v * 0.7).collect();
        vec![l, r]
    }

    #[test]
    fn stereo_997_hz_at_minus_20_reads_minus_20_lkfs() {
        // BS.1770: a 0 dBFS 997 Hz sine in one channel reads −3.01; the same in two channels +3.01 dB on that
        let x = sine(997.0, -20.0, 5.0, 0);
        let chans = vec![x.clone(), x];
        let (m, i) = cpu_path(&chans);
        assert!((m + 20.0).abs() < 0.05, "momentary {m}");
        assert!((i + 20.0).abs() < 0.1, "integrated {i}");
        let (rm, ri) = reference(&chans, &weights(2));
        assert!((rm + 20.0).abs() < 0.05 && (ri + 20.0).abs() < 0.05, "reference {rm} {ri}");
    }

    #[test]
    fn the_gates_read_as_the_reference_on_a_programme_with_steps() {
        let chans = programme();
        let (rm, ri) = reference(&chans, &weights(2));
        let (m, i) = cpu_path(&chans);
        eprintln!("programme: reference M {rm:.3} I {ri:.3}; CPU path M {m:.3} I {i:.3}");
        assert!((m - rm).abs() < 0.1, "momentary {m} reference {rm}");
        assert!((i - ri).abs() < 0.1, "integrated {i} reference {ri}");
        // the quiet part is gated out: without the gates the reading would be lower
        assert!(ri > -24.0, "{ri}");
    }

    #[test]
    fn surround_weights_leave_the_lfe_out() {
        let w = weights(6);
        assert_eq!(w[3], 0.0);
        assert_eq!(w[4], 1.41);
        assert_eq!(weights(2), vec![1.0, 1.0]);
    }

    #[cfg(feature = "gpu")]
    #[test]
    fn the_gpu_path_reads_as_the_reference() {
        let Some(gpu) = wbs_gpu::gpu::Gpu::new() else {
            eprintln!("no GPU adapter: passed over");
            return;
        };
        let chans = programme();
        let mut plan = wbs_gpu::gpu::GrainPlan::new(&gpu, 2, 0, 48_000.0);
        let (m, i) = through(&chans, |fill, meters| plan.run(|s| fill(s), meters, &mut []));
        let (rm, ri) = reference(&chans, &weights(2));
        let (cm, ci) = cpu_path(&chans);
        eprintln!("programme on {}: GPU path M {m:.3} I {i:.3}; reference M {rm:.3} I {ri:.3}; CPU path M {cm:.3} I {ci:.3}", gpu.name);
        assert!((m - rm).abs() < 0.1 && (i - ri).abs() < 0.1, "GPU {m} {i} reference {rm} {ri}");
        assert!((m - cm).abs() < 0.01 && (i - ci).abs() < 0.01, "GPU {m} {i} CPU {cm} {ci}");
    }
}
