// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! From a stored profile to the levels that a player matches with (WardBeckSystems/WBSps.ca-Site-building-tools#155).
//!
//! Why: a player that reads a long recording from the disk cannot measure it first. The rule for the gain is
//! `wbs_fault_detectors::matched`, the same for all players. The gain is for the player alone: no file is written.

use crate::report::Profile;
use wbs_fault_detectors::matched::Levels;

/// How much louder one channel is when the left and the right loudspeaker both play it, decibels.
const MONO_ON_BOTH_SIDES: f64 = 3.010_299_956_639_812;

impl Profile {
    /// Gives the levels of the recording as a stereo player plays it: one channel goes to both sides.
    ///
    /// `audio_sha256` is the checksum of the audio that will play now. An error is the reason why the file plays
    /// unmatched: the audio changed since it was measured, an older engine measured it, it was not measured, or it has
    /// more channels than the player plays.
    pub fn stereo_levels(&self, audio_sha256: &str) -> Result<Levels, String> {
        if !self.audio_sha256.eq_ignore_ascii_case(audio_sha256) {
            return Err("the audio changed since it was measured".into());
        }
        if !self.is_current() {
            return Err(format!("measured by engine {}, this is engine {}", self.tool.engine, crate::ENGINE_VERSION));
        }
        let louder = match self.file.channel_count {
            1 => MONO_ON_BOTH_SIDES,
            2 => 0.0,
            channel_count => return Err(format!("the profile is of {channel_count} channels, the player plays two")),
        };
        let reading = |name: &str| {
            let reading = self.measure(name).ok_or_else(|| format!("the profile has no {name}"))?;
            reading.value().filter(|value| value.is_finite()).ok_or_else(|| reading.reason().unwrap_or("silence").to_string())
        };
        Ok(Levels { loudness: reading("integrated_loudness")? + louder, true_peak: reading("true_peak")? })
    }
}
