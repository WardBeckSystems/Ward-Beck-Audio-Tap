// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The key of a recording: how much of each of the twelve notes is in it, compared with what the 24 keys have.
//!
//! Only peaks of the spectrum count, so noise adds little. The tuning is found first: an orchestra at 442 hertz, or a tape
//! that runs a little fast, still has its key.

use crate::spectrum::Spectrum;

/// The notes that count, in hertz. Below, two notes are too near to each other in the spectrum; above are mostly overtones.
const LOWEST: f32 = 100.0;
const HIGHEST: f32 = 2_000.0;
/// The steps of an octave in which the notes are counted: 10 for each semitone.
const STEPS: usize = 120;
const STEPS_IN_SEMITONE: usize = STEPS / 12;
/// A block below this amplitude (-60 dBFS, decibels relative to full scale) is silence.
const SILENCE: f32 = 0.001;
/// The fewest blocks with a sound (about a third of a second each).
const FEWEST_BLOCKS: usize = 15;
/// How often each note is heard in a major and in a minor key, from its first note on: the measured shares of J. Albrecht
/// and D. Shanahan, "The Use of Large Corpora to Train a New Type of Key-Finding Algorithm", Music Perception 31 (2013).
const MAJOR: [f64; 12] = [0.238, 0.006, 0.111, 0.006, 0.137, 0.094, 0.016, 0.214, 0.009, 0.080, 0.008, 0.081];
const MINOR: [f64; 12] = [0.220, 0.006, 0.104, 0.123, 0.019, 0.103, 0.012, 0.214, 0.062, 0.022, 0.061, 0.052];
/// How far the best key is before the next one when there is no doubt.
const CLEAR_LEAD: f64 = 0.12;
/// Below this confidence the key is unknown.
const LEAST_CONFIDENCE: f64 = 0.5;
/// How much the most common note has to stand out of the mean of all.
const LEAST_CONTRAST: f64 = 1.0;
/// The fewest notes that are there (at a tenth of the most common one, or more). Why: one note or one chord is no key.
const FEWEST_NOTES: usize = 5;

/// A key that was heard.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Key {
    /// The first note: 0 is C, 1 is C sharp or D flat, 11 is B.
    pub tonic: usize,
    pub is_minor: bool,
    /// From 0 to 1: how well the notes fit this key, less when they fit another one nearly as well.
    pub confidence: f64,
}

/// Listens to a sound and finds its key.
pub struct KeyListener {
    spectrum: Spectrum,
    /// The hertz between two values of the spectrum.
    spacing: f32,
    /// The weight of each step of the octave, from C on.
    steps: [f64; STEPS],
    block_count: usize,
}

/// Adds the notes of one block to `steps`. False: the block is silent.
fn add_notes(amplitudes: &[f32], spacing: f32, steps: &mut [f64; STEPS]) -> bool {
    let first = (LOWEST / spacing) as usize;
    let last = ((HIGHEST / spacing) as usize).min(amplitudes.len().saturating_sub(4));
    let loudest = amplitudes[first..last].iter().copied().fold(0.0, f32::max);
    if loudest < SILENCE {
        return false;
    }
    let is_peak = |place: usize| amplitudes[place] > loudest * 0.03 && (place - 3..=place + 3).all(|near| amplitudes[near] <= amplitudes[place]);
    for place in (first.max(3)..last).filter(|place| is_peak(*place)) {
        // The true frequency is between two values: the top of the parabola through three of them.
        let (before, at, after) = (amplitudes[place - 1].max(1e-9).ln(), amplitudes[place].ln(), amplitudes[place + 1].max(1e-9).ln());
        let curvature = before - 2.0 * at + after;
        let offset = if curvature < -1e-6 { (0.5 * (before - after) / curvature).clamp(-0.5, 0.5) } else { 0.0 };
        // Octaves above the C at 16.35 hertz.
        let octaves = ((place as f32 + offset) * spacing / 16.351_598).log2();
        let step = (octaves.fract() * STEPS as f32).round() as usize % STEPS;
        // Each block counts the same, and a soft note counts for more than its amplitude: the ear hears it so too.
        steps[step] += f64::from((amplitudes[place] / loudest).sqrt());
    }
    true
}

/// Gives the weight of each note from C on, with the tuning that puts the most weight near the middle of the notes.
fn notes_of(steps: &[f64; STEPS]) -> [f64; 12] {
    let near_note = |tuning: usize, note: usize, reach: usize| (0..=2 * reach).map(|step| steps[(note * STEPS_IN_SEMITONE + tuning + STEPS + step - reach) % STEPS]).sum::<f64>();
    let in_tune = |tuning: &usize| (0..12).map(|note| near_note(*tuning, note, 1)).sum::<f64>();
    // From half a semitone below to nearly half a semitone above. The middle comes first, so that it wins when all are equal.
    let half = STEPS_IN_SEMITONE / 2;
    let tunings = [0].into_iter().chain((1..=half).flat_map(|step| [step, STEPS - step])).filter(|tuning| *tuning != half);
    let tuning = tunings.fold((0, f64::MIN), |best, tuning| if in_tune(&tuning) > best.1 * 1.000_001 || best.1 == f64::MIN { (tuning, in_tune(&tuning)) } else { best }).0;
    std::array::from_fn(|note| near_note(tuning, note, 3))
}

/// Gives how alike two lists are: 1 when they rise and fall together.
fn correlation(one: impl Fn(usize) -> f64, other: &[f64; 12]) -> f64 {
    let mean = |value: &dyn Fn(usize) -> f64| (0..12).map(value).sum::<f64>() / 12.0;
    let (one_mean, other_mean) = (mean(&one), mean(&|note| other[note]));
    let (mut product, mut one_square, mut other_square) = (0.0, 0.0, 0.0);
    for note in 0..12 {
        let (first, second) = (one(note) - one_mean, other[note] - other_mean);
        product += first * second;
        one_square += first * first;
        other_square += second * second;
    }
    product / (one_square * other_square).sqrt().max(1e-12)
}

impl KeyListener {
    pub fn new(sample_rate: u32) -> KeyListener {
        // A block of at least 0.6 seconds: two notes a semitone apart are then apart in the spectrum too.
        let size = (sample_rate as usize * 6 / 10).next_power_of_two();
        KeyListener { spectrum: Spectrum::new(size), spacing: sample_rate as f32 / size as f32, steps: [0.0; STEPS], block_count: 0 }
    }

    /// Adds samples of one channel.
    pub fn push(&mut self, mono: &[f32]) {
        let (spacing, steps, block_count) = (self.spacing, &mut self.steps, &mut self.block_count);
        self.spectrum.push(mono, |amplitudes| *block_count += usize::from(add_notes(amplitudes, spacing, steps)));
    }

    /// Gives the key, or the reason why it is not known.
    pub fn finish(self) -> Result<Key, String> {
        if self.block_count < FEWEST_BLOCKS {
            return Err("too short or too quiet to hear a key".into());
        }
        let notes = notes_of(&self.steps);
        let (most, mean) = (notes.iter().copied().fold(0.0, f64::max), notes.iter().sum::<f64>() / 12.0);
        if most <= 0.0 || (most - mean) / mean < LEAST_CONTRAST {
            return Err("no notes stand out".into());
        }
        if notes.iter().filter(|weight| **weight >= most / 10.0).count() < FEWEST_NOTES {
            return Err("too few different notes for a key".into());
        }
        let fit = |tonic: usize, is_minor: bool| correlation(|note| notes[(note + tonic) % 12], if is_minor { &MINOR } else { &MAJOR });
        let mut keys: Vec<(f64, usize, bool)> = (0..24).map(|number| (fit(number % 12, number >= 12), number % 12, number >= 12)).collect();
        keys.sort_by(|one, other| other.0.total_cmp(&one.0));
        let ((best, tonic, is_minor), next) = (keys[0], keys[1].0);
        let confidence = best.max(0.0) * ((best - next) / CLEAR_LEAD).min(1.0);
        if confidence < LEAST_CONFIDENCE {
            return Err(format!("the notes fit more than one key, or none well (a confidence of {confidence:.2})"));
        }
        Ok(Key { tonic, is_minor, confidence })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_sounds::{any_notes, noise, speech_like, Song};

    fn key_of(sample_rate: u32, sound: &[f32]) -> Result<Key, String> {
        let mut listener = KeyListener::new(sample_rate);
        sound.chunks(1_000).for_each(|block| listener.push(block));
        listener.finish()
    }

    /// Checks every key with three rows of chords, in three tunings, half of them with drums and noise. "Unknown" is
    /// allowed for a few; another key is not.
    #[test]
    fn known_keys_are_found() {
        let mut unknown = Vec::new();
        for number in 0..72 {
            let (tonic, is_minor, chords, has_drums) = (number % 12, number / 12 % 2 == 1, number / 24, number % 2 == 0);
            let song = Song { tonic, is_minor, chords, has_drums, noise: if has_drums { 0.05 } else { 0.0 }, tuning: [440.0, 442.0, 432.0][number % 3], seed: number as u64 + 1, beats_per_minute: 110.0 };
            match key_of(16_000, &song.play(16_000, 18.0)) {
                Ok(key) => assert_eq!((key.tonic, key.is_minor), (tonic, is_minor), "{number}: {key:?}"),
                Err(reason) => unknown.push((number, reason)),
            }
        }
        assert!(unknown.len() <= 7, "{unknown:?}");
    }

    #[test]
    fn what_has_no_key_has_none() {
        for seed in 1..=8 {
            for sound in [noise(seed, 16_000, 20.0), speech_like(seed, 16_000, 20.0), any_notes(seed, 16_000, 20.0)] {
                assert!(key_of(16_000, &sound).is_err(), "{seed}");
            }
        }
        let wave = |frequency: f32| (0..320_000).map(move |sample| 0.2 * (std::f32::consts::TAU * frequency * sample as f32 / 16_000.0).sin());
        assert_eq!(key_of(16_000, &wave(440.0).collect::<Vec<_>>()).unwrap_err(), "too few different notes for a key");
        let chord: Vec<f32> = wave(261.6).zip(wave(329.6)).zip(wave(392.0)).map(|((one, two), three)| one + two + three).collect();
        assert!(key_of(16_000, &chord).is_err(), "one chord");
        assert!(key_of(16_000, &[0.0; 320_000]).is_err() && key_of(16_000, &[]).is_err());
    }
}
