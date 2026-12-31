// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The loudness of a file: the sliding windows and the gates of ITU-R BS.1770-4, EBU (European Broadcasting Union) Tech
//! 3341 and Tech 3342.
//!
//! It takes the K-weighted mean square of each grain of 10 milliseconds.
//!
//! - Momentary (400 milliseconds) and short-term (3 seconds) maxima: the window moves by one grain. Why: Tech 3341 tests
//!   10 and 13 start a tone at any time and allow 0.1 LU (Loudness Units); a step of 100 milliseconds reads 0.6 LU low.
//! - Integrated loudness: blocks of 400 milliseconds each 100 milliseconds, absolute gate -70 LUFS (Loudness Units
//!   relative to Full Scale), relative gate 10 LU under the mean. A last block that is not full does not count.
//! - Loudness range: the short-term loudness each 100 milliseconds, relative gate 20 LU under the mean, from the 10th to
//!   the 95th percentile.
//!
//! Every block is kept (8 bytes for each 100 milliseconds) so that the gates are exact. The live meters sort them into
//! steps of 0.1 LU, because their programme has no end.

use crate::report::Reading;
use std::collections::VecDeque;
use wbs_fault_detectors::loudness::{loudness_of, ABSOLUTE_GATE};

/// Grains in one second.
pub(crate) const GRAINS_PER_SECOND: usize = 100;
/// The windows in grains.
const MOMENTARY_GRAINS: usize = 40;
const SHORT_TERM_GRAINS: usize = 300;
/// The step of the gating blocks, in grains.
const STEP_GRAINS: usize = 10;
/// The relative gates, LU under the mean.
const INTEGRATED_GATE: f64 = 10.0;
const RANGE_GATE: f64 = 20.0;
/// The percentiles of the loudness range.
const RANGE_LOW: f64 = 0.10;
const RANGE_HIGH: f64 = 0.95;

/// Why there is no reading.
const SHORTER_THAN_MOMENTARY: &str = "the file is shorter than 400 milliseconds";
const SHORTER_THAN_SHORT_TERM: &str = "the file is shorter than 3 seconds";
const UNDER_THE_GATE: &str = "nothing is over the absolute gate of -70 LUFS";

/// The loudness of one programme, or of one channel alone.
#[derive(Default)]
pub(crate) struct Loudness {
    /// The mean squares of the last 3 seconds, the newest last.
    recent: VecDeque<f64>,
    grain_count: usize,
    largest_momentary: Option<f64>,
    largest_short_term: Option<f64>,
    momentary_blocks: Vec<f64>,
    short_term_blocks: Vec<f64>,
}

/// Gives the mean of the values over `gate_loudness`, both as mean squares.
fn mean_over(mean_squares: &[f64], gate_loudness: f64) -> Option<f64> {
    let gate = 10f64.powf((gate_loudness + 0.691) / 10.0);
    let (sum, count) = mean_squares.iter().filter(|mean_square| **mean_square > gate).fold((0.0, 0u64), |(sum, count), mean_square| (sum + mean_square, count + 1));
    (count > 0).then(|| sum / count as f64)
}

/// Gives the level of the relative gate, `under` LU under the mean of what passes the absolute gate.
fn relative_gate(mean_squares: &[f64], under: f64) -> Option<f64> {
    Some((loudness_of(mean_over(mean_squares, ABSOLUTE_GATE)?) - under).max(ABSOLUTE_GATE))
}

/// Gives the loudness of the largest window. `short`: why there was no window.
fn maximum(largest: Option<f64>, short: &str) -> Reading {
    match largest {
        None => Reading::not_measured(short),
        Some(mean_square) => Reading::level(loudness_of(mean_square), "LUFS"),
    }
}

impl Loudness {
    /// Takes the weighted mean square of the next grain.
    pub fn grain(&mut self, mean_square: f64) {
        if self.recent.len() == SHORT_TERM_GRAINS {
            self.recent.pop_front();
        }
        self.recent.push_back(mean_square);
        self.grain_count += 1;
        let on_step = self.grain_count.is_multiple_of(STEP_GRAINS);
        // Summed anew each time: a running sum would keep the rounding of a loud part in the silence after it.
        if let Some(momentary) = self.window(MOMENTARY_GRAINS) {
            self.largest_momentary = Some(self.largest_momentary.unwrap_or(0.0).max(momentary));
            if on_step {
                self.momentary_blocks.push(momentary);
            }
        }
        if let Some(short_term) = self.window(SHORT_TERM_GRAINS) {
            self.largest_short_term = Some(self.largest_short_term.unwrap_or(0.0).max(short_term));
            if on_step {
                self.short_term_blocks.push(short_term);
            }
        }
    }

    /// Gives the mean of the last `grain_count` grains. None: there are not so many yet.
    fn window(&self, grain_count: usize) -> Option<f64> {
        let first = self.recent.len().checked_sub(grain_count)?;
        Some(self.recent.range(first..).sum::<f64>() / grain_count as f64)
    }

    pub fn maximum_momentary(&self) -> Reading {
        maximum(self.largest_momentary, SHORTER_THAN_MOMENTARY)
    }

    pub fn maximum_short_term(&self) -> Reading {
        maximum(self.largest_short_term, SHORTER_THAN_SHORT_TERM)
    }

    pub fn integrated(&self) -> Reading {
        if self.momentary_blocks.is_empty() {
            return Reading::not_measured(SHORTER_THAN_MOMENTARY);
        }
        let gated = relative_gate(&self.momentary_blocks, INTEGRATED_GATE).and_then(|gate| mean_over(&self.momentary_blocks, gate));
        gated.map_or_else(|| Reading::not_measured(UNDER_THE_GATE), |mean_square| Reading::measured(loudness_of(mean_square), "LUFS"))
    }

    pub fn range(&self) -> Reading {
        if self.short_term_blocks.is_empty() {
            return Reading::not_measured(SHORTER_THAN_SHORT_TERM);
        }
        let Some(gate) = relative_gate(&self.short_term_blocks, RANGE_GATE) else { return Reading::not_measured(UNDER_THE_GATE) };
        let mut levels: Vec<f64> = self.short_term_blocks.iter().map(|mean_square| loudness_of(*mean_square)).filter(|level| *level >= gate).collect();
        levels.sort_by(f64::total_cmp);
        let percentile = |share: f64| levels.get(((levels.len().max(1) - 1) as f64 * share).round() as usize);
        match (percentile(RANGE_LOW), percentile(RANGE_HIGH)) {
            (Some(low), Some(high)) => Reading::measured(high - low, "LU"),
            _ => Reading::not_measured(UNDER_THE_GATE),
        }
    }
}
