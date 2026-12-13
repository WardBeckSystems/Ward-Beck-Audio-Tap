// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The clocked writer: a running cursor on the TAI media clock, for a writer whose audio comes from a network.
//!
//! Why a separate file: the rule "write at a running cursor, go back to now when it drifts more than 100 ms" is one
//! job. The AES67 receivers (apps/receivers publish.rs) and the NDI receivers (NDI.WBSps.ca rx.rs) use this one
//! copy of the rule (NDI.WBSps.ca#2).

use crate::{write_planar_at, MxlFlow};

/// A running cursor on the TAI media clock (samples since the epoch at the flow's rate), with a count of slips.
///
/// Why: audio from a network comes in bursts. The cursor keeps the samples one after the other in the ring, without
/// gaps. When the cursor is more than 100 ms from "now", it goes back to "now", and that is one slip.
#[derive(Debug, Default, Clone)]
pub struct ClockedWriter {
    /// The media-clock sample where the next write starts. 0: not anchored yet.
    cursor: u64,
    /// The number of times that the cursor went back to "now" after it was anchored.
    pub slips: u64,
}

/// Gives "now" on the TAI media clock at `rate` Hz, in samples since the epoch.
///
/// Why: the cursor and the flow's head use the same clock, so that a reader finds the samples at their time.
pub fn media_now(rate: u32) -> u64 {
    (crate::current_tai_ns() as u128 * rate as u128 / 1_000_000_000) as u64
}

impl ClockedWriter {
    /// Gives the media-clock position for a block of `n` samples that arrives at `now`, and moves the cursor past
    /// the block. A cursor more than `rate / 10` (100 ms) from `now − n` goes back to `now − n`.
    ///
    /// Why: a burst writer (one packet each time) keeps its packets without gaps, and stays near "now".
    pub fn place(&mut self, now: u64, n: usize, rate: u32) -> u64 {
        let live = now.saturating_sub(n as u64);
        if self.cursor == 0 || self.cursor.abs_diff(live) > rate as u64 / 10 {
            if self.cursor != 0 {
                self.slips += 1;
            }
            self.cursor = live;
        }
        let at = self.cursor;
        self.cursor += n as u64;
        at
    }

    /// Gives the number of samples from the cursor to `now`: the samples that a paced writer must write now. A
    /// cursor that is not anchored, or more than 100 ms from `now`, goes back to `now − 5 ms` (a slip, after the
    /// first time).
    ///
    /// Why: a paced writer writes on the clock, not when the audio arrives. It asks this each tick and writes
    /// exactly that many samples, so that the ring gets `rate` samples each second.
    pub fn due(&mut self, now: u64, rate: u32) -> usize {
        let late = rate as u64 / 10;
        if self.cursor == 0 || now.saturating_sub(self.cursor) > late || self.cursor > now + late {
            if self.cursor != 0 {
                self.slips += 1;
            }
            self.cursor = now.saturating_sub(rate as u64 / 200);
        }
        now.saturating_sub(self.cursor) as usize
    }

    /// Writes `chans` into `flow` at the cursor (see `place`), with `now` as the time of the block's end.
    ///
    /// Why: a paced writer reads the clock one time each tick, and gives the same `now` to `due` and here.
    pub fn write_at(&mut self, flow: &MxlFlow, now: u64, chans: &[Vec<f64>]) {
        let n = chans.iter().map(Vec::len).min().unwrap_or(0);
        if n == 0 {
            return;
        }
        let at = self.place(now, n, flow.sample_rate);
        write_planar_at(flow, at, chans);
    }

    /// Writes `chans` into `flow` at the cursor, with the clock's "now" as the time of the block's end.
    ///
    /// Why: a burst writer writes each packet when it arrives.
    pub fn write(&mut self, flow: &MxlFlow, chans: &[Vec<f64>]) {
        self.write_at(flow, media_now(flow.sample_rate), chans);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Why: packets that come in bursts (3 at once, then a wait) must go into the ring one after the other.
    #[test]
    fn bursts_are_contiguous() {
        let rate = 48000;
        let mut w = ClockedWriter::default();
        let mut now = 1_000_000_000u64;
        let mut next = None;
        for burst in 0..50 {
            for _ in 0..3 {
                let at = w.place(now + burst % 3 * 48, 48, rate);
                if let Some(p) = next {
                    assert_eq!(at, p);
                }
                next = Some(at + 48);
            }
            now += 144;
        }
        assert_eq!(w.slips, 0);
    }

    /// Why: after a 200 ms gap the cursor is 200 ms in the past; it goes back to "now" one time.
    #[test]
    fn gap_reanchors_once() {
        let rate = 48000;
        let mut w = ClockedWriter::default();
        let a = w.place(1_000_000, 480, rate);
        assert_eq!(a, 1_000_000 - 480);
        let b = w.place(1_000_000 + 480 + 9600, 480, rate);
        assert_eq!(b, 1_000_000 + 9600);
        assert_eq!(w.slips, 1);
    }

    /// Why: a paced writer that asks each 5 ms writes exactly the samples of 5 ms, and a stall of 200 ms is one slip.
    #[test]
    fn due_paces_and_slips() {
        let rate = 48000;
        let mut w = ClockedWriter::default();
        let mut now = 5_000_000u64;
        assert_eq!(w.due(now, rate), 240);
        assert_eq!(w.place(now, 240, rate), now - 240);
        for _ in 0..10 {
            now += 240;
            let n = w.due(now, rate);
            assert_eq!(n, 240);
            assert_eq!(w.place(now, n, rate), now - 240);
        }
        assert_eq!(w.slips, 0);
        now += 9600;
        assert_eq!(w.due(now, rate), 240);
        assert_eq!(w.slips, 1);
    }
}
