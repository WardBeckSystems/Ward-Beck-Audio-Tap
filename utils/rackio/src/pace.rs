// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The pace of a module's loop: short passes while there is sound, long ones once everything was silent for a while.
//!
//! Why: an awake Tap with nothing routed still ran each mixer on its 1-5 ms loop, mixing silence: about 50 % of one
//! core over 64 processes (Ward-Beck-Audio-Tap#38, 2026-12-18), the faders alone 11 %. A loop that rests still runs
//! every frame (bigger blocks, so the clocks, the ramps and the DSP state stay right) and still writes its outputs.
//!
//! Two rest lengths:
//! - [`REST_WAKE`] (80 ms) for a rack module, a place, an endpoint (apps/racks worker.rs, venues, COMS endpoint.rs).
//! - [`MIXER_REST`] (20 ms) for a mixer whose outputs may feed an AES67 transmitter (faders, router, COMS matrix,
//!   P160, paging): it stays under the transmitter's 40 ms pre-roll and under the 60 ms after which a reader gives
//!   the clock away (lead.rs), so a resting mixer neither starves a transmitter nor loses its place as the clock.

use std::time::{Duration, Instant};

/// The level under which a sample is silence (-100 dBFS). Why: a loop rests only when what it hears is below this.
pub const QUIET: f64 = 1e-5;
/// How long a loop keeps its short pace after the last sound in or out: the tails (release, hold, an echo, a fade)
/// ring out first.
pub const TAIL: Duration = Duration::from_secs(4);
/// The pass of a resting rack module: one block each 80 ms (under MAX_BLOCK, 100 ms, so the source does not skip ahead).
pub const REST_WAKE: Duration = Duration::from_millis(80);
/// The pass of a resting mixer: 20 ms. Why: see the file comment.
pub const MIXER_REST: Duration = Duration::from_millis(20);

/// Tells if a block of f32 channels carries sound. Why: a loop rests only when its inputs and outputs are silent.
pub fn loud(chans: &[Vec<f32>]) -> bool {
    chans.iter().any(|c| c.iter().any(|v| v.abs() as f64 > QUIET))
}

/// Tells if a block of f64 channels carries sound. Why: the mixers keep f64 blocks.
pub fn loud64(chans: &[Vec<f64>]) -> bool {
    chans.iter().any(|c| loud_slice(c))
}

/// Tells if one f64 channel carries sound.
pub fn loud_slice(c: &[f64]) -> bool {
    c.iter().any(|v| v.abs() > QUIET)
}

/// The pace of a loop: `active` while there is sound, `rest` once everything was silent for [`TAIL`].
#[derive(Clone, Debug)]
pub struct Pace {
    sound: Instant,
    active: Duration,
    rest: Duration,
}

impl Pace {
    /// A pace that starts awake (a new source plays at once), with passes of `active` and, at rest, `rest`.
    pub fn new(now: Instant, active: Duration, rest: Duration) -> Pace {
        Pace { sound: now, active, rest }
    }
    /// Gives the sleep after a pass that `heard` sound (in or out) at `now`. Why: the one rule of the loop's pace.
    pub fn after(&mut self, heard: bool, now: Instant) -> Duration {
        if heard {
            self.sound = now;
        }
        if self.resting(now) { self.rest } else { self.active }
    }
    /// Tells if the loop rests now (silent for TAIL). Why: a loop can skip work that only matters with sound.
    pub fn resting(&self, now: Instant) -> bool {
        now.duration_since(self.sound) >= TAIL
    }
    /// Wakes the loop as if it heard sound: a change by the user (a route, a key) runs at the short pace at once.
    pub fn wake(&mut self, now: Instant) {
        self.sound = now;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MAX_BLOCK;

    #[test]
    fn silence_rests_after_the_tail_and_sound_wakes_at_once() {
        let t0 = Instant::now();
        let mut p = Pace::new(t0, Duration::from_millis(2), REST_WAKE);
        assert_eq!(p.after(false, t0 + Duration::from_secs(1)), Duration::from_millis(2), "within the tail");
        assert_eq!(p.after(false, t0 + TAIL), REST_WAKE, "silence after the tail rests");
        assert_eq!(p.after(true, t0 + Duration::from_secs(10)), Duration::from_millis(2), "sound wakes at once");
        assert_eq!(p.after(false, t0 + Duration::from_secs(13)), Duration::from_millis(2));
        assert_eq!(p.after(false, t0 + Duration::from_secs(14)), REST_WAKE);
        p.wake(t0 + Duration::from_secs(15));
        assert!(!p.resting(t0 + Duration::from_secs(15)));
    }

    #[test]
    fn a_rest_pass_stays_under_the_skip_and_the_pre_roll() {
        // At rest a pass reads approx. one rest of audio; it must stay under MAX_BLOCK, or the reader skips ahead.
        assert!((REST_WAKE.as_secs_f64() * 48000.0) < MAX_BLOCK as f64);
        // A mixer's rest stays under an AES67 pre-roll (1920 frames, 40 ms) and the 60 ms stall of lead.rs.
        assert!(MIXER_REST < Duration::from_millis(40));
    }

    #[test]
    fn quiet_is_silence() {
        assert!(!loud(&[vec![0.0, 1e-6, -1e-6]]));
        assert!(loud(&[vec![0.0], vec![0.001]]));
        assert!(!loud64(&[vec![0.0; 8]]));
        assert!(loud64(&[vec![0.0, -0.5]]));
    }
}
