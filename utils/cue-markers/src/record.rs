// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The record of the markers of one recording, and its checks.
//!
//! ```json
//! {
//!   "schema": "wbs-cue-markers/1",
//!   "asset": "0195d3a0-0000-7000-8000-0000000000aa",
//!   "sample_rate": 48000,
//!   "markers": {
//!     "audio_start": {"sample": 480, "set_by": {"kind": "person", "name": "Host"}},
//!     "segue_start": {"sample": 9600480, "set_by": {"kind": "tool", "name": "level finder"}, "accepted_by": "Host"}
//!   }
//! }
//! ```

use crate::written::{Form, Refusal};
use crate::{MOST_SAMPLES, MOST_TEXT, SCHEMA_VERSION};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::BTreeMap;
use uuid::Uuid;

const FORM: Form = Form { name: "wbs-cue-markers", version: SCHEMA_VERSION, most_text: MOST_TEXT };

/// The markers of one recording.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CueMarkers {
    /// The recording. A shortened copy is another recording, with positions of its own.
    pub asset: Uuid,
    /// The rate that the positions count at: that of the file.
    pub sample_rate: u32,
    pub markers: Markers,
    /// Fields that this version does not know. They are kept.
    #[serde(flatten)]
    pub other: BTreeMap<String, Value>,
}

/// The twelve markers, each optional.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Markers {
    /// The first sample to play.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_start: Option<Marker>,
    /// The time to talk begins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intro_start: Option<Marker>,
    /// The voice of the recording begins: the time to talk is over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub intro_end: Option<Marker>,
    /// The part to use in a promotion.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook_start: Option<Marker>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub hook_end: Option<Marker>,
    /// The voice of the recording has ended: talking is safe again.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outro_start: Option<Marker>,
    /// The next item starts here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segue_start: Option<Marker>,
    /// The overlap with the next item is over.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub segue_end: Option<Marker>,
    /// Full level is reached after the start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade_up_end: Option<Marker>,
    /// The fade out begins.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fade_down_start: Option<Marker>,
    /// The content is over. It tells people and equipment, and starts nothing by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub end_of_message: Option<Marker>,
    /// The last sample to play.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_end: Option<Marker>,
    /// Markers that this version does not know. They are kept, and not checked.
    #[serde(flatten)]
    pub other: BTreeMap<String, Value>,
}

/// One place in a recording.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Marker {
    pub sample: u64,
    pub set_by: Setter,
    /// The person who accepted what a tool or a file proposed. None: no person did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub accepted_by: Option<String>,
    #[serde(flatten)]
    pub other: BTreeMap<String, Value>,
}

/// Who or what set a marker.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Setter {
    pub kind: SetterKind,
    /// The person, the tool, or the program that wrote the file.
    pub name: String,
    #[serde(flatten)]
    pub other: BTreeMap<String, Value>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SetterKind {
    Person,
    /// A program that found the place in the sound.
    Tool,
    /// It was in the file, or in the record of another system.
    File,
}

impl Marker {
    pub fn new(sample: u64, kind: SetterKind, name: &str) -> Marker {
        Marker { sample, set_by: Setter { kind, name: name.into(), other: BTreeMap::new() }, accepted_by: None, other: BTreeMap::new() }
    }

    /// Tells whether a person set the marker or accepted it. The others are proposals.
    pub fn is_accepted(&self) -> bool {
        self.set_by.kind == SetterKind::Person || self.accepted_by.is_some()
    }

    fn check(&self) -> Result<(), String> {
        if self.sample > MOST_SAMPLES {
            return Err(format!("is after sample {MOST_SAMPLES}, the largest position"));
        }
        if self.set_by.name.trim().is_empty() {
            return Err("does not say who or what set it".into());
        }
        if self.accepted_by.as_ref().is_some_and(|name| name.trim().is_empty()) {
            return Err("does not say who accepted it; leave accepted_by out when nobody did".into());
        }
        Ok(())
    }
}

impl Markers {
    /// Gives the known markers that are set, with their names.
    pub fn set(&self) -> impl Iterator<Item = (&'static str, &Marker)> {
        [
            ("audio_start", &self.audio_start),
            ("intro_start", &self.intro_start),
            ("intro_end", &self.intro_end),
            ("hook_start", &self.hook_start),
            ("hook_end", &self.hook_end),
            ("outro_start", &self.outro_start),
            ("segue_start", &self.segue_start),
            ("segue_end", &self.segue_end),
            ("fade_up_end", &self.fade_up_end),
            ("fade_down_start", &self.fade_down_start),
            ("end_of_message", &self.end_of_message),
            ("audio_end", &self.audio_end),
        ]
        .into_iter()
        .filter_map(|(name, marker)| Some((name, marker.as_ref()?)))
    }

    /// Checks each marker, and the order of those that belong together. Two markers can be at the same sample.
    pub fn check(&self) -> Result<(), Refusal> {
        for (name, marker) in self.set() {
            marker.check().map_err(|why| Refusal::not_valid(format!("{name} {why}")))?;
        }
        let orders: [&[&str]; 5] = [
            &["audio_start", "intro_start", "intro_end"],
            &["hook_start", "hook_end"],
            &["audio_start", "segue_start", "segue_end", "audio_end"],
            &["audio_start", "fade_up_end"],
            &["fade_down_start", "audio_end"],
        ];
        for order in orders {
            let mut before: Option<(&str, &Marker)> = None;
            for wanted in order {
                let Some((name, marker)) = self.set().find(|(name, _)| name == wanted) else { continue };
                if let Some((name_before, marker_before)) = before.filter(|(_, marker_before)| marker_before.sample > marker.sample) {
                    return Err(Refusal::not_valid(format!("{name_before} (sample {}) is after {name} (sample {})", marker_before.sample, marker.sample)));
                }
                before = Some((name, marker));
            }
        }
        Ok(())
    }

    /// Gives the known markers at another sample rate, for a player. Each position is computed once, and the part of a
    /// sample is dropped: the order stays, and none goes past the end of the converted sound. What this version does
    /// not know is left out, because its positions would be wrong.
    pub fn at_rate(&self, sample_rate: u32, wanted_rate: u32) -> Result<Markers, Refusal> {
        self.check()?;
        if sample_rate == 0 || wanted_rate == 0 {
            return Err(Refusal::not_valid("a sample rate is 0"));
        }
        let mut converted = Markers { other: BTreeMap::new(), ..self.clone() };
        let markers = [
            &mut converted.audio_start,
            &mut converted.intro_start,
            &mut converted.intro_end,
            &mut converted.hook_start,
            &mut converted.hook_end,
            &mut converted.outro_start,
            &mut converted.segue_start,
            &mut converted.segue_end,
            &mut converted.fade_up_end,
            &mut converted.fade_down_start,
            &mut converted.end_of_message,
            &mut converted.audio_end,
        ];
        for marker in markers.into_iter().flatten() {
            let sample = u128::from(marker.sample) * u128::from(wanted_rate) / u128::from(sample_rate);
            // What does not fit is refused by the check below.
            marker.sample = u64::try_from(sample).unwrap_or(u64::MAX);
            marker.other.clear();
        }
        converted.check()?;
        Ok(converted)
    }
}

impl CueMarkers {
    pub fn new(asset: Uuid, sample_rate: u32) -> CueMarkers {
        CueMarkers { asset, sample_rate, markers: Markers::default(), other: BTreeMap::new() }
    }

    /// Reads a written record and checks it.
    pub fn read(text: &str) -> Result<CueMarkers, Refusal> {
        let record: CueMarkers = FORM.read(text)?;
        record.check()?;
        Ok(record)
    }

    pub fn write(&self) -> Result<String, Refusal> {
        self.check()?;
        FORM.write(self)
    }

    /// Checks everything that does not need the recording.
    pub fn check(&self) -> Result<(), Refusal> {
        if self.asset.is_nil() || self.sample_rate == 0 {
            return Err(Refusal::not_valid("the markers name a recording and its sample rate"));
        }
        self.markers.check()
    }

    /// Checks the record against the real recording: its sample rate, and that each marker is inside it.
    pub fn check_against(&self, sample_rate: u32, sample_count: u64) -> Result<(), Refusal> {
        self.check()?;
        if self.sample_rate != sample_rate {
            return Err(Refusal::not_valid(format!("the markers count at {} samples a second and the recording has {sample_rate}", self.sample_rate)));
        }
        match self.markers.set().find(|(_, marker)| marker.sample >= sample_count) {
            Some((name, marker)) => Err(Refusal::not_valid(format!("{name} is at sample {}, and the recording has {sample_count} samples (0 is the first)", marker.sample))),
            None => Ok(()),
        }
    }
}
