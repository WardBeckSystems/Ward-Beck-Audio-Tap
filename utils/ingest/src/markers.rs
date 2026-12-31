// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The markers of a file: the chunks `cue `, `LIST` (`adtl`: their names, notes and lengths; `INFO`: texts of the whole
//! file) and `smpl` (the loops of a sampler).
//!
//! Each count that a chunk declares is only believed as far as its bytes go.

use crate::headers::{FindingKind, Headers, NamedText};
use crate::text::{bytes_at, number32, text_of};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// The most markers, loops and `INFO` texts that go into the record.
const MOST_CUES: usize = 10_000;
const MOST_LOOPS: usize = 1000;
const MOST_INFORMATION: usize = 1000;
/// The bytes of one marker, of the fixed part of `smpl`, and of one loop.
const CUE_BYTES: usize = 24;
const SAMPLER_BYTES: usize = 36;
const LOOP_BYTES: usize = 24;

/// One marker.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Cue {
    pub identifier: u32,
    /// The sample that it marks. Absent: a name for a marker that the file does not have.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sample: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The length of the region that starts here.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub length_samples: Option<u32>,
}

/// What the chunk `smpl` says.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Sampler {
    /// The MIDI (Musical Instrument Digital Interface) note that plays the file at its own speed.
    pub unity_note: u32,
    pub loops: Vec<SamplerLoop>,
}

/// One loop, in samples.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SamplerLoop {
    pub start: u32,
    pub end: u32,
    /// 0: for ever.
    pub play_count: u32,
}

/// Gives how many entries of `size` bytes are read, and tells when the chunk declares more than it holds or than the limit.
fn believed(headers: &mut Headers, chunk: &str, declared: u32, available: usize, size: usize, most: usize) -> usize {
    let present = available / size;
    let declared = declared as usize;
    if declared > present {
        headers.find(FindingKind::Malformed, format!("{chunk}: it declares {declared} entries and holds {present}"));
    }
    if declared.min(present) > most {
        headers.find(FindingKind::ChunkTooLong, format!("{chunk}: only the first {most} entries are read"));
    }
    declared.min(present).min(most)
}

/// Reads the chunk `cue `.
pub(crate) fn read_cues(headers: &mut Headers, bytes: &[u8]) {
    let Some(declared) = number32(bytes, 0) else { return headers.find(FindingKind::Malformed, "cue: too short") };
    let count = believed(headers, "cue", declared, bytes.len() - 4, CUE_BYTES, MOST_CUES);
    let cues = bytes[4..].chunks_exact(CUE_BYTES).take(count);
    // The last field is the place in the audio. The second is the place in a play list, which nearly no file has.
    headers.cues.extend(cues.filter_map(|cue| Some(Cue { identifier: number32(cue, 0)?, sample: number32(cue, 20), ..Cue::default() })));
}

/// Goes through the chunks inside a `LIST`, after its four letters.
fn inner_chunks(bytes: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    let mut rest = bytes.get(4..).unwrap_or_default();
    std::iter::from_fn(move || {
        let name = bytes_at::<4>(rest, 0)?;
        let after = &rest[4..];
        let size = number32(after, 0)? as usize;
        let content = &after[4..];
        let content = &content[..size.min(content.len())];
        // The padding byte can be missing at the end.
        rest = after.get(4 + content.len() + content.len() % 2..).unwrap_or_default();
        Some((name, content))
    })
}

/// Reads the texts of one `LIST` of the kind `INFO`.
fn read_information(headers: &mut Headers, bytes: &[u8]) {
    for (name, content) in inner_chunks(bytes) {
        if headers.information.len() == MOST_INFORMATION {
            return headers.find(FindingKind::ChunkTooLong, format!("LIST: only the first {MOST_INFORMATION} texts are read"));
        }
        let text = text_of(content);
        if !text.is_empty() {
            headers.information.push(NamedText { name: text_of(&name), text });
        }
    }
}

/// Reads the names, notes and lengths of the markers. `cue ` can stand before or after it, so this runs at the end.
pub(crate) fn read_labels(headers: &mut Headers, bytes: &[u8]) {
    let mut places: HashMap<u32, usize> = HashMap::new();
    for (place, cue) in headers.cues.iter().enumerate() {
        places.entry(cue.identifier).or_insert(place);
    }
    for (name, content) in inner_chunks(bytes) {
        let Some(identifier) = number32(content, 0).filter(|_| matches!(&name, b"labl" | b"note" | b"ltxt")) else { continue };
        let place = *places.entry(identifier).or_insert(headers.cues.len());
        if place >= MOST_CUES {
            return headers.find(FindingKind::ChunkTooLong, format!("LIST: only the names of {MOST_CUES} markers are read"));
        }
        if place == headers.cues.len() {
            headers.cues.push(Cue { identifier, ..Cue::default() });
        }
        label(&mut headers.cues[place], &name, &content[4..]);
    }
}

fn label(cue: &mut Cue, name: &[u8; 4], content: &[u8]) {
    let text = |bytes: &[u8]| Some(text_of(bytes)).filter(|text| !text.is_empty());
    match name {
        b"labl" => cue.label = text(content),
        b"note" => cue.note = text(content),
        _ => cue.length_samples = number32(content, 0),
    }
}

/// Reads a `LIST`. Gives back a list of markers' names, which has to wait for the markers.
pub(crate) fn read_list(headers: &mut Headers, bytes: Vec<u8>) -> Option<Vec<u8>> {
    match bytes.get(..4) {
        Some(b"INFO") => read_information(headers, &bytes),
        Some(b"adtl") => return Some(bytes),
        None => headers.find(FindingKind::Malformed, "LIST: too short"),
        Some(_) => {}
    }
    None
}

/// Reads the chunk `smpl`.
pub(crate) fn read_sampler(headers: &mut Headers, bytes: &[u8]) {
    let (Some(unity_note), Some(declared)) = (number32(bytes, 12), number32(bytes, 28).filter(|_| bytes.len() >= SAMPLER_BYTES)) else {
        return headers.find(FindingKind::Malformed, "smpl: too short");
    };
    let count = believed(headers, "smpl", declared, bytes.len() - SAMPLER_BYTES, LOOP_BYTES, MOST_LOOPS);
    let loops = bytes[SAMPLER_BYTES..].chunks_exact(LOOP_BYTES).take(count);
    let loops = loops.filter_map(|one| Some(SamplerLoop { start: number32(one, 8)?, end: number32(one, 12)?, play_count: number32(one, 20)? })).collect();
    headers.sampler = Some(Sampler { unity_note, loops });
}
