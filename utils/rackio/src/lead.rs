// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The clock of a mixing module: which of its inputs tells how many frames to mix now.
//!
//! Why: the first open input was the clock. On 2026-12-16 channel 1 of the console was the EQ of its own sub-group 1:
//! the mixer waited for audio that only the mixer could make, and MASTER, SUB and AUX stopped for good. An input in
//! such a loop is no clock while it runs either: its rate is that of the round trip, not 48 kHz.
//!
//! The rule: an input stays the clock while it gives frames in real time. One that stands still for 60 ms, or is more
//! than 5 % off over a second, gives the clock to the next input that moves. With no such input, the wall clock is the
//! clock, so the mixer always runs.

use std::time::{Duration, Instant};

/// The time without frames after which an input is not the clock. Why: longer than the 40 ms chunks of a browser.
const STALL: Duration = Duration::from_millis(60);
/// The time over which the rate of the clock is checked. Why: a block of jitter must be small against it.
const CHECK: Duration = Duration::from_secs(1);
/// The time for which an input that failed is not taken again. Why: a loop moves as soon as the mixer runs.
const BAN: Duration = Duration::from_secs(10);

/// The choice of the clock, kept from block to block.
pub struct Lead {
    rate: f64,
    at: Option<usize>,
    /// The last time that frames were given, and the start and the frames of the check.
    last: Instant,
    from: Instant,
    frames: usize,
    bans: Vec<(usize, Instant)>,
}

impl Lead {
    /// Makes a clock for a module at `rate` Hz.
    pub fn new(rate: u32, now: Instant) -> Lead {
        Lead { rate: rate as f64, at: None, last: now, from: now, frames: 0, bans: Vec::new() }
    }

    /// Starts again. Why: the inputs changed, or the module slept.
    pub fn reset(&mut self, now: Instant) {
        *self = Lead::new(self.rate as u32, now);
    }

    /// Gives the input that is the clock now (None: the wall clock). Why: a test and a face can show it.
    pub fn at(&self) -> Option<usize> {
        self.at
    }

    /// Gives the frames to mix now (0: wait). When `at` is another input after this call, let the old audio of that
    /// input go, down to the frames given: what waited in it while it was not the clock is not time of the output. `avail` gives the new frames of each input (None: not open), `max` is the
    /// largest block.
    pub fn frames(&mut self, avail: &[Option<usize>], max: usize, now: Instant) -> usize {
        let n = match self.at {
            Some(i) => match avail.get(i).copied().flatten() {
                // Not more than `max`: a mixer that may write only so much now (wbs_mxl `ClockedWriter::room`) leaves
                // the rest in the input for the next block (Tap #62).
                Some(n) if n > 0 => n.min(max),
                Some(_) if now - self.last < STALL => return 0,
                _ => {
                    self.drop_lead(i, now);
                    self.next(avail, max, now)
                }
            },
            None => self.next(avail, max, now),
        };
        if n == 0 {
            return 0;
        }
        // The wall clock keeps the part of a frame that is left. Why: at 5 ms a pass, half a frame lost each time is 2 ms
        // a second, and the output slipped 50 ms (a gap) every 15 s (Ward-Beck-Audio-Tap#52).
        self.last = match self.at {
            None if n < max => (self.last + Duration::from_secs_f64(n as f64 / self.rate)).min(now),
            _ => now,
        };
        self.frames += n;
        let t = now - self.from;
        if t >= CHECK {
            if let Some(i) = self.at {
                if (self.frames as f64 / (t.as_secs_f64() * self.rate) - 1.0).abs() > 0.05 {
                    self.drop_lead(i, now);
                }
            }
            (self.from, self.frames) = (now, 0);
        }
        n
    }

    fn drop_lead(&mut self, i: usize, now: Instant) {
        self.at = None;
        self.bans.retain(|b| b.0 != i);
        self.bans.push((i, now));
    }

    /// Takes the first input that moves and did not fail lately, else the frames of the wall clock.
    fn next(&mut self, avail: &[Option<usize>], max: usize, now: Instant) -> usize {
        self.bans.retain(|b| now - b.1 < BAN);
        let wall = ((now - self.last).as_secs_f64() * self.rate) as usize;
        if let Some(i) = (0..avail.len()).find(|i| avail[*i].is_some_and(|n| n > 0) && !self.bans.iter().any(|b| b.0 == *i)) {
            self.at = Some(i);
            // The check starts at the last block, not now: this block is of the time since then.
            (self.from, self.frames) = (self.last, 0);
            // Not more than the time that went by. Why: what waited in the input is not time of the output.
            return avail[i].unwrap_or(0).min(wall.max(1)).min(max);
        }
        wall.min(max)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs the mixer for `secs`, in steps of 1 ms. `feed(ms, mixed)` gives the frames that came into each input in
    /// this step. Gives the frames that were mixed, and the last clock.
    fn run(secs: u64, mut feed: impl FnMut(u64, usize) -> Vec<usize>) -> (usize, Option<usize>) {
        let t0 = Instant::now();
        let mut l = Lead::new(48000, t0);
        let (mut have, mut all, mut n) = (Vec::new(), 0, 0);
        for ms in 1..=secs * 1000 {
            let f = feed(ms, n);
            have.resize(f.len(), 0);
            have.iter_mut().zip(&f).for_each(|(h, f)| *h = (*h + f).min(4800));
            let was = l.at();
            n = l.frames(&have.iter().map(|h| Some(*h)).collect::<Vec<_>>(), 4800, t0 + Duration::from_millis(ms));
            if let Some(i) = l.at().filter(|_| l.at() != was) {
                have[i] = n;
            }
            have.iter_mut().for_each(|h| *h -= n.min(*h));
            all += n;
        }
        (all, l.at())
    }
    fn near(n: usize, secs: usize) -> bool {
        n.abs_diff(secs * 48000) < 48000 / 10
    }

    #[test]
    fn a_good_input_is_the_clock() {
        let (n, at) = run(5, |ms, _| vec![0, if ms % 16 == 0 { 768 } else { 0 }, 48]);
        assert!(near(n, 5), "{n}");
        assert_eq!(at, Some(2), "the first that moved");
    }

    #[test]
    fn an_input_fed_by_the_mixer_itself_does_not_stop_it() {
        // Input 0 gives back what was mixed in the step before; input 1 is a good one.
        let (n, at) = run(20, |_, mixed| vec![mixed, 48]);
        assert!(near(n, 20), "{n}");
        assert_eq!(at, Some(1));
        // The loop alone: the wall clock keeps it in real time.
        let (n, _) = run(20, |_, mixed| vec![mixed]);
        assert!(n.abs_diff(20 * 48000) < 48000, "{n}");
        // The loop as it was on the console: it gives nothing at all.
        let (n, at) = run(5, |_, _| vec![0]);
        assert!(near(n, 5) && at.is_none(), "{n}");
    }

    /// Why: the matrix and the places lost part of a frame each pass, and their outputs slipped (5,819 times in a day).
    #[test]
    fn the_wall_clock_loses_no_frames() {
        let t0 = Instant::now();
        let mut l = Lead::new(48000, t0);
        let mut all = 0;
        for k in 1..=10_000u64 {
            all += l.frames(&[None], 4800, t0 + Duration::from_micros(k * 5063));
        }
        let want = (10_000.0 * 0.005063 * 48000.0) as usize;
        assert!(all.abs_diff(want) <= 1, "{all} of {want}");
    }

    #[test]
    fn a_clock_that_stops_or_runs_slow_gives_way() {
        let (n, at) = run(10, |ms, _| vec![if ms < 3000 { 48 } else { 0 }, 48]);
        assert!(near(n, 10), "{n}");
        assert_eq!(at, Some(1));
        let (n, at) = run(20, |_, _| vec![24, 48]);
        assert!(n > 19 * 48000, "{n}");
        assert_eq!(at, Some(1));
    }

    /// Why: the faders take only the frames that keep their outputs within 40 ms of the clock (wbs_mxl
    /// `ClockedWriter::room`). The clock input must give no more than that, and keep its place as the clock: the rest
    /// waits in the input (Tap #62).
    #[test]
    fn the_clock_input_gives_no_more_than_max() {
        let t0 = Instant::now();
        let mut l = Lead::new(48000, t0);
        assert_eq!(l.frames(&[Some(960)], 4800, t0 + Duration::from_millis(20)), 960);
        assert_eq!(l.at(), Some(0));
        assert_eq!(l.frames(&[Some(3863)], 1000, t0 + Duration::from_millis(40)), 1000);
        assert_eq!(l.at(), Some(0));
        let mut all = 0;
        for k in 3..=200u64 {
            all += l.frames(&[Some(1960)], 1000, t0 + Duration::from_millis(k * 20));
        }
        assert_eq!(all, 198 * 1000, "each block at most max, and the input stays the clock");
        assert_eq!(l.at(), Some(0));
    }
}
