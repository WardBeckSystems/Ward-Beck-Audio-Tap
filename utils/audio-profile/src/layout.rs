// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Which loudspeaker each channel is for, and its weight in the loudness of the programme (ITU-R BS.1770-4 tables 3 and 4).
//!
//! The layout comes from the caller, from the file, or from the number of channels for one and two channels. Any other
//! file has no known layout: its programme loudness is not measured, because a guessed one would look like a fact.

use serde::{Deserialize, Serialize};

/// The loudspeaker bits of a WAVE file.
const LOW_FREQUENCY_EFFECTS: u32 = 0x8;
const BACK_PAIR: u32 = 0x10 | 0x20;
const SIDE_PAIR: u32 = 0x200 | 0x400;
/// The weight of a surround loudspeaker, +1.5 decibels.
const SURROUND_WEIGHT: f64 = 1.41;

/// The layout of the channels.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Layout {
    /// The channels are separate tracks, not one programme.
    Separate,
    Mono,
    Stereo,
    /// The loudspeaker bits of a WAVE file, in the order of the channels.
    Speakers(u32),
}

impl Layout {
    /// Gives the layout named `name`: separate, mono, stereo, 5.0, 5.1, 7.1, or the loudspeaker bits as 0x….
    pub fn named(name: &str) -> Result<Layout, String> {
        match name {
            "separate" => Ok(Layout::Separate),
            "mono" => Ok(Layout::Mono),
            "stereo" => Ok(Layout::Stereo),
            "5.0" => Ok(Layout::Speakers(0x37)),
            "5.1" => Ok(Layout::Speakers(0x3F)),
            "7.1" => Ok(Layout::Speakers(0x63F)),
            _ => {
                let bits = name.strip_prefix("0x").and_then(|digits| u32::from_str_radix(digits, 16).ok()).filter(|bits| *bits != 0);
                bits.map(Layout::Speakers).ok_or_else(|| format!("layout {name}: use separate, mono, stereo, 5.0, 5.1, 7.1 or 0x… (loudspeaker bits)"))
            }
        }
    }

    /// Gives the layout of a file with `channel_count` channels, and who said it. None: nobody did.
    pub(crate) fn of(told: Option<Layout>, speaker_mask: Option<u32>, channel_count: usize) -> (Option<Layout>, &'static str) {
        match (told, speaker_mask, channel_count) {
            (Some(layout), _, _) => (Some(layout), "caller"),
            (None, Some(mask), _) => (Some(Layout::Speakers(mask)), "file"),
            (None, None, 1) => (Some(Layout::Mono), "channel count"),
            (None, None, 2) => (Some(Layout::Stereo), "channel count"),
            _ => (None, "not declared"),
        }
    }

    /// Tells if the two channels are the left and right of one programme.
    pub(crate) fn is_stereo(self) -> bool {
        matches!(self, Layout::Stereo | Layout::Speakers(0x3))
    }

    /// Gives the weight of each channel in the programme. An error says why there is no programme.
    pub(crate) fn weights(self, channel_count: usize) -> Result<Vec<f64>, String> {
        let weights = match self {
            Layout::Separate => return Err("the channels are separate tracks, not one programme".into()),
            Layout::Mono => vec![1.0],
            Layout::Stereo => vec![1.0; 2],
            Layout::Speakers(mask) => (0..u32::BITS).map(|bit| 1 << bit).filter(|speaker| mask & speaker != 0).map(|speaker| speaker_weight(speaker, mask)).collect(),
        };
        if weights.len() == channel_count {
            Ok(weights)
        } else {
            Err(format!("the layout has {} channels, the file has {channel_count}", weights.len()))
        }
    }
}

/// The weight of one loudspeaker. Why the back pair can be either: with no side pair it is the surround of 5.1, at 110
/// degrees; beside a side pair it stands at 135 degrees, out of the range of table 4 (60 to 120 degrees).
fn speaker_weight(speaker: u32, mask: u32) -> f64 {
    let is_surround = speaker & SIDE_PAIR != 0 || (speaker & BACK_PAIR != 0 && mask & SIDE_PAIR == 0);
    match speaker {
        LOW_FREQUENCY_EFFECTS => 0.0,
        _ if is_surround => SURROUND_WEIGHT,
        _ => 1.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The live meters have the 5.1 weights in one function: the same here.
    #[test]
    fn the_weights_of_5_1_are_those_of_the_live_meters() {
        let live: Vec<f64> = (0..6).map(|channel| wbs_fault_detectors::loudness::weight(channel, 6)).collect();
        assert_eq!(Layout::named("5.1").unwrap().weights(6).unwrap(), live);
        assert_eq!(Layout::Speakers(0x60F).weights(6).unwrap(), live, "side in place of back");
        assert_eq!(Layout::named("7.1").unwrap().weights(8).unwrap(), [1.0, 1.0, 1.0, 0.0, 1.0, 1.0, 1.41, 1.41]);
    }

    #[test]
    fn a_layout_is_never_guessed() {
        assert_eq!(Layout::of(None, None, 6), (None, "not declared"));
        assert_eq!(Layout::of(None, Some(0x3F), 6), (Some(Layout::Speakers(0x3F)), "file"));
        assert!(Layout::Stereo.weights(6).is_err() && Layout::Separate.weights(2).is_err() && Layout::named("quad").is_err());
    }
}
