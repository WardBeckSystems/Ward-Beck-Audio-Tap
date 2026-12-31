// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The typed record of what the headers of a file say. wave.rs fills it.
//!
//! A value that the file does not have is absent. A value that is wrong is a `Finding`, never a guess.

use crate::{Bext, Cue, Ixml, Sampler};
use serde::{Deserialize, Serialize};

/// The kind of file: how its sizes are written.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Container {
    /// Not a WAVE file.
    #[default]
    Unknown,
    /// RIFF (Resource Interchange File Format): sizes of 32 bits.
    Riff,
    /// RF64 (EBU (European Broadcasting Union) Tech 3306): sizes of 64 bits in the chunk `ds64`.
    Rf64,
    /// BW64 (ITU-R (International Telecommunication Union, Radiocommunication) BS.2088): as RF64.
    Bw64,
}

/// The format chunk.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Format {
    /// The format tag. For an EXTENSIBLE format it is the tag of its subformat.
    pub tag: u16,
    pub extensible: bool,
    pub channels: u16,
    pub rate_hertz: u32,
    pub bits: u16,
    /// The bytes in one sample of every channel.
    pub frame_bytes: u16,
    /// The loudspeaker positions of an EXTENSIBLE format. 0: none given.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speaker_mask: Option<u32>,
}

impl Format {
    /// Tells whether each frame has a fixed size: PCM (Pulse-Code Modulation) or floating point.
    pub fn is_linear(&self) -> bool {
        matches!(self.tag, 1 | 3)
    }
}

/// Where the audio is.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Audio {
    /// The first byte, and the bytes that are there.
    pub start: u64,
    pub bytes: u64,
    /// What the header says. It is not `bytes` in a file that was cut short.
    pub declared_bytes: u64,
    /// The samples of one channel. Absent: a compressed format.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub frames: Option<u64>,
}

/// One chunk: its raw form is in the file at this place.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ChunkPlace {
    pub name: String,
    pub start: u64,
    pub bytes: u64,
}

/// A text with the name that the file gives it (`INAM`, `TIT2`, `BWFXML/SCENE`).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NamedText {
    pub name: String,
    pub text: String,
}

/// What is wrong with a header.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FindingKind {
    NotWave,
    NoFormat,
    ImpossibleFormat,
    NoAudio,
    AudioCutShort,
    /// An RF64 or BW64 file without the 64-bit size that it points to.
    SizeMissing,
    /// The audio is not the audio that the recorder sealed with a checksum.
    SealBroken,
    /// The recorder left room for a checksum and never wrote it: the take was not closed.
    NotSealed,
    /// A 32-bit size that says "unknown": the audio goes to the end of the file.
    SizeUnknown,
    WrongFileSize,
    TooManyChunks,
    ChunkCutShort,
    /// A chunk above the limit. Only its start is read.
    ChunkTooLong,
    SecondChunk,
    Malformed,
    TrailingBytes,
    PartFrame,
    CompressedAudio,
}

impl FindingKind {
    /// Tells whether a file with this finding goes to the quarantine.
    pub fn is_severe(self) -> bool {
        use FindingKind::*;
        matches!(self, NotWave | NoFormat | ImpossibleFormat | NoAudio | AudioCutShort | SizeMissing | SealBroken)
    }
}

/// One thing that is wrong, in words.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Finding {
    pub kind: FindingKind,
    pub detail: String,
}

/// All that the headers say.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Headers {
    pub container: Container,
    pub file_bytes: u64,
    /// The size of the file as its header says it, with the 8 bytes before that size.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub declared_file_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub format: Option<Format>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio: Option<Audio>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bext: Option<Bext>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ixml: Option<Ixml>,
    /// The size of the axml chunk (the Audio Definition Model). Absent: the file has none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub axml_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cues: Vec<Cue>,
    /// The texts of `LIST` / `INFO`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub information: Vec<NamedText>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sampler: Option<Sampler>,
    /// The text frames of an ID3 tag.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub id3: Vec<NamedText>,
    pub chunks: Vec<ChunkPlace>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<Finding>,
}

/// The most findings that are kept of the severe ones, and of the others. Why: a file can have a fault in each of its chunks.
const MOST_FINDINGS: usize = 100;

impl Headers {
    pub(crate) fn find(&mut self, kind: FindingKind, detail: impl Into<String>) {
        // A severe finding always counts, whatever stands before it: they have a number of their own.
        if self.findings.iter().filter(|finding| finding.kind.is_severe() == kind.is_severe()).count() < MOST_FINDINGS {
            self.findings.push(Finding { kind, detail: detail.into() });
        }
    }

    /// Gives why the file goes to the quarantine. Empty: it does not.
    pub fn severe(&self) -> Vec<String> {
        self.findings.iter().filter(|finding| finding.kind.is_severe()).map(|finding| finding.detail.clone()).collect()
    }

    /// Gives every text of the headers. Why: the search looks in them.
    pub fn texts(&self) -> Vec<&str> {
        let mut texts: Vec<&str> = Vec::new();
        if let Some(bext) = &self.bext {
            texts.extend([&bext.description, &bext.originator, &bext.originator_reference, &bext.origination_date, &bext.coding_history].map(String::as_str));
        }
        texts.extend(self.ixml.iter().flat_map(|ixml| &ixml.fields).chain(&self.information).chain(&self.id3).map(|field| field.text.as_str()));
        texts.extend(self.cues.iter().flat_map(|cue| [&cue.label, &cue.note]).flatten().map(String::as_str));
        texts
    }
}
