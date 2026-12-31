// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What a profile says, and how it is written as JSON (JavaScript Object Notation).

use crate::layout::Layout;
use crate::target::Judgement;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// Rounds to six decimal places. Why: no reading is exact beyond that, and JSON then gives back the same number.
pub(crate) fn rounded(value: f64) -> f64 {
    (value * 1e6).round() / 1e6 + 0.0 // plus zero: never minus zero
}

/// One result. A value that was not measured is never a number.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Reading {
    Measured { value: f64, unit: String },
    /// It was measured, and the level is minus infinity: digital silence. JSON has no such number.
    MinusInfinity { unit: String },
    NotMeasured { reason: String },
}

impl Reading {
    pub(crate) fn measured(value: f64, unit: &str) -> Reading {
        Reading::Measured { value: rounded(value), unit: unit.into() }
    }

    /// A level on a logarithmic scale, which can be minus infinity.
    pub(crate) fn level(value: f64, unit: &str) -> Reading {
        if value == f64::NEG_INFINITY { Reading::MinusInfinity { unit: unit.into() } } else { Reading::measured(value, unit) }
    }

    pub(crate) fn not_measured(reason: &str) -> Reading {
        Reading::NotMeasured { reason: reason.into() }
    }

    /// Gives the number: minus infinity for digital silence, None when it was not measured.
    pub fn value(&self) -> Option<f64> {
        match self {
            Reading::Measured { value, .. } => Some(*value),
            Reading::MinusInfinity { .. } => Some(f64::NEG_INFINITY),
            Reading::NotMeasured { .. } => None,
        }
    }

    /// Gives the reason why it was not measured. None: it was measured.
    pub fn reason(&self) -> Option<&str> {
        if let Reading::NotMeasured { reason } = self { Some(reason) } else { None }
    }
}

/// The tool that measured.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Tool {
    pub name: String,
    pub version: String,
    /// Raised with each change that can change a reading.
    pub engine: u32,
}

/// What the file is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FileFacts {
    /// RIFF (Resource Interchange File Format), RF64 or BW64.
    pub container: String,
    pub sample_format: String,
    pub sample_rate: u32,
    pub channel_count: usize,
    pub frame_count: u64,
    pub seconds: f64,
    /// None: nobody declared one.
    pub layout: Option<Layout>,
    /// caller, file, channel count, or not declared.
    pub layout_from: String,
}

/// A part of the file, in frames from its start.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Stretch {
    pub start_frame: u64,
    pub frame_count: u64,
}

/// A part of one channel, in frames from the start of the file.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Event {
    pub channel: usize,
    pub start_frame: u64,
    pub frame_count: u64,
}

/// One channel alone. The first channel is 0.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChannelProfile {
    pub channel: usize,
    pub sample_peak: Reading,
    pub true_peak: Reading,
    /// The mean of the samples, as a part of full scale.
    pub dc_offset: Reading,
    /// The share of the time, 0 to 1, with a peak at or over the silence threshold.
    pub presence: Reading,
    /// The integrated loudness of this channel alone, with weight 1. Why: separate tracks have no programme loudness.
    pub integrated_loudness: Reading,
    pub clipped_runs: u64,
    pub longest_clipped_run: u64,
    /// Float samples that are no number, or infinite. They count as zero in the readings.
    pub invalid_samples: u64,
}

/// The profile of one file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Profile {
    pub tool: Tool,
    pub standards: Vec<String>,
    /// SHA-256 (Secure Hash Algorithm, 256 bits) of the audio alone, as in the identity of a SPROCKETS recording.
    pub audio_sha256: String,
    pub file: FileFacts,
    /// The thresholds that the readings depend on, by name.
    pub settings: serde_json::Value,
    /// What is wrong with the file itself. Empty: nothing was found.
    pub damage: Vec<String>,
    /// The readings of the whole file, by name (target.rs lists the names).
    pub measures: BTreeMap<String, Reading>,
    pub channels: Vec<ChannelProfile>,
    /// The silent parts that are long enough, all channels together; the first 100.
    pub silences: Vec<Stretch>,
    /// The clipped runs, the first 100 of each channel.
    pub clipped: Vec<Event>,
    /// Proven: blocks that are the same, bit for bit, as the block before them; the first 100 of each channel.
    pub repeated_blocks: Vec<Event>,
    /// Suspected, not proven: exact zeros of a whole number of blocks, with sound cut hard on both sides.
    pub zero_gaps: Vec<Event>,
    /// None: no delivery target was named.
    pub judgement: Option<Judgement>,
}

impl Profile {
    /// Gives the reading `name` of the whole file, for example `integrated_loudness` or `true_peak`.
    pub fn measure(&self, name: &str) -> Option<&Reading> {
        self.measures.get(name)
    }

    /// Tells if the version of the engine that is running made this profile.
    pub fn is_current(&self) -> bool {
        self.tool.engine == crate::ENGINE_VERSION
    }
}
