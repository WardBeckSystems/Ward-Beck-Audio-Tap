// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Why a record or a clip is refused, and where.

use crate::{GAIN_RANGE, MOST_LEVELS, MOST_PIECES, MOST_PLANNED_PIECES, MOST_SAMPLES, MOST_TEXT, MOST_TRACKS, SCHEMA_VERSION};
use std::fmt::{Display, Formatter, Result as Written};
use uuid::Uuid;

/// A clip that cannot be used: the clip and the piece at fault, when they are known, and the reason.
#[derive(Clone, Debug, PartialEq)]
pub struct Refusal {
    pub clip: Option<Uuid>,
    /// The place of the piece in the clip; the first is 0. The text of the refusal counts from 1.
    pub piece: Option<usize>,
    pub reason: Reason,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Reason {
    /// The text is not a record of a clip.
    NotARecord(String),
    /// A newer version wrote the record. It is not read, because a part of it that changes the sound would be lost.
    NewerRecord(u32),
    /// A limit of this crate, with what it is.
    TooMany(String),
    /// A value that no source can make right.
    NotValid(String),
    /// The source is not there.
    Missing(Uuid),
    /// The program could not look at the source, or could not open it.
    Unreadable(Uuid, String),
    /// The source is not what it was when the piece was made.
    Changed(Uuid, String),
    /// The source has another sample rate than the clip: nothing is converted.
    OtherRate { source: Uuid, source_rate: u32, clip_rate: u32 },
    /// The piece points at samples after the end of the source.
    AfterTheEnd { source: Uuid, last_sample: u64, sample_count: u64 },
    /// The piece uses a track that the source does not have.
    NoSuchTrack { source: Uuid, track: u16, track_count: usize },
    /// The clip is in itself: the way from it to itself.
    Loop(Vec<Uuid>),
}

impl Reason {
    pub(crate) fn in_clip(self, clip: Uuid) -> Refusal {
        Refusal { clip: Some(clip), piece: None, reason: self }
    }

    pub(crate) fn at(self, clip: Uuid, piece: usize) -> Refusal {
        Refusal { clip: Some(clip), piece: Some(piece), reason: self }
    }

    pub(crate) fn alone(self) -> Refusal {
        Refusal { clip: None, piece: None, reason: self }
    }

    pub(crate) fn too_much_text() -> Reason { Reason::TooMany(format!("a record has at most {MOST_TEXT} bytes")) }
    pub(crate) fn too_many_pieces() -> Reason { Reason::TooMany(format!("a clip has 1 … {MOST_PIECES} pieces")) }
    pub(crate) fn too_many_planned() -> Reason { Reason::TooMany(format!("with its nested clips it has more than {MOST_PLANNED_PIECES} pieces")) }
    pub(crate) fn too_many_levels() -> Reason { Reason::TooMany(format!("clips are nested at most {MOST_LEVELS} deep")) }
    pub(crate) fn too_many_tracks() -> Reason { Reason::TooMany(format!("a clip and a source have 1 … {MOST_TRACKS} tracks")) }
    pub(crate) fn too_many_samples() -> Reason { Reason::TooMany(format!("a position or a length is at most {MOST_SAMPLES} samples")) }
    pub(crate) fn gain() -> Reason { Reason::NotValid(format!("gain_decibels is {} … {}", GAIN_RANGE.start(), GAIN_RANGE.end())) }
}

impl Display for Reason {
    fn fmt(&self, text: &mut Formatter) -> Written {
        match self {
            Reason::NotARecord(why) => write!(text, "not a record of a virtual clip: {why}"),
            Reason::NewerRecord(version) => write!(text, "the record has version {version} and this program knows up to {SCHEMA_VERSION}; use a newer program"),
            Reason::TooMany(limit) => write!(text, "over a limit: {limit}"),
            Reason::NotValid(why) => write!(text, "not valid: {why}"),
            Reason::Missing(source) => write!(text, "source {source} is missing"),
            Reason::Unreadable(source, why) => write!(text, "source {source} cannot be read: {why}"),
            Reason::Changed(source, why) => write!(text, "source {source} has changed since the piece was made: {why}"),
            Reason::OtherRate { source, source_rate, clip_rate } => write!(text, "source {source} has {source_rate} samples a second and the clip has {clip_rate}; sample rates are not converted"),
            Reason::AfterTheEnd { source, last_sample, sample_count } => write!(text, "the piece ends at sample {last_sample}, and source {source} has {sample_count} samples (0 is the first)"),
            Reason::NoSuchTrack { source, track, track_count } => write!(text, "source {source} has no track {track}; it has {track_count}"),
            Reason::Loop(way) => write!(text, "the clip is in itself: {}", way.iter().map(Uuid::to_string).collect::<Vec<_>>().join(" → ")),
        }
    }
}

impl Display for Refusal {
    fn fmt(&self, text: &mut Formatter) -> Written {
        if let Some(clip) = self.clip {
            write!(text, "clip {clip}")?;
            if let Some(piece) = self.piece {
                write!(text, ", piece {}", piece + 1)?;
            }
            write!(text, ": ")?;
        }
        self.reason.fmt(text)
    }
}

impl std::error::Error for Refusal {}
