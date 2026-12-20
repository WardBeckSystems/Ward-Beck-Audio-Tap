// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The grain clock: a tick every 20 milliseconds; a tick whose time passed while a late grain ran is dropped, not queued.
//!
//! Why: GPU (Graphics Processing Unit) audit R.1 and the deadline rule (docs/GPU.md §6): analysis runs at a 20–100 milliseconds grain and a late grain is
//! not heard, so it is dropped. A queue would only make every later grain late too (and grow without end when the
//! GPU stalls). After a late grain the worker runs the newest tick at once and counts the ones between as dropped.

use std::time::Duration;

/// What to do at time `now` (since the start).
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    /// Sleep until this time, then ask again.
    Sleep(Duration),
    /// Run grain `index` now; `dropped` ticks before it were dropped.
    Run { index: u64, dropped: u64 },
}

/// The clock. Pure (the caller gives the time), so that the test can drive it.
pub struct Tick {
    grain: Duration,
    next: u64,
}

impl Tick {
    /// A clock of `grain` ticks; the first grain is at one grain after the start.
    pub fn new(grain: Duration) -> Tick {
        Tick { grain, next: 1 }
    }

    /// The step at `now` (since the start). Why: see the file comment.
    pub fn step(&mut self, now: Duration) -> Step {
        let passed = (now.as_nanos() / self.grain.as_nanos()) as u64;
        if passed < self.next {
            return Step::Sleep(self.grain * self.next as u32);
        }
        let dropped = passed - self.next;
        self.next = passed + 1;
        Step::Run { index: passed, dropped }
    }

    /// The time of tick `index`. Why: the lag of a grain is measured from it.
    pub fn at(&self, index: u64) -> Duration {
        self.grain * index as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn milliseconds(count: u64) -> Duration {
        Duration::from_millis(count)
    }

    #[test]
    fn a_late_grain_drops_the_ticks_it_overran_and_queues_none() {
        let mut tick = Tick::new(milliseconds(20));
        assert_eq!(tick.step(milliseconds(5)), Step::Sleep(milliseconds(20)));
        assert_eq!(tick.step(milliseconds(20)), Step::Run { index: 1, dropped: 0 });
        // on time: grain 1 took 3 milliseconds
        assert_eq!(tick.step(milliseconds(23)), Step::Sleep(milliseconds(40)));
        assert_eq!(tick.step(milliseconds(40)), Step::Run { index: 2, dropped: 0 });
        // grain 2 took 75 milliseconds (a GPU stall): ticks 3, 4 and 5 passed meanwhile; 3 and 4 are dropped, 5 runs now
        assert_eq!(tick.step(milliseconds(115)), Step::Run { index: 5, dropped: 2 });
        // and the clock is back on its grid: no backlog of the three missed grains
        assert_eq!(tick.step(milliseconds(117)), Step::Sleep(milliseconds(120)));
        assert_eq!(tick.step(milliseconds(120)), Step::Run { index: 6, dropped: 0 });
        // a stall of one whole second drops 49 grains, runs one
        assert_eq!(tick.step(milliseconds(1121)), Step::Run { index: 56, dropped: 49 });
        assert_eq!(tick.step(milliseconds(1125)), Step::Sleep(milliseconds(1140)));
    }
}
