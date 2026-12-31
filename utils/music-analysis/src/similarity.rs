// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A TRIAL (WardBeckSystems/WBSps.ca-Site-building-tools#151): which recordings sound alike. Nothing uses it unless it is asked for.
//!
//! Each recording gets 20 numbers that a person can understand: how its energy is shared between twelve bands, how bright and
//! how noisy it is, how much it moves, how often something starts, and how long it is. Two recordings are alike when these are.
//! There is no trained model and no outside service. It does not know what a sound is: rain and applause are alike to it.
//!
//! The level does not count: a quiet copy of a sound is the same sound. similarity_tests.rs measures how good it is.

use crate::spectrum::Spectrum;
use crate::{Heard, Recording};
use std::path::Path;

/// The number of this way of working. Numbers of another version are not compared.
pub const VERSION: u32 = 1;
const BANDS: usize = 12;
/// How many numbers a recording has.
pub const COUNT: usize = BANDS + 8;
/// The lowest and the highest frequency that count, in hertz.
const LOWEST: f32 = 50.0;
const HIGHEST: f32 = 16_000.0;
/// What is this far below the loudest is not counted, in decibels: a block below the loudest block is a gap, and a frequency
/// or a band below the loudest one of its block is empty. Why: there is the hiss of the recording, and not the sound.
const REACH: f32 = 40.0;
/// A block below this level is a gap too.
const SILENCE: f32 = -90.0;
/// A rise of the level by this many decibels from one block to the next is a start.
const START: f32 = 6.0;

/// The numbers of one recording.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Likeness(pub [f32; COUNT]);

/// One side of a sound: its name, its numbers in the list, how far apart two unlike sounds are in it, and how much it counts.
struct Side {
    name: &'static str,
    range: std::ops::Range<usize>,
    unlike: f32,
    weight: f32,
}

/// The distances are set by what the numbers mean, and not by a search for the best result.
const SIDES: [Side; 8] = [
    Side { name: "balance of the frequencies", range: 0..BANDS, unlike: 12.0, weight: 2.0 },
    Side { name: "brightness", range: 12..13, unlike: 1.5, weight: 1.0 },
    Side { name: "change of brightness", range: 13..14, unlike: 0.7, weight: 0.5 },
    Side { name: "noisiness", range: 14..15, unlike: 12.0, weight: 1.0 },
    Side { name: "change of level", range: 15..17, unlike: 8.0, weight: 1.0 },
    Side { name: "starts in a second", range: 17..18, unlike: 1.5, weight: 1.0 },
    Side { name: "gaps", range: 18..19, unlike: 0.4, weight: 0.5 },
    Side { name: "length", range: 19..20, unlike: 3.0, weight: 0.25 },
];

/// How alike two recordings are.
#[derive(Clone, Debug, PartialEq)]
pub struct Comparison {
    /// 1: the same numbers. 0.5: as far apart as two unlike sounds.
    pub likeness: f32,
    /// The sides in which they are most alike, and the one in which they differ most. Why: a person can see the reason.
    pub alike_in: [&'static str; 2],
    pub differ_in: &'static str,
}

impl Likeness {
    pub fn compare(&self, other: &Likeness) -> Comparison {
        let mut apart: Vec<(f32, &Side)> = SIDES
            .iter()
            .map(|side| {
                let squares = self.0[side.range.clone()].iter().zip(&other.0[side.range.clone()]).map(|(one, two)| (one - two).powi(2)).sum::<f32>();
                ((squares / side.range.len() as f32).sqrt() / side.unlike, side)
            })
            .collect();
        let weights = SIDES.iter().map(|side| side.weight).sum::<f32>();
        let distance = (apart.iter().map(|(far, side)| side.weight * far * far).sum::<f32>() / weights).sqrt();
        apart.sort_by(|one, two| one.0.total_cmp(&two.0));
        Comparison { likeness: 1.0 / (1.0 + distance), alike_in: [apart[0].1.name, apart[1].1.name], differ_in: apart[SIDES.len() - 1].1.name }
    }
}

/// What one block of sound has.
struct Block {
    /// In decibels.
    level: f32,
    /// The share of each band, in decibels below the level.
    shares: [f32; BANDS],
    /// The middle of the energy, in octaves above `LOWEST`.
    brightness: f32,
    /// In decibels: 0 is white noise, and far below 0 is a tone.
    flatness: f32,
}

/// Listens to a sound and gives its numbers.
pub struct LikenessListener {
    spectrum: Spectrum,
    spacing: f32,
    blocks: Vec<Block>,
}

/// So little power that it changes nothing, and still not zero. Why: zero has no logarithm.
const NEXT_TO_NOTHING: f32 = 1e-18;

fn decibels(power: f32) -> f32 {
    10.0 * power.max(NEXT_TO_NOTHING).log10()
}

/// Gives the mean and the standard deviation.
fn mean_and_spread(values: impl Iterator<Item = f32> + Clone) -> (f32, f32) {
    let count = values.clone().count().max(1) as f32;
    let mean = values.clone().sum::<f32>() / count;
    (mean, (values.map(|value| (value - mean).powi(2)).sum::<f32>() / count).sqrt())
}

fn block_of(amplitudes: &[f32], spacing: f32) -> Block {
    let octaves_of_all = (HIGHEST / LOWEST).log2();
    let first = (LOWEST / spacing).ceil().max(1.0) as usize;
    let last = ((HIGHEST / spacing) as usize).min(amplitudes.len());
    let loudest = amplitudes[first.min(last)..last].iter().copied().fold(0.0, f32::max);
    let floor = (loudest * 10f32.powf(-REACH / 20.0)).powi(2) + NEXT_TO_NOTHING;
    let (mut bands, mut whole, mut weighted, mut logarithms, mut count) = ([0.0f32; BANDS], 0.0f32, 0.0f32, 0.0f32, 0usize);
    for (place, amplitude) in amplitudes.iter().enumerate().take(last).skip(first) {
        let (power, octaves) = ((amplitude * amplitude).max(floor), (place as f32 * spacing / LOWEST).log2());
        bands[((octaves / octaves_of_all * BANDS as f32) as usize).min(BANDS - 1)] += power;
        whole += power;
        weighted += power * octaves;
        logarithms += power.ln();
        count += 1;
    }
    let count = count.max(1) as f32;
    let whole = whole.max(NEXT_TO_NOTHING);
    Block { level: decibels(whole), shares: bands.map(|band| decibels(band / whole).max(-REACH)), brightness: weighted / whole, flatness: decibels((logarithms / count).exp()) - decibels(whole / count) }
}

impl LikenessListener {
    pub fn new(sample_rate: u32) -> LikenessListener {
        // A block of 20 to 40 milliseconds.
        let size = (sample_rate as usize / 45).next_power_of_two();
        LikenessListener { spectrum: Spectrum::new(size), spacing: sample_rate as f32 / size as f32, blocks: Vec::new() }
    }

    /// Adds samples of one channel.
    pub fn push(&mut self, mono: &[f32]) {
        let (spacing, blocks) = (self.spacing, &mut self.blocks);
        self.spectrum.push(mono, |amplitudes| blocks.push(block_of(amplitudes, spacing)));
    }

    /// Gives the numbers. An error: there is nothing to hear. `seconds`: the length of the recording.
    pub fn finish(self, seconds: f64) -> Result<Likeness, String> {
        let loudest = self.blocks.iter().map(|block| block.level).fold(f32::MIN, f32::max);
        let is_heard = |block: &&Block| block.level > (loudest - REACH).max(SILENCE);
        let heard: Vec<&Block> = self.blocks.iter().filter(is_heard).collect();
        if heard.is_empty() {
            return Err("too short or too quiet to compare".into());
        }
        let mut numbers = [0.0; COUNT];
        for (band, number) in numbers[..BANDS].iter_mut().enumerate() {
            *number = mean_and_spread(heard.iter().map(|block| block.shares[band])).0;
        }
        let (brightness, change_of_brightness) = mean_and_spread(heard.iter().map(|block| block.brightness));
        let (_, change_of_level) = mean_and_spread(heard.iter().map(|block| block.level));
        let steps: Vec<f32> = self.blocks.windows(2).map(|pair| pair[1].level.max(loudest - REACH) - pair[0].level.max(loudest - REACH)).collect();
        let starts = steps.iter().filter(|step| **step > START).count() as f32;
        let rest = [
            brightness,
            change_of_brightness,
            mean_and_spread(heard.iter().map(|block| block.flatness)).0,
            change_of_level,
            mean_and_spread(steps.iter().copied()).1,
            (1.0 + starts / seconds.max(0.1) as f32).log2(),
            1.0 - heard.len() as f32 / self.blocks.len() as f32,
            seconds.max(0.1).log2() as f32,
        ];
        numbers[BANDS..].copy_from_slice(&rest);
        Ok(Likeness(numbers))
    }
}

/// Listens to the WAVE file at `path`, at most to its first `most_seconds`.
pub fn likeness_of(path: &Path, most_seconds: u32, stop: &dyn Fn() -> bool) -> Result<(Likeness, Heard), String> {
    let recording = Recording::open(path)?;
    let mut listener = LikenessListener::new(recording.sample_rate());
    let heard = recording.listen(most_seconds, stop, |mono| listener.push(mono))?;
    Ok((listener.finish(heard.seconds)?, heard))
}

#[cfg(test)]
#[path = "similarity_tests.rs"]
mod tests;
