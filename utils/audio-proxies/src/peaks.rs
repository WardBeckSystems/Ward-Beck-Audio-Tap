// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The peak files: the lowest and the highest sample of each group of samples, at several zoom levels.
//!
//! The format is the one of BBC audiowaveform, version 2 (`.dat`), one file for each zoom level. Why: no part of the Tap
//! had a peak file yet, this one is simple and documented, and ready players of waveforms on pages read it. All numbers
//! have the little end first:
//!
//! ```text
//! 0   i32  version: 2
//! 4   u32  flags: 0 = 16-bit values
//! 8   i32  sample rate
//! 12  i32  samples for each point
//! 16  u32  number of points
//! 20  i32  number of channels
//! 24  for each point, for each channel: i16 lowest, i16 highest
//! ```
//!
//! The lowest value is rounded down and the highest up to 16 bits, so the drawn wave always holds the audio.

use crate::wave::{sample_value, Format, SampleFormat};
use std::io::Write;

/// The samples for each point of each zoom level, the finest first. Each is a multiple of the one before.
pub const LEVELS: [u32; 5] = [256, 1_024, 4_096, 16_384, 65_536];
/// The size of the header of a peak file.
pub const HEADER_SIZE: u64 = 24;
/// The size of one point of one channel.
const PAIR_SIZE: u64 = 4;

/// The lowest and the highest value of a group of samples of one channel.
pub type Pair = (i16, i16);
/// A pair that has seen no sample.
const NOTHING: (i32, i32) = (i32::MAX, i32::MIN);

/// Gives the number of points of `frames` frames at a zoom level.
pub fn points(frames: u64, samples_per_point: u32) -> u64 {
    frames.div_ceil(u64::from(samples_per_point))
}

/// Gives the size of the peak file of `frames` frames at a zoom level.
pub fn file_size(frames: u64, channels: usize, samples_per_point: u32) -> u64 {
    HEADER_SIZE + points(frames, samples_per_point) * channels as u64 * PAIR_SIZE
}

/// Gives the size of one point of all channels, in bytes.
pub fn point_size(channels: usize) -> u64 {
    channels as u64 * PAIR_SIZE
}

/// Gives the header of a peak file.
pub fn header(sample_rate: u32, samples_per_point: u32, points: u64, channels: usize) -> [u8; HEADER_SIZE as usize] {
    let mut bytes = [0u8; HEADER_SIZE as usize];
    for (place, number) in bytes.chunks_exact_mut(4).zip([2, 0, sample_rate, samples_per_point, points as u32, channels as u32]) {
        place.copy_from_slice(&number.to_le_bytes());
    }
    bytes
}

/// Rounds a pair to 16 bits: the lowest down, the highest up.
fn rounded((lowest, highest): (i32, i32)) -> Pair {
    ((lowest >> 16) as i16, ((i64::from(highest) + 0xFFFF) >> 16).min(i64::from(i16::MAX)) as i16)
}

/// Puts the frames in `bytes` into `pairs`, one for each channel.
fn measure(sample: SampleFormat, bytes: &[u8], pairs: &mut [(i32, i32)]) {
    for frame in bytes.chunks_exact(sample.size() * pairs.len()) {
        for (pair, stored) in pairs.iter_mut().zip(frame.chunks_exact(sample.size())) {
            let value = sample_value(sample, stored);
            *pair = (pair.0.min(value), pair.1.max(value));
        }
    }
}

/// One zoom level that is being made.
struct Level<Output> {
    output: Output,
    /// How many points of the level below make one point of this one.
    group: usize,
    seen: usize,
    pairs: Vec<Pair>,
}

/// Makes every zoom level in one pass over the audio. It holds one point of each level in memory, whatever the length.
pub struct PeakMaker<Output: Write> {
    format: Format,
    levels: Vec<Level<Output>>,
    raw: Vec<(i32, i32)>,
}

impl<Output: Write> PeakMaker<Output> {
    /// Writes the header of each file. `outputs` has one file for each of LEVELS.
    pub fn new(format: Format, frames: u64, outputs: Vec<Output>) -> std::io::Result<PeakMaker<Output>> {
        let mut levels = Vec::new();
        let mut finer = LEVELS[0];
        for (mut output, samples_per_point) in outputs.into_iter().zip(LEVELS) {
            output.write_all(&header(format.sample_rate, samples_per_point, points(frames, samples_per_point), format.channels))?;
            levels.push(Level { output, group: (samples_per_point / finer) as usize, seen: 0, pairs: vec![(i16::MAX, i16::MIN); format.channels] });
            finer = samples_per_point;
        }
        Ok(PeakMaker { format, levels, raw: vec![NOTHING; format.channels] })
    }

    /// Adds audio. Every block but the last has a multiple of LEVELS[0] frames. Each point of the finest level goes to
    /// `seen` too, for the picture.
    pub fn add(&mut self, bytes: &[u8], mut seen: impl FnMut(&[Pair])) -> std::io::Result<()> {
        let whole = bytes.len() - bytes.len() % self.format.frame_size();
        for group in bytes[..whole].chunks(LEVELS[0] as usize * self.format.frame_size()) {
            self.raw.fill(NOTHING);
            measure(self.format.sample, group, &mut self.raw);
            let pairs: Vec<Pair> = self.raw.iter().map(|pair| rounded(*pair)).collect();
            seen(&pairs);
            self.give(0, &pairs)?;
        }
        Ok(())
    }

    /// Adds one point of the level below to level `number`, and goes on to the next level when that point is full.
    fn give(&mut self, number: usize, finer: &[Pair]) -> std::io::Result<()> {
        let Some(level) = self.levels.get_mut(number) else { return Ok(()) };
        for (pair, other) in level.pairs.iter_mut().zip(finer) {
            *pair = (pair.0.min(other.0), pair.1.max(other.1));
        }
        level.seen += 1;
        if level.seen < level.group { Ok(()) } else { self.write_point(number) }
    }

    /// Writes the point of level `number` and starts a new one.
    fn write_point(&mut self, number: usize) -> std::io::Result<()> {
        let level = &mut self.levels[number];
        for (lowest, highest) in &level.pairs {
            level.output.write_all(&lowest.to_le_bytes())?;
            level.output.write_all(&highest.to_le_bytes())?;
        }
        let pairs = std::mem::replace(&mut level.pairs, vec![(i16::MAX, i16::MIN); self.format.channels]);
        level.seen = 0;
        self.give(number + 1, &pairs)
    }

    /// Writes the last points, which can hold fewer samples, and gives the files back.
    pub fn finish(mut self) -> std::io::Result<Vec<Output>> {
        for number in 0..self.levels.len() {
            if self.levels[number].seen > 0 {
                self.write_point(number)?;
            }
        }
        for level in &mut self.levels {
            level.output.flush()?;
        }
        Ok(self.levels.into_iter().map(|level| level.output).collect())
    }
}
