// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The bext chunk of a Broadcast WAVE file (EBU (European Broadcasting Union) Tech 3285, versions 0 to 2).

use crate::text::{bytes_at, number16, number64, text_of};
use serde::{Deserialize, Serialize};

/// The bytes before the coding history.
const FIXED_BYTES: usize = 602;
/// A loudness value that nobody set.
const NOT_SET: i16 = 0x7FFF;

/// What the bext chunk says. An empty text is a field that the maker left empty.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Bext {
    pub version: u16,
    pub description: String,
    pub originator: String,
    pub originator_reference: String,
    pub origination_date: String,
    pub origination_time: String,
    /// The samples from midnight to the first sample.
    pub time_reference: u64,
    /// The UMID (Unique Material Identifier, SMPTE (Society of Motion Picture and Television Engineers) ST 330) in
    /// hexadecimal letters. Absent: all zero, or a version 0 chunk.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub umid: Option<String>,
    /// The loudness that the file declares. Nobody measured it here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared_loudness: Option<DeclaredLoudness>,
    pub coding_history: String,
}

/// The loudness fields of a version 2 chunk, in LUFS (Loudness Units relative to Full Scale), in loudness units, and in decibels
/// relative to full scale (the true peak).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct DeclaredLoudness {
    pub integrated: Option<f64>,
    pub range: Option<f64>,
    pub maximum_true_peak: Option<f64>,
    pub maximum_momentary: Option<f64>,
    pub maximum_short_term: Option<f64>,
}

/// Reads the chunk. None: it is shorter than its fixed part.
pub(crate) fn parse(bytes: &[u8]) -> Option<Bext> {
    if bytes.len() < FIXED_BYTES {
        return None;
    }
    let version = number16(bytes, 346)?;
    Some(Bext {
        version,
        description: text_of(&bytes[..256]),
        originator: text_of(&bytes[256..288]),
        originator_reference: text_of(&bytes[288..320]),
        origination_date: text_of(&bytes[320..330]),
        origination_time: text_of(&bytes[330..338]),
        time_reference: number64(bytes, 338)?,
        umid: (version >= 1).then(|| umid(&bytes[348..412])).flatten(),
        declared_loudness: (version >= 2).then(|| loudness(bytes)).flatten(),
        coding_history: text_of(&bytes[FIXED_BYTES..]),
    })
}

fn umid(bytes: &[u8]) -> Option<String> {
    bytes.iter().any(|byte| *byte != 0).then(|| bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

/// Reads the five loudness values. None: not one of them is set.
fn loudness(bytes: &[u8]) -> Option<DeclaredLoudness> {
    let value = |at: usize| bytes_at(bytes, at).map(i16::from_le_bytes).filter(|value| *value != NOT_SET).map(|value| f64::from(value) / 100.0);
    let loudness = DeclaredLoudness { integrated: value(412), range: value(414), maximum_true_peak: value(416), maximum_momentary: value(418), maximum_short_term: value(420) };
    (loudness != DeclaredLoudness::default()).then_some(loudness)
}
