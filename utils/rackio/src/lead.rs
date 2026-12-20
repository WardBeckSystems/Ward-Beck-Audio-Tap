// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The clock of a mixing module: which of its inputs tells how many frames to mix now.
//!
//! Why: the first open input was the clock. On 2026-12-16 channel 1 of the console was the equaliser of its own sub-group 1:
//! the mixer waited for audio that only the mixer could make, and MASTER, SUB and the auxiliary bus stopped for good. An input in
//! such a loop is no clock while it runs either: its rate is that of the round trip, not 48 kilohertz.
//!
//! The rule: an input stays the clock while it gives frames in real time. One that stands still for 60 milliseconds, or is
//! more than 5 % off over a second, gives the clock to the next input that moves. With no such input, the wall clock is the
//! clock, so the mixer always runs.

use std::time::{Duration, Instant};

/// The time without frames after which an input is not the clock. Why: longer than the 40 millisecond chunks of a browser.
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
    /// Makes a clock for a module at `rate` hertz.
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
    /// input go, down to the frames given: what waited in it while it was not the clock is not time of the output.
    /// `available` gives the new frames of each input (None: not open), `largest_block` is the largest block.
    pub fn frames(&mut self, available: &[Option<usize>], largest_block: usize, now: Instant) -> usize {
        let frame_count = match self.at {
            Some(clock_input) => match available.get(clock_input).copied().flatten() {
                // Not more than `largest_block`: a mixer that may write only so much now (wbs_mxl
                // `ClockedWriter::room`) leaves the rest in the input for the next block (Tap #62).
                Some(input_frames) if input_frames > 0 => input_frames.min(largest_block),
                Some(_) if now - self.last < STALL => return 0,
                _ => {
                    self.drop_lead(clock_input, now);
                    self.next(available, largest_block, now)
                }
            },
            None => self.next(available, largest_block, now),
        };
        if frame_count == 0 {
            return 0;
        }
        // The wall clock keeps the part of a frame that is left. Why: at 5 milliseconds a pass, half a frame lost each
        // time is 2 milliseconds a second, and the output slipped 50 milliseconds (a gap) every 15 seconds
        // (Ward-Beck-Audio-Tap#52).
        self.last = match self.at {
            None if frame_count < largest_block => (self.last + Duration::from_secs_f64(frame_count as f64 / self.rate)).min(now),
            _ => now,
        };
        self.frames += frame_count;
        let checked_time = now - self.from;
        if checked_time >= CHECK {
            if let Some(clock_input) = self.at {
                if (self.frames as f64 / (checked_time.as_secs_f64() * self.rate) - 1.0).abs() > 0.05 {
                    self.drop_lead(clock_input, now);
                }
            }
            (self.from, self.frames) = (now, 0);
        }
        frame_count
    }

    fn drop_lead(&mut self, input: usize, now: Instant) {
        self.at = None;
        self.bans.retain(|ban| ban.0 != input);
        self.bans.push((input, now));
    }

    /// Takes the first input that moves and did not fail lately, else the frames of the wall clock.
    fn next(&mut self, available: &[Option<usize>], largest_block: usize, now: Instant) -> usize {
        self.bans.retain(|ban| now - ban.1 < BAN);
        let wall = ((now - self.last).as_secs_f64() * self.rate) as usize;
        if let Some(input) = (0..available.len())
            .find(|input| available[*input].is_some_and(|input_frames| input_frames > 0) && !self.bans.iter().any(|ban| ban.0 == *input))
        {
            self.at = Some(input);
            // The check starts at the last block, not now: this block is of the time since then.
            (self.from, self.frames) = (self.last, 0);
            // Not more than the time that went by. Why: what waited in the input is not time of the output.
            return available[input].unwrap_or(0).min(wall.max(1)).min(largest_block);
        }
        wall.min(largest_block)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs the mixer for `seconds`, in steps of 1 millisecond. `feed(millisecond, mixed)` gives the frames that came
    /// into each input in this step. Gives the frames that were mixed, and the last clock.
    fn run(seconds: u64, mut feed: impl FnMut(u64, usize) -> Vec<usize>) -> (usize, Option<usize>) {
        let start = Instant::now();
        let mut lead = Lead::new(48000, start);
        let (mut have, mut all, mut mixed) = (Vec::new(), 0, 0);
        for millisecond in 1..=seconds * 1000 {
            let fed = feed(millisecond, mixed);
            have.resize(fed.len(), 0);
            have.iter_mut().zip(&fed).for_each(|(waiting, fed_frames)| *waiting = (*waiting + fed_frames).min(4800));
            let was = lead.at();
            mixed = lead.frames(&have.iter().map(|waiting| Some(*waiting)).collect::<Vec<_>>(), 4800, start + Duration::from_millis(millisecond));
            if let Some(clock_input) = lead.at().filter(|_| lead.at() != was) {
                have[clock_input] = mixed;
            }
            have.iter_mut().for_each(|waiting| *waiting -= mixed.min(*waiting));
            all += mixed;
        }
        (all, lead.at())
    }
    fn near(frame_count: usize, seconds: usize) -> bool {
        frame_count.abs_diff(seconds * 48000) < 48000 / 10
    }

    #[test]
    fn a_good_input_is_the_clock() {
        let (mixed, at) = run(5, |millisecond, _| vec![0, if millisecond % 16 == 0 { 768 } else { 0 }, 48]);
        assert!(near(mixed, 5), "{mixed}");
        assert_eq!(at, Some(2), "the first that moved");
    }

    #[test]
    fn an_input_fed_by_the_mixer_itself_does_not_stop_it() {
        // Input 0 gives back what was mixed in the step before; input 1 is a good one.
        let (mixed, at) = run(20, |_, mixed| vec![mixed, 48]);
        assert!(near(mixed, 20), "{mixed}");
        assert_eq!(at, Some(1));
        // The loop alone: the wall clock keeps it in real time.
        let (mixed, _) = run(20, |_, mixed| vec![mixed]);
        assert!(mixed.abs_diff(20 * 48000) < 48000, "{mixed}");
        // The loop as it was on the console: it gives nothing at all.
        let (mixed, at) = run(5, |_, _| vec![0]);
        assert!(near(mixed, 5) && at.is_none(), "{mixed}");
    }

    /// Why: the matrix and the places lost part of a frame each pass, and their outputs slipped (5,819 times in a day).
    #[test]
    fn the_wall_clock_loses_no_frames() {
        let start = Instant::now();
        let mut lead = Lead::new(48000, start);
        let mut all = 0;
        for pass in 1..=10_000u64 {
            all += lead.frames(&[None], 4800, start + Duration::from_micros(pass * 5063));
        }
        let want = (10_000.0 * 0.005063 * 48000.0) as usize;
        assert!(all.abs_diff(want) <= 1, "{all} of {want}");
    }

    #[test]
    fn a_clock_that_stops_or_runs_slow_gives_way() {
        let (mixed, at) = run(10, |millisecond, _| vec![if millisecond < 3000 { 48 } else { 0 }, 48]);
        assert!(near(mixed, 10), "{mixed}");
        assert_eq!(at, Some(1));
        let (mixed, at) = run(20, |_, _| vec![24, 48]);
        assert!(mixed > 19 * 48000, "{mixed}");
        assert_eq!(at, Some(1));
    }

    /// Why: the faders take only the frames that keep their outputs within 40 milliseconds of the clock (wbs_mxl
    /// `ClockedWriter::room`). The clock input must give no more than that, and keep its place as the clock: the rest
    /// waits in the input (Tap #62).
    #[test]
    fn the_clock_input_gives_no_more_than_the_largest_block() {
        let start = Instant::now();
        let mut lead = Lead::new(48000, start);
        assert_eq!(lead.frames(&[Some(960)], 4800, start + Duration::from_millis(20)), 960);
        assert_eq!(lead.at(), Some(0));
        assert_eq!(lead.frames(&[Some(3863)], 1000, start + Duration::from_millis(40)), 1000);
        assert_eq!(lead.at(), Some(0));
        let mut all = 0;
        for pass in 3..=200u64 {
            all += lead.frames(&[Some(1960)], 1000, start + Duration::from_millis(pass * 20));
        }
        assert_eq!(all, 198 * 1000, "each block at most max, and the input stays the clock");
        assert_eq!(lead.at(), Some(0));
    }
}
