// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Repeated and zero-filled blocks in one channel.
//!
//! - **Repeated** is proven: a stretch is the same, bit for bit, as the stretch of the same length just before it, and
//!   it is a whole number of blocks. Real sound never does this, because it carries noise. A steady test tone can, so
//!   these do not count: a block with a shorter period inside it, more than `MOST_REPEATS` blocks, and a stretch with
//!   silence on either side (a tone burst).
//! - **A zero gap** is only suspected: exact zeros of a whole number of blocks, with sound cut hard on both sides. An
//!   edit can do the same.
//! - Sound that is missing with the two sides joined leaves no proof in the samples. Only the number of frames that the
//!   recorder expected shows it (`Options::expected_frames`).

use crate::report::Event;

/// The most repeats of one block. Why: more of them is a tone or a loop, not a block that was read twice.
const MOST_REPEATS: usize = 8;
/// Samples after the last repeat that can be equal by chance.
const CHANCE: usize = 2;
/// The samples before the first block that must not all be zero.
const BEFORE: usize = 8;
/// A cut is hard when the sample beside it is at least this large (-40 decibels under full scale).
const HARD_CUT: f64 = 0.01;
/// The longest zero gap, seconds. Why: a longer one is a pause or an edit.
const LONGEST_GAP_SECONDS: usize = 1;

/// The search in one channel.
pub(crate) struct BlockSearch {
    channel: usize,
    /// The block sizes, and how many samples up to now are equal to the sample one block before.
    sizes: Vec<(usize, usize)>,
    /// The last samples, and the frame of the first of them.
    history: Vec<f64>,
    history_start: u64,
    keep: usize,
    longest_gap: usize,
    zeros: usize,
    last_sound: f64,
    pub repeated: Vec<Event>,
    pub repeated_count: u64,
    pub zero_gaps: Vec<Event>,
    pub zero_gap_count: u64,
}

/// Tells if `block` has a period of at most half its length: a tone, or a constant.
fn is_periodic(block: &[f64]) -> bool {
    (1..=block.len() / 2).any(|period| block[period..] == block[..block.len() - period])
}

impl BlockSearch {
    pub fn new(channel: usize, sizes: &[usize], rate: u32) -> BlockSearch {
        let longest = sizes.iter().max().copied().unwrap_or(0);
        BlockSearch {
            channel,
            sizes: sizes.iter().map(|size| (*size, 0)).collect(),
            history: Vec::new(),
            history_start: 0,
            keep: longest * (MOST_REPEATS + 2) + BEFORE,
            longest_gap: rate as usize * LONGEST_GAP_SECONDS,
            zeros: 0,
            last_sound: 0.0,
            repeated: Vec::new(),
            repeated_count: 0,
            zero_gaps: Vec::new(),
            zero_gap_count: 0,
        }
    }

    /// Takes the next samples.
    pub fn take(&mut self, samples: &[f64]) {
        let first = self.history.len();
        self.history.extend_from_slice(samples);
        for size_index in 0..self.sizes.len() {
            self.search_repeats(size_index, first);
        }
        self.search_zeros(first);
        if self.history.len() > self.keep * 2 {
            let old = self.history.len() - self.keep;
            self.history.drain(..old);
            self.history_start += old as u64;
        }
    }

    /// Compares the samples from `first` on with those one block before.
    fn search_repeats(&mut self, size_index: usize, first: usize) {
        let (size, mut run) = self.sizes[size_index];
        let mut at = first.max(size);
        while at < self.history.len() {
            // A run of a whole block that starts here or later has this sample in it. Different: go past it.
            let far = at + size - 1;
            if run == 0 && far < self.history.len() && self.history[far] != self.history[far - size] {
                at += size;
                continue;
            }
            if self.history[at] == self.history[at - size] {
                run += 1;
            } else {
                self.end_of_run(at, size, run);
                run = 0;
            }
            at += 1;
        }
        self.sizes[size_index].1 = run;
    }

    /// Judges a run of `run` equal samples that ended before `end`.
    fn end_of_run(&mut self, end: usize, size: usize, run: usize) {
        let repeats = run / size;
        if !(1..=MOST_REPEATS).contains(&repeats) || run % size > CHANCE || self.history[end] == 0.0 {
            return;
        }
        let Some(before) = (end - run).checked_sub(size + BEFORE) else { return };
        let original = before + BEFORE;
        if self.history[before..original].iter().all(|sample| *sample == 0.0) || is_periodic(&self.history[original..original + size]) {
            return;
        }
        self.repeated_count += 1;
        let start_frame = self.history_start + (end - run) as u64;
        keep_first(&mut self.repeated, Event { channel: self.channel, start_frame, frame_count: (repeats * size) as u64 });
    }

    /// Searches the samples from `first` on for zero gaps.
    fn search_zeros(&mut self, first: usize) {
        for at in first..self.history.len() {
            let sample = self.history[at].abs();
            if sample == 0.0 {
                self.zeros += 1;
                continue;
            }
            let zeros = std::mem::take(&mut self.zeros);
            let whole_blocks = zeros > 0 && zeros <= self.longest_gap && self.sizes.iter().any(|(size, _)| zeros.is_multiple_of(*size));
            if whole_blocks && self.last_sound >= HARD_CUT && sample >= HARD_CUT {
                self.zero_gap_count += 1;
                let start_frame = self.history_start + at as u64 - zeros as u64;
                keep_first(&mut self.zero_gaps, Event { channel: self.channel, start_frame, frame_count: zeros as u64 });
            }
            self.last_sound = sample;
        }
    }
}

/// The most places that a profile lists for each channel. The counts have no limit.
pub(crate) const MOST_PLACES: usize = 100;

/// Adds `place` to `places` unless the list is full.
pub(crate) fn keep_first<Place>(places: &mut Vec<Place>, place: Place) {
    if places.len() < MOST_PLACES {
        places.push(place);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Noise as a recorder has it: 24 bit values.
    fn noise(sample_count: usize) -> Vec<f64> {
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        let next = |state: &mut u64| {
            *state ^= *state << 13;
            *state ^= *state >> 7;
            *state ^= *state << 17;
            ((*state >> 41) as f64 - 4_194_304.0) / 8_388_608.0
        };
        (0..sample_count).map(|_| next(&mut state)).collect()
    }

    /// Searches `samples`, given in pieces of a size that is no block size.
    fn search(samples: &[f64]) -> BlockSearch {
        let mut search = BlockSearch::new(3, &[256, 480, 960], 48_000);
        samples.chunks(441).for_each(|piece| search.take(piece));
        search
    }

    #[test]
    fn a_block_read_again_is_found_where_it_is() {
        for (size, repeats) in [(480, 1), (480, 3), (256, 2), (960, 1)] {
            let mut samples = noise(100_000);
            let block = samples[50_000..50_000 + size].to_vec();
            for repeat in 1..=repeats {
                samples.splice(50_000 + size * repeat..50_000 + size * repeat, block.clone());
            }
            let found = search(&samples);
            assert_eq!(found.repeated, [Event { channel: 3, start_frame: 50_000 + size as u64, frame_count: (size * repeats) as u64 }], "{size} {repeats}");
            assert_eq!((found.repeated_count, found.zero_gap_count), (1, 0));
        }
    }

    #[test]
    fn noise_tones_bursts_and_silence_are_no_repeat() {
        let tone = |frequency: f64, sample_count: usize| (0..sample_count).map(move |sample_index| ((sample_index % 48_000) as f64 * frequency / 48_000.0 * std::f64::consts::TAU).sin() * 0.5);
        assert_eq!(search(&noise(200_000)).repeated_count, 0);
        // A table of one period is exact, unlike a sine that is computed for each sample.
        let period: Vec<f64> = tone(1_000.0, 48).collect();
        let steady: Vec<f64> = period.iter().cycle().take(960).copied().collect();
        let mut samples = noise(1_000);
        samples.extend(&steady);
        samples.extend(noise(1_000));
        assert_eq!(search(&samples).repeated_count, 0, "a tone has a shorter period");
        let cycle: Vec<f64> = tone(100.0, 480).collect();
        let mut samples = vec![0.0; 5_000];
        cycle.iter().cycle().take(960).for_each(|sample| samples.push(*sample));
        samples.extend([0.0; 5_000]);
        assert_eq!(search(&samples).repeated_count, 0, "two cycles between silence");
        assert_eq!(search(&vec![0.0; 50_000]).repeated_count, 0);
        assert_eq!(search(&vec![0.25; 50_000]).repeated_count, 0);
    }

    #[test]
    fn a_gap_of_whole_blocks_is_suspected_and_a_fade_is_not() {
        let mut samples = noise(20_000);
        (samples[9_999], samples[10_960]) = (0.3, -0.3);
        samples[10_000..10_960].fill(0.0);
        assert_eq!(search(&samples).zero_gaps, [Event { channel: 3, start_frame: 10_000, frame_count: 960 }]);
        samples[9_999] = 0.001;
        assert_eq!(search(&samples).zero_gap_count, 0, "a soft edge");
        samples[9_999] = 0.3;
        samples[10_960] = 0.0;
        assert_eq!(search(&samples).zero_gap_count, 0, "not a whole number of blocks");
    }
}
