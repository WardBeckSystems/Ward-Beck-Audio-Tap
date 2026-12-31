// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The phase correlation of a stereo file: +1 the same in both channels, 0 unrelated, -1 inverted.

use crate::loudness::GRAINS_PER_SECOND;
use crate::report::Reading;
use std::collections::VecDeque;

/// The window of the lowest correlation, as in the live meter: 400 milliseconds, each 100 milliseconds.
const WINDOW_GRAINS: usize = GRAINS_PER_SECOND * 4 / 10;
const STEP_GRAINS: usize = GRAINS_PER_SECOND / 10;

/// The sums of left × right, left² and right².
#[derive(Clone, Copy, Default)]
struct Sums {
    product: f64,
    left: f64,
    right: f64,
    frame_count: usize,
}

impl Sums {
    fn plus(self, other: &Sums) -> Sums {
        Sums { product: self.product + other.product, left: self.left + other.left, right: self.right + other.right, frame_count: self.frame_count + other.frame_count }
    }

    /// None: a channel has a mean square of `floor` or less.
    fn correlation(&self, floor: f64) -> Option<f64> {
        let least = floor * self.frame_count as f64;
        (self.left > least && self.right > least).then(|| (self.product / (self.left * self.right).sqrt()).clamp(-1.0, 1.0))
    }
}

pub(crate) struct Pair {
    /// The mean square under which a channel of a window is silent.
    floor: f64,
    whole: Sums,
    window: VecDeque<Sums>,
    grain_count: usize,
    lowest: Option<f64>,
    windows_with_sound: u64,
    windows_out_of_phase: u64,
}

impl Pair {
    /// `threshold`: the level of silence, linear.
    pub fn new(threshold: f64) -> Pair {
        Pair { floor: threshold * threshold, whole: Sums::default(), window: VecDeque::new(), grain_count: 0, lowest: None, windows_with_sound: 0, windows_out_of_phase: 0 }
    }

    pub fn grain(&mut self, left: &[f64], right: &[f64]) {
        let mut sums = Sums { frame_count: left.len(), ..Sums::default() };
        for (left, right) in left.iter().zip(right) {
            sums.product += left * right;
            sums.left += left * left;
            sums.right += right * right;
        }
        self.whole = self.whole.plus(&sums);
        if self.window.len() == WINDOW_GRAINS {
            self.window.pop_front();
        }
        self.window.push_back(sums);
        self.grain_count += 1;
        if self.window.len() < WINDOW_GRAINS || !self.grain_count.is_multiple_of(STEP_GRAINS) {
            return;
        }
        if let Some(correlation) = self.window.iter().fold(Sums::default(), Sums::plus).correlation(self.floor) {
            self.lowest = Some(self.lowest.map_or(correlation, |lowest| lowest.min(correlation)));
            self.windows_with_sound += 1;
            self.windows_out_of_phase += u64::from(correlation < 0.0);
        }
    }

    /// Gives the correlation of the whole file, the lowest of a window, and the share of the windows under 0.
    pub fn readings(&self) -> [Reading; 3] {
        let no_window = || Reading::not_measured("no 400 milliseconds with sound in both channels");
        let whole = self.whole.correlation(0.0).map_or_else(|| Reading::not_measured("a channel is silent"), |value| Reading::measured(value, "correlation"));
        let lowest = self.lowest.map_or_else(no_window, |value| Reading::measured(value, "correlation"));
        let share = if self.windows_with_sound == 0 { no_window() } else { Reading::measured(self.windows_out_of_phase as f64 / self.windows_with_sound as f64, "share") };
        [whole, lowest, share]
    }
}
