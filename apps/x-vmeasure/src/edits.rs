// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The X775's numbers from the average luma: AVG LUMA, its LOW and HIGH, EDITS (scene cuts) and EDIT TEMPO.
//!
//! Why a separate file: the detector is one job, with no I/O, so it is tested on its own. Its control elements are
//! SPOG's meter-input (LikeDotAudio, ours: `avg_luma`, `edits`, `edit_tempo`, the SENS pills, a tempo over the last
//! 40 cuts). SPOG diffs a luma histogram per frame in the browser; the Tap has only the scope's mean luma (its
//! `luma_mean_code` gauge, read each 200 ms), so a cut here is a jump of the mean of at least SENS % between two
//! reads. A cut between two shots of the same brightness is not seen; that is the price of numbers without pictures.

use std::collections::VecDeque;

/// The cuts kept for the tempo. Why: SPOG keeps 40.
const KEEP: usize = 40;
/// No second cut within this many seconds of one. Why: a dissolve or a flash over two reads is one edit.
const HOLD_S: f64 = 0.4;

/// Gives the luma in % of the BT.709 range from a 10-bit code (64 = 0 %, 940 = 100 %). Why: the readout is in %.
pub fn pct(code: f64) -> f64 {
    (code - 64.0) / (940.0 - 64.0) * 100.0
}

/// The detector of one input. Why: the X775 meters one source; a new source starts it again.
#[derive(Clone, Debug, Default)]
pub struct Edits {
    /// the cuts counted since the start or RESET
    pub count: u64,
    /// the lowest and highest average luma, %
    pub low: Option<f64>,
    pub high: Option<f64>,
    times: VecDeque<f64>,
    last: Option<f64>,
    last_cut: Option<f64>,
}

impl Edits {
    /// Starts again (RESET, or a new source). Why: SPOG's reset.
    pub fn reset(&mut self) {
        *self = Edits::default();
    }

    /// Feeds one read at time `t` (s): the average luma in % (None: no luma now, e.g. no signal). Gives true when it
    /// is a cut. `sens`: the jump in % that counts as a cut.
    pub fn feed(&mut self, t: f64, luma: Option<f64>, sens: f64) -> bool {
        let Some(y) = luma else {
            // no picture: the next picture is not a cut from the last one
            self.last = None;
            return false;
        };
        self.low = Some(self.low.map_or(y, |l| l.min(y)));
        self.high = Some(self.high.map_or(y, |h| h.max(y)));
        let cut = self.last.is_some_and(|p| (y - p).abs() >= sens) && self.last_cut.is_none_or(|c| t - c >= HOLD_S);
        self.last = Some(y);
        if cut {
            self.count += 1;
            self.last_cut = Some(t);
            self.times.push_back(t);
            if self.times.len() > KEEP {
                self.times.pop_front();
            }
        }
        cut
    }

    /// Gives the EDIT TEMPO: cuts a minute over the kept cuts (0 below two). Why: SPOG's `editTempo`.
    pub fn tempo(&self) -> f64 {
        match (self.times.front(), self.times.back()) {
            (Some(a), Some(b)) if self.times.len() >= 2 && b > a => 60.0 * (self.times.len() - 1) as f64 / (b - a),
            _ => 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_are_percent_of_the_legal_range() {
        assert_eq!(pct(64.0), 0.0);
        assert_eq!(pct(940.0), 100.0);
        assert!((pct(502.0) - 50.0).abs() < 1e-9);
    }

    #[test]
    fn a_jump_is_a_cut_and_the_tempo_counts_them() {
        let mut e = Edits::default();
        assert!(!e.feed(0.0, Some(40.0), 8.0), "the first read is no cut");
        assert!(!e.feed(0.2, Some(44.0), 8.0), "a small change is no cut");
        assert!(e.feed(0.4, Some(70.0), 8.0));
        assert!(!e.feed(0.6, Some(20.0), 8.0), "held off: one edit");
        assert!(e.feed(2.4, Some(60.0), 8.0));
        assert!(!e.feed(2.6, None, 8.0));
        assert!(!e.feed(2.8, Some(5.0), 8.0), "after no picture: no cut");
        assert!(e.feed(4.4, Some(50.0), 8.0));
        assert_eq!(e.count, 3);
        // 3 cuts over 4 s: 2 gaps → 30 a minute
        assert!((e.tempo() - 30.0).abs() < 1e-9);
        assert_eq!((e.low, e.high), (Some(5.0), Some(70.0)));
        e.reset();
        assert_eq!((e.count, e.tempo(), e.low), (0, 0.0, None));
    }
}
