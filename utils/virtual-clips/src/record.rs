// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The record of a clip and its written form.
//!
//! ```json
//! {
//!   "schema": "wbs-virtual-clip/1",
//!   "uuid": "0195d3a0-0000-7000-8000-000000000001",
//!   "name": "Opening",
//!   "sample_rate": 48000,
//!   "timecode_origin_samples": 172800000,
//!   "pieces": [
//!     {
//!       "source": {"kind": "asset", "uuid": "0195d3a0-0000-7000-8000-0000000000aa", "sample_rate": 48000, "audio_sha256": "…"},
//!       "first_sample": 96000, "last_sample": 143999, "tracks": [1, 2], "gain_decibels": -3.0,
//!       "fade_in": {"samples": 480, "shape": "linear"}
//!     },
//!     {
//!       "source": {"kind": "clip", "uuid": "0195d3a0-0000-7000-8000-000000000002", "sample_rate": 48000},
//!       "first_sample": 0, "last_sample": 47999, "tracks": [1, null],
//!       "crossfade_before": {"samples": 960, "shape": "equal_power"}
//!     }
//!   ]
//! }
//! ```
//!
//! **Versions.** The number after the `/` goes up only when an older program would play the new record wrongly; such a
//! program refuses it. What an older program can ignore is a new field with no new number: it is kept and written again.
//!
//! **Stable.** The same record always gives the same text: the known fields in the order above, then the unknown ones
//! by name.

use crate::{Reason, Refusal, Shape, GAIN_RANGE, MOST_PIECES, MOST_SAMPLES, MOST_TEXT, MOST_TRACKS};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use uuid::Uuid;

/// The version of the record that this crate writes, and the newest that it reads.
pub const SCHEMA_VERSION: u32 = 1;
const SCHEMA_NAME: &str = "wbs-virtual-clip/";
const SECONDS_IN_A_DAY: u64 = 86_400;
/// The most characters of a reason that repeats a part of the text it refuses.
const MOST_REASON: usize = 300;

/// A clip: pieces of recordings and of other clips, one after the other. It has no audio and no path.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Clip {
    pub uuid: Uuid,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub sample_rate: u32,
    /// The timecode of the first sample of the clip: samples since midnight, at the rate of the clip.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timecode_origin_samples: Option<u64>,
    /// In the order they are heard.
    pub pieces: Vec<Piece>,
    /// Fields that this version does not know. They are kept.
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

/// One pointer: a part of a source, and what is done to its sound.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Piece {
    pub source: Source,
    /// The first and the last sample that are heard, both included; the first sample of the source is 0.
    pub first_sample: u64,
    pub last_sample: u64,
    /// For each track of the clip, the track of the source that it takes; the first track is 1. None (`null`): silence.
    pub tracks: Vec<Option<u16>>,
    /// None: the level is not changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gain_decibels: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade_in: Option<Fade>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade_out: Option<Fade>,
    /// Silence between the piece before (or the start of the clip) and this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gap_before_samples: Option<u64>,
    /// This many last samples of the piece before sound together with as many first samples of this one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crossfade_before: Option<Fade>,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

/// What a piece points at.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Source {
    pub kind: SourceKind,
    pub uuid: Uuid,
    /// The rate that `first_sample` and `last_sample` count at: that of the source when the piece was made.
    pub sample_rate: u32,
    /// The checksum of the audio when the piece was made, to see later that it is still the same. Only for an asset.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_sha256: Option<String>,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceKind {
    /// A recording.
    Asset,
    /// Another virtual clip, as it is now: a later change of that clip is heard in this one.
    Clip,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Fade {
    pub samples: u64,
    pub shape: Shape,
    #[serde(flatten)]
    pub other: Map<String, Value>,
}

impl Fade {
    pub fn new(samples: u64, shape: Shape) -> Fade {
        Fade { samples, shape, other: Map::new() }
    }
}

fn samples_of(fade: &Option<Fade>) -> u64 {
    fade.as_ref().map_or(0, |fade| fade.samples)
}

impl Piece {
    /// Makes a piece of `source` with nothing done to its sound.
    pub fn new(source: Source, first_sample: u64, last_sample: u64, tracks: Vec<Option<u16>>) -> Piece {
        Piece { source, first_sample, last_sample, tracks, gain_decibels: None, fade_in: None, fade_out: None, gap_before_samples: None, crossfade_before: None, other: Map::new() }
    }

    /// Gives the number of samples of a piece that was checked.
    pub(crate) fn sample_count(&self) -> u64 {
        self.last_sample - self.first_sample + 1
    }

    /// Checks what can be checked without the source and without the pieces beside this one.
    fn check(&self, track_count: usize) -> Result<(), Reason> {
        if self.first_sample > self.last_sample {
            return Err(Reason::NotValid("first_sample is after last_sample".into()));
        }
        // One less than the limit, so that the number of samples is inside it too.
        if self.last_sample >= MOST_SAMPLES {
            return Err(Reason::too_many_samples());
        }
        if self.tracks.len() != track_count {
            return Err(Reason::NotValid(format!("the piece has {} tracks and the first piece has {track_count}", self.tracks.len())));
        }
        if self.tracks.contains(&Some(0)) {
            return Err(Reason::NotValid("the first track is 1, not 0".into()));
        }
        // This refuses what is not a number too.
        if !GAIN_RANGE.contains(&self.gain_decibels.unwrap_or(0.0)) {
            return Err(Reason::gain());
        }
        self.source.check()
    }

    /// Checks the edges of the piece; `after` is the piece that follows it.
    fn check_edges(&self, after: Option<&Piece>) -> Result<(), Reason> {
        let crossfade_after = after.and_then(|piece| piece.crossfade_before.as_ref());
        if self.crossfade_before.is_some() && (self.fade_in.is_some() || self.gap_before_samples.is_some()) {
            return Err(Reason::NotValid("a crossfade has no fade_in and no gap_before_samples beside it".into()));
        }
        if crossfade_after.is_some() && self.fade_out.is_some() {
            return Err(Reason::NotValid("a fade_out with a crossfade to the piece after it".into()));
        }
        let edges = [samples_of(&self.fade_in), samples_of(&self.crossfade_before), samples_of(&self.fade_out), crossfade_after.map_or(0, |fade| fade.samples)];
        if edges.iter().try_fold(0u64, |sum, samples| sum.checked_add(*samples)).is_none_or(|sum| sum > self.sample_count()) {
            return Err(Reason::NotValid("the fades and crossfades are longer than the piece".into()));
        }
        Ok(())
    }
}

impl Source {
    pub fn new(kind: SourceKind, uuid: Uuid, sample_rate: u32) -> Source {
        Source { kind, uuid, sample_rate, audio_sha256: None, other: Map::new() }
    }

    fn check(&self) -> Result<(), Reason> {
        if self.uuid.is_nil() || self.sample_rate == 0 {
            return Err(Reason::NotValid("a source has an identifier and a sample rate".into()));
        }
        match (&self.audio_sha256, self.kind) {
            (Some(_), SourceKind::Clip) => Err(Reason::NotValid("audio_sha256 is for an asset; a clip has no audio".into())),
            (Some(checksum), _) if checksum.len() != 64 || !checksum.bytes().all(|digit| digit.is_ascii_hexdigit()) => Err(Reason::NotValid("audio_sha256 is 64 hexadecimal digits".into())),
            _ => Ok(()),
        }
    }
}

/// Reads only the version, so that a newer record gives that reason and not a strange one.
#[derive(Deserialize)]
struct Head {
    schema: Option<String>,
}

#[derive(Serialize)]
struct Whole<'clip> {
    schema: String,
    #[serde(flatten)]
    clip: &'clip Clip,
}

fn not_a_record(error: &dyn std::fmt::Display) -> Refusal {
    Reason::NotARecord(error.to_string().chars().take(MOST_REASON).collect()).alone()
}

impl Clip {
    /// Reads a written record and checks it by itself. Its sources are checked later, by [`crate::Plan::make`].
    pub fn read(text: &str) -> Result<Clip, Refusal> {
        if text.len() > MOST_TEXT {
            return Err(Reason::too_much_text().alone());
        }
        let head: Head = serde_json::from_str(text).map_err(|error| not_a_record(&error))?;
        let schema = head.schema.ok_or_else(|| not_a_record(&"it has no schema"))?;
        let version = schema.strip_prefix(SCHEMA_NAME).filter(|version| version.bytes().all(|digit| digit.is_ascii_digit())).and_then(|version| version.parse::<u32>().ok());
        match version {
            Some(SCHEMA_VERSION) => {}
            Some(newer) if newer > SCHEMA_VERSION => return Err(Reason::NewerRecord(newer).alone()),
            _ => return Err(not_a_record(&format!("its schema is {schema:?}"))),
        }
        let mut clip: Clip = serde_json::from_str(text).map_err(|error| not_a_record(&error))?;
        clip.other.shift_remove("schema");
        clip.check()?;
        Ok(clip)
    }

    /// Gives the written form. What cannot be read again as the same clip is refused.
    pub fn write(&self) -> Result<String, Refusal> {
        self.check()?;
        let mut clip = self.clone();
        clip.sort_other();
        let mut text = serde_json::to_string_pretty(&Whole { schema: format!("{SCHEMA_NAME}{SCHEMA_VERSION}"), clip: &clip }).map_err(|error| not_a_record(&error))?;
        text.push('\n');
        if Clip::read(&text)? != *self {
            return Err(Reason::NotValid("an unknown field has the name of a known one".into()).in_clip(self.uuid));
        }
        Ok(text)
    }

    /// Checks everything that does not need the sources.
    pub fn check(&self) -> Result<(), Refusal> {
        self.starts().map(|_| ())
    }

    /// Gives the length of the clip in samples.
    pub fn sample_count(&self) -> Result<u64, Refusal> {
        self.starts().map(|(_, sample_count)| sample_count)
    }

    pub fn track_count(&self) -> usize {
        self.pieces.first().map_or(0, |piece| piece.tracks.len())
    }

    /// Checks the clip by itself. Gives the sample of the clip at which each piece starts, and the length of the clip.
    pub(crate) fn starts(&self) -> Result<(Vec<u64>, u64), Refusal> {
        self.check_whole().map_err(|reason| reason.in_clip(self.uuid))?;
        let (mut starts, mut end) = (Vec::with_capacity(self.pieces.len()), 0u64);
        for (index, piece) in self.pieces.iter().enumerate() {
            let refuse = |reason: Reason| reason.at(self.uuid, index);
            piece.check(self.track_count()).map_err(refuse)?;
            if index == 0 && piece.crossfade_before.is_some() {
                return Err(refuse(Reason::NotValid("the first piece has nothing to crossfade with".into())));
            }
            piece.check_edges(self.pieces.get(index + 1)).map_err(refuse)?;
            // The piece before is at least as long as the crossfade: its own check said so.
            let start = end.saturating_add(piece.gap_before_samples.unwrap_or(0)) - samples_of(&piece.crossfade_before);
            end = start.saturating_add(piece.sample_count());
            if end > MOST_SAMPLES {
                return Err(refuse(Reason::too_many_samples()));
            }
            starts.push(start);
        }
        Ok((starts, end))
    }

    fn check_whole(&self) -> Result<(), Reason> {
        if self.uuid.is_nil() || self.sample_rate == 0 {
            return Err(Reason::NotValid("a clip has an identifier and a sample rate".into()));
        }
        if self.timecode_origin_samples.is_some_and(|samples| samples >= SECONDS_IN_A_DAY * u64::from(self.sample_rate)) {
            return Err(Reason::NotValid("timecode_origin_samples is a day or more".into()));
        }
        if self.pieces.is_empty() || self.pieces.len() > MOST_PIECES {
            return Err(Reason::too_many_pieces());
        }
        if self.track_count() == 0 || self.track_count() > MOST_TRACKS {
            return Err(Reason::too_many_tracks());
        }
        Ok(())
    }

    fn sort_other(&mut self) {
        sort(&mut self.other);
        for piece in &mut self.pieces {
            sort(&mut piece.other);
            sort(&mut piece.source.other);
            for fade in [&mut piece.fade_in, &mut piece.fade_out, &mut piece.crossfade_before].into_iter().flatten() {
                sort(&mut fade.other);
            }
        }
    }
}

/// Sorts the fields of `fields` by name, and those of each object in it.
fn sort(fields: &mut Map<String, Value>) {
    fields.sort_keys();
    fields.values_mut().for_each(sort_value);
}

fn sort_value(value: &mut Value) {
    match value {
        Value::Object(fields) => sort(fields),
        Value::Array(values) => values.iter_mut().for_each(sort_value),
        _ => {}
    }
}
