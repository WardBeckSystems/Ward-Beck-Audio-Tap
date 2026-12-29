// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The audio arithmetic of a telephone line, with no flow, thread or socket: the 48 kilohertz and 8 or 16 kilohertz
//! resampling (an Opus call is at 48 kilohertz and is not resampled), the queue between the packet clock and the flow clock, the send mix (mix-minus) and the keypad tones.
//!
//! Why a separate file: each of these is tested on numbers alone.

use std::collections::VecDeque;

/// The sample rate of the flows, in hertz.
pub const FLOW_RATE: usize = 48_000;
/// The sample rate of a G.711 call, in hertz: a line's rate until a call says otherwise.
pub const CALL_RATE: usize = 8_000;
/// The taps of the low-pass filter of the resamplers (at the flow rate).
const TAPS: usize = 240;

/// The low-pass filter of a call at `call_rate`: a windowed sinc (Blackman window) that passes the call's band and
/// stops at half its rate.
fn low_pass(call_rate: usize) -> Vec<f32> {
    // 3650 hertz for a call of 8 kilohertz, 7650 for one of 16
    let cutoff = (call_rate as f64 / 2.0 - 350.0) / FLOW_RATE as f64;
    let centre = (TAPS - 1) as f64 / 2.0;
    let mut taps: Vec<f64> = (0..TAPS)
        .map(|position| {
            let offset = position as f64 - centre;
            let sinc = if offset.abs() < 1e-9 { 2.0 * cutoff } else { (std::f64::consts::TAU * cutoff * offset).sin() / (std::f64::consts::PI * offset) };
            let turn = std::f64::consts::TAU * position as f64 / (TAPS - 1) as f64;
            sinc * (0.42 - 0.5 * turn.cos() + 0.08 * (2.0 * turn).cos())
        })
        .collect();
    let sum: f64 = taps.iter().sum();
    taps.iter_mut().for_each(|tap| *tap /= sum);
    taps.into_iter().map(|tap| tap as f32).collect()
}

/// From 48 kilohertz to the call's rate. Keeps its filter history between blocks of any length.
pub struct Down {
    taps: Vec<f32>,
    history: VecDeque<f32>,
    phase: usize,
    /// flow samples for one call sample
    factor: usize,
}

impl Down {
    pub fn new(call_rate: usize) -> Down {
        Down { taps: low_pass(call_rate), history: std::iter::repeat_n(0.0, TAPS).collect(), phase: 0, factor: FLOW_RATE / call_rate }
    }

    /// Appends one call sample to `output` for every `factor` samples of `input`.
    pub fn push(&mut self, input: &[f32], output: &mut Vec<f32>) {
        // an Opus call runs at the flow rate: nothing to filter
        if self.factor == 1 {
            output.extend_from_slice(input);
            return;
        }
        for &sample in input {
            self.history.pop_front();
            self.history.push_back(sample);
            self.phase += 1;
            if self.phase == self.factor {
                self.phase = 0;
                output.push(self.history.iter().zip(&self.taps).map(|(sample, tap)| sample * tap).sum());
            }
        }
    }
}

/// From the call's rate to 48 kilohertz: each call sample gives six flow samples (8 kilohertz) or three (16).
pub struct Up {
    taps: Vec<f32>,
    /// the last call samples, the newest first
    history: VecDeque<f32>,
    factor: usize,
}

impl Up {
    pub fn new(call_rate: usize) -> Up {
        let factor = FLOW_RATE / call_rate;
        Up { taps: low_pass(call_rate), history: std::iter::repeat_n(0.0, TAPS / factor).collect(), factor }
    }

    pub fn push(&mut self, input: &[f32], output: &mut Vec<f32>) {
        if self.factor == 1 {
            output.extend_from_slice(input);
            return;
        }
        for &sample in input {
            self.history.pop_back();
            self.history.push_front(sample);
            for phase in 0..self.factor {
                let sum: f32 = self.history.iter().enumerate().map(|(age, sample)| sample * self.taps[age * self.factor + phase]).sum();
                output.push(sum * self.factor as f32);
            }
        }
    }
}

/// A queue between two clocks. It holds back until `cushion` samples wait, so that uneven arrivals do not leave gaps,
/// and it drops the oldest samples past `longest`, so that the delay cannot grow.
pub struct Queue {
    samples: VecDeque<f32>,
    cushion: usize,
    longest: usize,
    running: bool,
}

impl Queue {
    pub fn new(cushion: usize, longest: usize) -> Queue {
        Queue { samples: VecDeque::new(), cushion, longest, running: false }
    }

    pub fn push(&mut self, samples: impl IntoIterator<Item = f32>) {
        self.samples.extend(samples);
        while self.samples.len() > self.longest {
            self.samples.pop_front();
        }
    }

    /// Fills `frame` from the queue; what is not there is silence, and the cushion is built up again.
    pub fn pop(&mut self, frame: &mut [f32]) {
        self.running = self.running || self.samples.len() >= self.cushion;
        for sample in frame.iter_mut() {
            *sample = if self.running { self.samples.pop_front().unwrap_or(0.0) } else { 0.0 };
        }
        if self.samples.is_empty() {
            self.running = false;
        }
    }

    pub fn clear(&mut self) {
        self.samples.clear();
        self.running = false;
    }
}

/// The send mix of a line: the sum of the sources, each folded to mono, without the sources marked as left out.
///
/// Why: mix-minus. A source that carries the caller's own voice is left out as a whole (lib.rs `carries`), so the
/// caller cannot hear themselves.
pub fn send_mix<'source>(sources: impl IntoIterator<Item = (bool, &'source [Vec<f32>])>, frame_count: usize) -> Vec<f32> {
    let mut mix = vec![0.0; frame_count];
    for (left_out, channels) in sources {
        if left_out || channels.is_empty() {
            continue;
        }
        let gain = 1.0 / channels.len() as f32;
        for channel in channels {
            for (sum, sample) in mix.iter_mut().zip(channel) {
                *sum += sample * gain;
            }
        }
    }
    mix
}

/// The level of one tone of a keypad pair (about −12 decibels relative to full scale).
const TONE_LEVEL: f32 = 0.25;
/// How long a keypad tone sounds, and the silence after it, in milliseconds.
const TONE_MILLISECONDS: usize = 100;
const GAP_MILLISECONDS: usize = 60;

/// Keypad tones (DTMF, dual-tone multi-frequency) for the digits dialled during a call, in the audio itself.
#[derive(Default)]
pub struct Keypad {
    waiting: VecDeque<char>,
    position: usize,
}

/// The two frequencies of a key, in hertz. None: not a key.
pub fn frequencies(key: char) -> Option<(f32, f32)> {
    const ROWS: [f32; 4] = [697.0, 770.0, 852.0, 941.0];
    const COLUMNS: [f32; 3] = [1209.0, 1336.0, 1477.0];
    let place = "123456789*0#".find(key)?;
    Some((ROWS[place / 3], COLUMNS[place % 3]))
}

impl Keypad {
    pub fn press(&mut self, digits: &str) {
        self.waiting.extend(digits.chars().filter(|key| frequencies(*key).is_some()));
    }

    pub fn clear(&mut self) {
        self.waiting.clear();
        self.position = 0;
    }

    /// Starts the key that sounds again from its beginning; the keys that wait stay. Why: the position counts samples
    /// of one call rate, and past the end of a key at a lower rate it would never reach that end.
    pub fn restart(&mut self) {
        self.position = 0;
    }

    /// Puts the tones in the place of the audio of `frame` (at `call_rate`) while keys wait.
    pub fn sound(&mut self, frame: &mut [f32], call_rate: usize) {
        let (tone, gap) = (call_rate * TONE_MILLISECONDS / 1000, call_rate * GAP_MILLISECONDS / 1000);
        for sample in frame.iter_mut() {
            let Some(&key) = self.waiting.front() else { return };
            let Some((row, column)) = frequencies(key) else { return };
            let time = self.position as f32 / call_rate as f32;
            let turn = std::f32::consts::TAU * time;
            *sample = if self.position < tone { TONE_LEVEL * ((turn * row).sin() + (turn * column).sin()) } else { 0.0 };
            self.position += 1;
            if self.position == tone + gap {
                self.waiting.pop_front();
                self.position = 0;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tone(hertz: f64, rate: usize, count: usize) -> Vec<f32> {
        (0..count).map(|position| (std::f64::consts::TAU * hertz * position as f64 / rate as f64).sin() as f32 * 0.5).collect()
    }

    /// The level of one frequency over the second half of the samples (past the filter's start).
    fn level(samples: &[f32], hertz: f64, rate: usize) -> f64 {
        let tail = &samples[samples.len() / 2..];
        let (mut cosine, mut sine) = (0.0, 0.0);
        for (position, sample) in tail.iter().enumerate() {
            let angle = std::f64::consts::TAU * hertz * position as f64 / rate as f64;
            cosine += f64::from(*sample) * angle.cos();
            sine += f64::from(*sample) * angle.sin();
        }
        (cosine * cosine + sine * sine).sqrt() * 2.0 / tail.len() as f64
    }

    #[test]
    fn down_keeps_the_telephone_band_and_stops_what_would_fold_back() {
        for (hertz, heard_at, lowest, highest) in [(300.0, 300.0, 0.49, 0.51), (3000.0, 3000.0, 0.48, 0.51), (5000.0, 3000.0, 0.0, 0.002), (11_000.0, 3000.0, 0.0, 0.002)] {
            let mut output = Vec::new();
            let mut down = Down::new(CALL_RATE);
            for block in tone(hertz, FLOW_RATE, FLOW_RATE).chunks(511) {
                down.push(block, &mut output);
            }
            assert_eq!(output.len(), CALL_RATE);
            let found = level(&output, heard_at, CALL_RATE);
            assert!((lowest..=highest).contains(&found), "{hertz}: {found}");
        }
    }

    #[test]
    fn up_keeps_the_tone_and_makes_no_image() {
        let mut output = Vec::new();
        Up::new(CALL_RATE).push(&tone(1000.0, CALL_RATE, CALL_RATE), &mut output);
        assert_eq!(output.len(), FLOW_RATE);
        assert!((level(&output, 1000.0, FLOW_RATE) - 0.5).abs() < 0.01);
        assert!(level(&output, 7000.0, FLOW_RATE) < 0.002);
    }

    #[test]
    fn a_wideband_call_keeps_what_is_above_the_telephone_band() {
        let (mut narrowed, mut widened) = (Vec::new(), Vec::new());
        Down::new(16_000).push(&tone(6000.0, FLOW_RATE, FLOW_RATE), &mut narrowed);
        assert_eq!(narrowed.len(), 16_000);
        assert!((level(&narrowed, 6000.0, 16_000) - 0.5).abs() < 0.01);
        Up::new(16_000).push(&tone(6000.0, 16_000, 16_000), &mut widened);
        assert_eq!(widened.len(), FLOW_RATE);
        assert!((level(&widened, 6000.0, FLOW_RATE) - 0.5).abs() < 0.01);
        assert!(level(&widened, 10_000.0, FLOW_RATE) < 0.002, "no image");
        let mut folded = Vec::new();
        Down::new(16_000).push(&tone(11_000.0, FLOW_RATE, FLOW_RATE), &mut folded);
        assert!(level(&folded, 5000.0, 16_000) < 0.002, "nothing folds back");
    }

    #[test]
    fn the_queue_builds_a_cushion_and_drops_the_oldest() {
        let mut queue = Queue::new(3, 5);
        let mut frame = [9.0; 2];
        queue.push([1.0, 2.0]);
        queue.pop(&mut frame);
        assert_eq!(frame, [0.0, 0.0], "below the cushion");
        queue.push([3.0, 4.0, 5.0, 6.0]);
        queue.pop(&mut frame);
        assert_eq!(frame, [2.0, 3.0], "the oldest was dropped");
    }

    /// The null test of mix-minus: the send with the caller's own source left out, less the programme alone, is zero.
    #[test]
    fn mix_minus_nulls_against_the_programme() {
        let programme = vec![tone(1000.0, FLOW_RATE, 960), tone(1000.0, FLOW_RATE, 960)];
        let caller = vec![tone(440.0, FLOW_RATE, 960)];
        let with = send_mix([(false, programme.as_slice()), (true, caller.as_slice())], 960);
        let alone = send_mix([(false, programme.as_slice())], 960);
        assert!(with.iter().zip(&alone).all(|(one, other)| one - other == 0.0));
        assert_ne!(send_mix([(false, programme.as_slice()), (false, caller.as_slice())], 960), alone, "the test hears the caller when let in");
    }

    #[test]
    fn a_key_sounds_its_two_frequencies() {
        let mut keypad = Keypad::default();
        keypad.press("5x");
        let mut frame = vec![0.0; CALL_RATE / 4];
        keypad.sound(&mut frame, CALL_RATE);
        let tone_samples = CALL_RATE * TONE_MILLISECONDS / 1000;
        let sounding = &frame[..tone_samples];
        for (hertz, wanted) in [(770.0, TONE_LEVEL), (1336.0, TONE_LEVEL), (1000.0, 0.0)] {
            let (mut cosine, mut sine) = (0.0, 0.0);
            for (position, sample) in sounding.iter().enumerate() {
                let angle = std::f64::consts::TAU * hertz * position as f64 / CALL_RATE as f64;
                cosine += f64::from(*sample) * angle.cos();
                sine += f64::from(*sample) * angle.sin();
            }
            let found = (cosine * cosine + sine * sine).sqrt() * 2.0 / sounding.len() as f64;
            assert!((found - f64::from(wanted)).abs() < 0.01, "{hertz}: {found}");
        }
        assert!(frame[tone_samples..].iter().all(|sample| *sample == 0.0));
    }
}
