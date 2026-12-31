// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! MATCH: the gain that brings a recording to a wanted loudness while it plays
//! (WardBeckSystems/WBSps.ca-Site-building-tools#155). Nothing is written to a file.
//!
//! The loudness is the one that was measured before and stored (`wbs_audio_profile`), found by the checksum of the audio.
//! The rule for the gain is that of all players (`wbs_fault_detectors::matched`): a gain upward stops where the true peak
//! reaches the ceiling. What was not measured plays with no gain, and the status says why.

use crate::library::{MeasuredAs, ProgrammeFacts};
use std::path::Path;
use wbs_audio_profile::read_profile;
use wbs_fault_detectors::matched::{common_loudness, Levels, Match, TARGET_LOUDNESS};

/// Gives the stored levels of a programme, as a stereo player plays it. An error is the reason why there are none.
///
/// Only a player of two channels: the profile gives the levels for that one.
pub(crate) fn stored_levels(facts: &ProgrammeFacts, folder: &Path, channel_count: usize) -> Result<Levels, String> {
    if channel_count != 2 {
        return Err("the loudness is stored for a stereo player, and this one is not".into());
    }
    let MeasuredAs { audio_sha256, gain_decibels } = facts.measured_as.clone()?;
    let profile = read_profile(folder, &audio_sha256)?.ok_or("the recording was not measured yet")?;
    let levels = profile.stereo_levels(&audio_sha256)?;
    Ok(Levels { loudness: levels.loudness + gain_decibels, true_peak: levels.true_peak + gain_decibels })
}

/// Gives the loudness at which players that are compared all play, when each of them was measured.
pub(crate) fn compared_loudness(levels: &[&Result<Levels, String>]) -> f64 {
    let known: Vec<Levels> = levels.iter().filter_map(|levels| levels.as_ref().ok().copied()).collect();
    if known.len() == levels.len() { common_loudness(known, TARGET_LOUDNESS) } else { TARGET_LOUDNESS }
}

/// Gives the factor of a gain.
pub(crate) fn factor(matched: Option<Match>) -> f64 {
    matched.map_or(1.0, |matched| 10f64.powf(matched.gain_decibels / 20.0))
}
