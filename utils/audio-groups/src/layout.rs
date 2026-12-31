// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! For which loudspeakers a group is: the words of SMPTE (Society of Motion Picture and Television Engineers)
//! ST 2110-30, table 1, and of ST 377-42, table 4.

use serde::{Deserialize, Serialize};
use std::fmt::{Display, Formatter, Result as Written};

/// The layout of the channels of a group, in the order that the standard gives them.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Layout {
    Mono,
    DualMono,
    Stereo,
    /// Left total and right total: surround sound coded in two channels.
    MatrixStereo,
    /// 5.1: left, right, centre, low-frequency effects, left surround, right surround.
    Surround51,
    /// 7.1: as 5.1, then the two rear surround channels.
    Surround71,
    /// 22.2, which has 24 channels: more than a flow has here.
    Surround222,
    /// This many channels, 1 to 64, whose layout is not known.
    Undefined(u8),
    /// 5.1.4, with four channels above.
    Height514,
    /// 7.1.4, with four channels above.
    Height714,
    /// The coded signal of immersive sound. It is carried and named, never decoded here.
    ImmersiveBitstream,
    /// A describing voice, and the data channel that controls its mix.
    AudioDescriptionStudioSignal,
}

const WORDS: [(Layout, &str); 11] = [
    (Layout::Mono, "M"),
    (Layout::DualMono, "DM"),
    (Layout::Stereo, "ST"),
    (Layout::MatrixStereo, "LtRt"),
    (Layout::Surround51, "51"),
    (Layout::Surround71, "71"),
    (Layout::Surround222, "222"),
    (Layout::Height514, "514"),
    (Layout::Height714, "714"),
    (Layout::ImmersiveBitstream, "IAB"),
    (Layout::AudioDescriptionStudioSignal, "ADSS"),
];

impl Layout {
    /// Gives the number of channels. None: the layout does not say it.
    pub fn channel_count(self) -> Option<u16> {
        Some(match self {
            Layout::Mono => 1,
            Layout::DualMono | Layout::Stereo | Layout::MatrixStereo | Layout::AudioDescriptionStudioSignal => 2,
            Layout::Surround51 => 6,
            Layout::Surround71 => 8,
            Layout::Surround222 => 24,
            Layout::Undefined(count) => u16::from(count),
            Layout::Height514 => 10,
            Layout::Height714 => 12,
            Layout::ImmersiveBitstream => return None,
        })
    }

    /// Tells whether `channel-order` of ST 2110-30 has a word for the layout.
    pub(crate) fn is_in_channel_order(self) -> bool {
        !matches!(self, Layout::Height514 | Layout::Height714 | Layout::ImmersiveBitstream | Layout::AudioDescriptionStudioSignal)
    }
}

impl TryFrom<String> for Layout {
    type Error = String;

    fn try_from(text: String) -> Result<Layout, String> {
        if let Some((layout, _)) = WORDS.iter().find(|(_, word)| *word == text) {
            return Ok(*layout);
        }
        let count = text.strip_prefix('U').filter(|count| count.len() == 2 && count.bytes().all(|digit| digit.is_ascii_digit()));
        match count.and_then(|count| count.parse().ok()) {
            Some(count @ 1..=64) => Ok(Layout::Undefined(count)),
            _ => Err(format!("{text:?} is not a layout that this program knows: {}, or U01 to U64", WORDS.map(|(_, word)| word).join(", "))),
        }
    }
}

impl From<Layout> for String {
    fn from(layout: Layout) -> String {
        layout.to_string()
    }
}

impl Display for Layout {
    fn fmt(&self, text: &mut Formatter) -> Written {
        match self {
            Layout::Undefined(count) => write!(text, "U{count:02}"),
            known => text.write_str(WORDS.iter().find(|(layout, _)| layout == known).map_or("", |(_, word)| word)),
        }
    }
}
