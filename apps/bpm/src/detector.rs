// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tempo detector: mono audio in, tempo and beat phase out.
//!
//! Why a separate file: the detector is the DSP job, with no flows and no threads. The watches in lib.rs and the
//! example bpm_file use it.

use std::collections::VecDeque;

/// The window of the tempo measurement, in seconds. Why: the user asked for the tempo of the last 5 s.
pub const WINDOW_S: f64 = 5.0;
/// The rate of the onset envelope, in frames each second. Why: 5 ms frames are fine enough for the beat phase.
const ENV_HZ: f64 = 200.0;
/// The lowest tempo of the search, in BPM. Why: it sets the longest lag of the autocorrelation.
const MIN_BPM: f64 = 60.0;
/// The highest tempo of the search, in BPM. Why: it sets the shortest lag of the autocorrelation.
const MAX_BPM: f64 = 200.0;
/// The state of a one-pole low-pass filter. Why: the detector splits the audio into three bands with two of them.
#[derive(Default, Clone, Copy)]
struct OnePole(f32);
impl OnePole {
    /// Filters one sample with the coefficient `a`. Why: `push` runs it on each sample.
    fn run(&mut self, x: f32, a: f32) -> f32 {
        self.0 += a * (x - self.0);
        self.0
    }
}

/// A tempo reading. Why: the watches keep it and GET /api/bpm gives it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reading {
    /// Beats a minute.
    pub bpm: f64,
    /// 0 … 1: how clearly the window repeats at that tempo.
    pub confidence: f64,
    /// Seconds from the newest envelope frame back to the last beat.
    pub beat_ago_s: f64,
}

/// The tempo detector: mono audio in, tempo out.
///
/// Why: each watch runs one detector. The example bpm_file runs one on a file.
pub struct Detector {
    sample_rate: u32,
    hop: usize,
    a_lo: f32,
    a_hi: f32,
    lo: OnePole,
    mid_lp: OnePole,
    acc: [f32; 3],
    n: usize,
    last: [f32; 3],
    env: VecDeque<f32>,
    /// The mean square of the audio in the window. Why: silence has no tempo.
    power: VecDeque<f32>,
}

impl Detector {
    /// Makes a detector for the sample rate (min. 8 kHz for the filters). Why: a watch makes one for each flow rate.
    pub fn new(sample_rate: u32) -> Self {
        let sr = sample_rate.max(8000) as f32;
        let a = |fc: f32| 1.0 - (-2.0 * std::f32::consts::PI * fc / sr).exp();
        Detector {
            sample_rate,
            hop: (sample_rate as f64 / ENV_HZ).round().max(1.0) as usize,
            a_lo: a(150.0),
            a_hi: a(2500.0),
            lo: OnePole::default(),
            mid_lp: OnePole::default(),
            acc: [0.0; 3],
            n: 0,
            last: [0.0; 3],
            env: VecDeque::new(),
            power: VecDeque::new(),
        }
    }

    /// Gives the sample rate. Why: the watch makes a new detector when the rate of the flow changes.
    pub fn sample_rate(&self) -> u32 {
        self.sample_rate
    }

    /// Gives the number of envelope frames in the window. Why: `push` keeps only the window.
    fn cap(&self) -> usize {
        (WINDOW_S * ENV_HZ) as usize
    }

    /// Gives the seconds of envelope held, up to the window. Why: the status shows "filling" while it is short.
    pub fn seconds_in(&self) -> f64 {
        self.env.len() as f64 / ENV_HZ
    }

    /// Adds mono samples: it splits them into three bands and adds one onset frame each 5 ms.
    /// Why: the watch pushes each new block of the flow.
    pub fn push(&mut self, mono: &[f32]) {
        for &x in mono {
            let lo = self.lo.run(x, self.a_lo);
            let below_hi = self.mid_lp.run(x, self.a_hi);
            let (mid, hi) = (below_hi - lo, x - below_hi);
            self.acc[0] += lo * lo;
            self.acc[1] += mid * mid;
            self.acc[2] += hi * hi;
            self.n += 1;
            if self.n == self.hop {
                let mut flux = 0.0;
                let mut p = 0.0;
                for b in 0..3 {
                    let e = self.acc[b] / self.hop as f32;
                    p += e;
                    let l = (1.0 + 1000.0 * e).ln();
                    flux += (l - self.last[b]).max(0.0);
                    self.last[b] = l;
                    self.acc[b] = 0.0;
                }
                self.n = 0;
                self.env.push_back(flux);
                self.power.push_back(p);
                while self.env.len() > self.cap() {
                    self.env.pop_front();
                    self.power.pop_front();
                }
            }
        }
    }

    /// Gives the tempo of the last 5 s. Gives `None` when the audio is too short (less than 3 s), silent, or does not
    /// repeat. Why: the watch reads it two times each second.
    pub fn reading(&self) -> Option<Reading> {
        let n = self.env.len();
        if n < self.cap() * 3 / 5 {
            return None; // Min. 3 s.
        }
        let p = self.power.iter().sum::<f32>() / n as f32;
        if p < 1e-7 {
            return None; // Below approx. −70 dBFS.
        }
        let mean = self.env.iter().sum::<f32>() / n as f32;
        let e: Vec<f64> = self.env.iter().map(|&v| (v - mean) as f64).collect();
        let ac = |lag: usize| -> f64 { (lag..n).map(|i| e[i] * e[i - lag]).sum::<f64>() / (n - lag) as f64 };
        let zero = ac(0);
        if zero <= 0.0 {
            return None;
        }
        let lag_min = (60.0 * ENV_HZ / MAX_BPM).floor() as usize;
        let lag_max = (60.0 * ENV_HZ / MIN_BPM).ceil() as usize;
        let acs: Vec<f64> = (0..=lag_max * 2 + 1).map(|l| if l < n { ac(l) } else { 0.0 }).collect();
        let mut best = (0usize, f64::MIN);
        for lag in lag_min..=lag_max {
            let bpm = 60.0 * ENV_HZ / lag as f64;
            // The period and the double period support a tempo. Prefer the octave near 120 BPM.
            let score = acs[lag] + 0.5 * acs[(lag * 2).min(acs.len() - 1)];
            let prior = (-0.5 * ((bpm / 120.0).log2() / 0.6).powi(2)).exp();
            let s = score * prior;
            if s > best.1 {
                best = (lag, s);
            }
        }
        let lag = best.0;
        if lag == 0 || acs[lag] <= 0.0 {
            return None;
        }
        // Find the parabolic peak between whole lags.
        let (a, b, c) = (acs[lag - 1], acs[lag], acs[(lag + 1).min(acs.len() - 1)]);
        let d = a - 2.0 * b + c;
        let frac = if d.abs() > 1e-12 { (0.5 * (a - c) / d).clamp(-0.5, 0.5) } else { 0.0 };
        let period = lag as f64 + frac;
        let bpm = 60.0 * ENV_HZ / period;
        let confidence = (acs[lag] / zero).clamp(0.0, 1.0);
        // The phase: the comb at that period that sums the most onset energy. Its newest tooth is the last beat.
        let pl = period.round().max(1.0) as usize;
        let mut ph = (0usize, f64::MIN);
        for off in 0..pl {
            let mut s = 0.0;
            let mut k = 0.0;
            loop {
                let back = (off as f64 + k * period).round() as usize;
                if back >= n {
                    break;
                }
                s += e[n - 1 - back];
                k += 1.0;
            }
            if s > ph.1 {
                ph = (off, s);
            }
        }
        Some(Reading { bpm, confidence, beat_ago_s: ph.0 as f64 / ENV_HZ })
    }
}

/// The unit tests of the detector.
#[cfg(test)]
mod tests {
    use super::*;

    /// Makes a kick track at `bpm` for `secs`, with off-beat hats from 90 BPM. Below 90 BPM, hats between the kicks
    /// are eighth notes at the double tempo, and the detector correctly hears the double.
    fn clicks(bpm: f64, secs: f64, sr: u32) -> Vec<f32> {
        let hats = if bpm >= 90.0 { 0.3 } else { 0.0 };
        let n = (secs * sr as f64) as usize;
        let beat = 60.0 / bpm * sr as f64;
        let mut seed = 1u32;
        (0..n)
            .map(|i| {
                let pos = (i as f64) % beat;
                let half = (i as f64 + beat / 2.0) % beat;
                let kick = if pos < 0.08 * sr as f64 { (-pos / (0.02 * sr as f64)).exp() * (2.0 * std::f64::consts::PI * 60.0 * pos / sr as f64).sin() } else { 0.0 };
                seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                let noise = (seed >> 9) as f64 / (1u32 << 23) as f64 - 1.0;
                let hat = if half < 0.03 * sr as f64 { hats * (-half / (0.005 * sr as f64)).exp() * noise } else { 0.0 };
                (0.8 * kick + hat) as f32
            })
            .collect()
    }

    /// Gives the reading of 8 s of the kick track at `bpm`.
    fn tempo(bpm: f64) -> Reading {
        let mut d = Detector::new(48000);
        for block in clicks(bpm, 8.0, 48000).chunks(480) {
            d.push(block);
        }
        d.reading().expect("a tempo")
    }

    /// Checks that the detector finds tempos from 72 to 160 BPM within 1.5 BPM.
    #[test]
    fn finds_common_tempos() {
        for bpm in [72.0, 90.0, 120.0, 128.0, 140.0, 160.0] {
            let r = tempo(bpm);
            assert!((r.bpm - bpm).abs() < 1.5, "{bpm} read as {}", r.bpm);
            assert!(r.confidence > 0.2, "{bpm} confidence {}", r.confidence);
        }
    }

    /// Checks that silence has no tempo.
    #[test]
    fn silence_has_no_tempo() {
        let mut d = Detector::new(48000);
        d.push(&vec![0.0; 48000 * 6]);
        assert!(d.reading().is_none());
    }

    /// Checks that 2 s of audio give no tempo.
    #[test]
    fn needs_three_seconds() {
        let mut d = Detector::new(48000);
        d.push(&clicks(120.0, 2.0, 48000));
        assert!(d.reading().is_none());
    }
}
