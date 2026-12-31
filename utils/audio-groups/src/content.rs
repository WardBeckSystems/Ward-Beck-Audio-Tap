// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What a group is: the words of SMPTE (Society of Motion Picture and Television Engineers) ST 377-41, tables 2 to 4.

use serde::{Deserialize, Serialize};
use std::fmt::{Display, Formatter, Result as Written};

/// The content of a group. ST 377-41 has more words than these; those are refused by name until they are needed.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub enum Content {
    /// Dialogue, music and effects together: the main programme.
    Primary,
    /// The primary mixed with the description.
    DescriptiveVideo,
    /// The voice that describes the picture, alone.
    VisuallyImpaired,
    /// The primary with a voice-over, usually in another language.
    SecondaryAudioProgramme,
    /// Louder dialogue, for people who are hard of hearing.
    HearingImpaired,
    Dialogue,
    Music,
    Effects,
    FilledEffects,
    MusicAndEffects,
    VoiceOver,
    ProgrammeNarration,
    LiveCommentary,
    /// Silence on purpose.
    Silence,
    /// A private word of one to four letters or digits, without the `x-` before it.
    Private(String),
}

const WORDS: [(Content, &str); 14] = [
    (Content::Primary, "PRM"),
    (Content::DescriptiveVideo, "DV"),
    (Content::VisuallyImpaired, "VI"),
    (Content::SecondaryAudioProgramme, "SAP"),
    (Content::HearingImpaired, "HI"),
    (Content::Dialogue, "DX"),
    (Content::Music, "MX"),
    (Content::Effects, "FX"),
    (Content::FilledEffects, "FFX"),
    (Content::MusicAndEffects, "ME"),
    (Content::VoiceOver, "VO"),
    (Content::ProgrammeNarration, "PNAR"),
    (Content::LiveCommentary, "LCM"),
    (Content::Silence, "MOS"),
];

/// What can be done with a group.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Use {
    /// Ready to be heard.
    #[serde(rename = "FCMP")]
    Finished,
    /// It needs to be mixed with other groups.
    #[serde(rename = "ICMP")]
    Intermediary,
    /// A simple version, mostly mono or stereo.
    #[serde(rename = "SMPL")]
    Simplified,
    /// One element.
    #[serde(rename = "SING")]
    Singular,
}

/// The values that say the purpose of an audio stream in a European transport stream: ETSI (European Telecommunications
/// Standards Institute) European standard 300 468, table J.3.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StreamPurpose {
    /// The values of `audio_type` that are valid; the sender chooses one.
    pub audio_types: &'static [u8],
    pub mix_type: u8,
    pub editorial_classification: u8,
}

impl Content {
    /// Tells whether the content has words by its meaning, so that its language must be said.
    pub(crate) fn has_words(&self) -> bool {
        matches!(
            self,
            Content::DescriptiveVideo
                | Content::VisuallyImpaired
                | Content::SecondaryAudioProgramme
                | Content::HearingImpaired
                | Content::Dialogue
                | Content::VoiceOver
                | Content::ProgrammeNarration
                | Content::LiveCommentary
        )
    }

    /// Tells whether ST 377-41, table 4, allows this use for the content.
    pub(crate) fn allows(&self, usage: Use) -> bool {
        match self {
            Content::Primary | Content::SecondaryAudioProgramme | Content::Silence => matches!(usage, Use::Finished | Use::Simplified),
            Content::HearingImpaired | Content::DescriptiveVideo => usage == Use::Finished,
            Content::Dialogue | Content::Music | Content::Effects | Content::FilledEffects | Content::MusicAndEffects => matches!(usage, Use::Intermediary | Use::Simplified),
            Content::VisuallyImpaired | Content::VoiceOver | Content::ProgrammeNarration | Content::LiveCommentary => usage == Use::Singular,
            Content::Private(_) => true,
        }
    }

    /// Gives how a European transport stream says this purpose. None: the table has no row for it. The North American way
    /// is another one, and is not here.
    pub fn stream_purpose(&self) -> Option<StreamPurpose> {
        let (audio_types, mix_type, editorial_classification): (&'static [u8], u8, u8) = match self {
            Content::Primary => (&[0, 1], 1, 0),
            Content::DescriptiveVideo => (&[0, 1, 3], 1, 1),
            Content::VisuallyImpaired => (&[3], 0, 1),
            Content::HearingImpaired => (&[2], 1, 2),
            _ => return None,
        };
        Some(StreamPurpose { audio_types, mix_type, editorial_classification })
    }
}

impl TryFrom<String> for Content {
    type Error = String;

    fn try_from(text: String) -> Result<Content, String> {
        if let Some((content, _)) = WORDS.iter().find(|(_, word)| *word == text) {
            return Ok(content.clone());
        }
        match text.strip_prefix("x-") {
            Some(private) if (1..=4).contains(&private.len()) && private.bytes().all(|byte| byte.is_ascii_alphanumeric()) => Ok(Content::Private(private.into())),
            _ => Err(format!("{text:?} is not a content that this program knows: {}, or x- and 1 to 4 letters or digits", WORDS.map(|(_, word)| word).join(", "))),
        }
    }
}

impl From<Content> for String {
    fn from(content: Content) -> String {
        content.to_string()
    }
}

impl Display for Content {
    fn fmt(&self, text: &mut Formatter) -> Written {
        match self {
            Content::Private(private) => write!(text, "x-{private}"),
            known => text.write_str(WORDS.iter().find(|(content, _)| content == known).map_or("", |(_, word)| word)),
        }
    }
}
