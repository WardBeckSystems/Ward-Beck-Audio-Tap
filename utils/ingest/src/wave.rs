// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Goes through the chunks of a WAVE file and fills `Headers`.
//!
//! - RIFF (Resource Interchange File Format), RF64 and BW64 (sizes of 64 bits, in the chunk `ds64`).
//! - The audio is not read, only its place. A chunk is read up to a limit, and never more than the file has.
//! - The place of the audio follows the rule of SPROCKETS (identity.rs in M411-Sprockets): a size that is unknown or too
//!   large means "to the end of the file, in whole frames". So both give the same checksum for the same file.

use crate::headers::{Audio, ChunkPlace, Container, FindingKind, Format, Headers};
use crate::text::{number16, number32, number64, text_of};
use crate::{bext, id3, ixml, markers, record};
use std::io::{Read, Seek, SeekFrom};

/// The most chunks that are looked at. A real file has some ten.
const MOST_CHUNKS: usize = 1024;
/// The most bytes that are read of one chunk.
const MOST_CHUNK_BYTES: u64 = 16 << 20;
/// The most bytes of all chunks that are read. Why: a thousand chunks at the limit would take minutes.
const MOST_READ_BYTES: u64 = 64 << 20;
/// The 32-bit size that says: look in `ds64`, or, without one, nobody knows.
const ELSEWHERE: u64 = u32::MAX as u64;
/// The bytes before the first chunk, and those of the name and the size of a chunk.
const FORM_BYTES: u64 = 12;
const CHUNK_HEADER_BYTES: u64 = 8;
/// The tag of an EXTENSIBLE format.
const EXTENSIBLE: u16 = 0xFFFE;

/// The sizes of 64 bits.
#[derive(Default)]
struct LargeSizes {
    audio: u64,
    others: Vec<([u8; 4], u64)>,
}

/// The state of one walk through a file.
struct Walk<'file, File> {
    file: &'file mut File,
    headers: Headers,
    large: Option<LargeSizes>,
    /// The bytes of chunks read until now.
    read: u64,
    /// The names of the markers. They wait for the markers.
    labels: Vec<Vec<u8>>,
}

/// Reads the headers of a file of `file_bytes` bytes. An error is an error of the disk: what is wrong in the file itself
/// is in `findings`.
pub fn read_headers<File: Read + Seek>(file: &mut File, file_bytes: u64) -> std::io::Result<Headers> {
    let mut walk = Walk { file, headers: Headers { file_bytes, ..Headers::default() }, large: None, read: 0, labels: Vec::new() };
    if walk.form()? {
        walk.chunks()?;
        walk.finish();
    }
    Ok(walk.headers)
}

impl<File: Read + Seek> Walk<'_, File> {
    /// Reads at most `most` bytes from `start`.
    fn bytes(&mut self, start: u64, most: u64) -> std::io::Result<Vec<u8>> {
        let mut bytes = Vec::new();
        self.file.seek(SeekFrom::Start(start))?;
        self.file.by_ref().take(most).read_to_end(&mut bytes)?;
        Ok(bytes)
    }

    /// Reads the first twelve bytes. Gives false when this is no WAVE file.
    fn form(&mut self) -> std::io::Result<bool> {
        let form = self.bytes(0, FORM_BYTES)?;
        self.headers.container = match (form.get(..4), form.get(8..12)) {
            (Some(b"RIFF"), Some(b"WAVE")) => Container::Riff,
            (Some(b"RF64"), Some(b"WAVE")) => Container::Rf64,
            (Some(b"BW64"), Some(b"WAVE")) => Container::Bw64,
            _ => {
                self.headers.find(FindingKind::NotWave, "not a WAVE file");
                return Ok(false);
            }
        };
        self.headers.declared_file_bytes = number32(&form, 4).map(|size| u64::from(size) + CHUNK_HEADER_BYTES);
        Ok(true)
    }

    fn is_large(&self) -> bool {
        matches!(self.headers.container, Container::Rf64 | Container::Bw64)
    }

    fn chunks(&mut self) -> std::io::Result<()> {
        let (mut position, end) = (FORM_BYTES, self.headers.file_bytes);
        while end.saturating_sub(position) >= CHUNK_HEADER_BYTES {
            let header = self.bytes(position, CHUNK_HEADER_BYTES)?;
            let (Some(name), Some(size)) = (header.first_chunk::<4>().copied(), number32(&header, 4)) else { break };
            if !name.iter().all(|letter| (b' '..=b'~').contains(letter)) {
                break;
            }
            if self.headers.chunks.len() == MOST_CHUNKS {
                self.headers.find(FindingKind::TooManyChunks, format!("more than {MOST_CHUNKS} chunks: the rest is not read"));
                return Ok(());
            }
            let start = position + CHUNK_HEADER_BYTES;
            let length = self.chunk(name, start, u64::from(size))?;
            self.headers.chunks.push(ChunkPlace { name: text_of(&name), start, bytes: length });
            position = start + length + length % 2;
        }
        if end > position {
            self.headers.find(FindingKind::TrailingBytes, format!("{} bytes at the end belong to no chunk", end - position));
        }
        Ok(())
    }

    /// Gives the size of a chunk from `ds64` when its own size says so.
    fn true_size(&self, name: &[u8; 4], size: u64) -> u64 {
        match &self.large {
            Some(large) if size == ELSEWHERE && name == b"data" => large.audio,
            Some(large) if size == ELSEWHERE => large.others.iter().find(|(other, _)| other == name).map_or(size, |(_, size)| *size),
            _ => size,
        }
    }

    /// Reads one chunk and gives the bytes that it really has.
    fn chunk(&mut self, name: [u8; 4], start: u64, size: u64) -> std::io::Result<u64> {
        let present = self.headers.file_bytes - start;
        if &name == b"data" {
            return Ok(self.audio(start, size, present));
        }
        let size = self.true_size(&name, size);
        if size > present {
            self.headers.find(FindingKind::ChunkCutShort, format!("{}: it says {size} bytes and has {present}", text_of(&name)));
        }
        let length = size.min(present);
        if &name == b"axml" {
            self.headers.axml_bytes.get_or_insert(length);
        } else if is_read(&name) && self.is_first(&name) {
            let bytes = self.content(&name, start, length)?;
            self.take(&name, bytes);
        }
        Ok(length)
    }

    /// Tells whether this is the first chunk of its name. A file can have several `LIST` chunks.
    fn is_first(&mut self, name: &[u8; 4]) -> bool {
        let first = name == b"LIST" || !self.headers.chunks.iter().any(|chunk| chunk.name == text_of(name));
        if !first {
            self.headers.find(FindingKind::SecondChunk, format!("a second {} chunk is not read", text_of(name)));
        }
        first
    }

    /// Reads the content of a chunk up to the limits.
    fn content(&mut self, name: &[u8; 4], start: u64, length: u64) -> std::io::Result<Vec<u8>> {
        let most = MOST_CHUNK_BYTES.min(MOST_READ_BYTES - self.read);
        if length > most {
            self.headers.find(FindingKind::ChunkTooLong, format!("{}: only the first {most} of {length} bytes are read", text_of(name)));
        }
        self.read += length.min(most);
        self.bytes(start, length.min(most))
    }

    fn take(&mut self, name: &[u8; 4], bytes: Vec<u8>) {
        match name {
            b"ds64" => self.large_sizes(&bytes),
            b"fmt " => self.format(&bytes),
            b"bext" => {
                self.headers.bext = bext::parse(&bytes);
                if self.headers.bext.is_none() {
                    self.headers.find(FindingKind::Malformed, format!("bext: {} bytes are too short", bytes.len()));
                }
            }
            b"iXML" => {
                let (ixml, trouble) = ixml::parse(&bytes);
                self.headers.ixml = Some(ixml);
                self.malformed("iXML", trouble);
            }
            b"cue " => markers::read_cues(&mut self.headers, &bytes),
            b"LIST" => self.labels.extend(markers::read_list(&mut self.headers, bytes)),
            b"smpl" => markers::read_sampler(&mut self.headers, &bytes),
            _ => {
                let (texts, trouble) = id3::parse(&bytes);
                self.headers.id3.extend(texts);
                self.malformed("id3", trouble);
            }
        }
    }

    fn malformed(&mut self, chunk: &str, trouble: Option<String>) {
        if let Some(trouble) = trouble {
            self.headers.find(FindingKind::Malformed, format!("{chunk}: {trouble}"));
        }
    }

    fn large_sizes(&mut self, bytes: &[u8]) {
        if !self.is_large() {
            return self.headers.find(FindingKind::Malformed, "ds64: a RIFF file has no 64-bit sizes; it is not read");
        }
        let (Some(file), Some(audio), Some(count)) = (number64(bytes, 0), number64(bytes, 8), number32(bytes, 24)) else {
            return self.headers.find(FindingKind::Malformed, "ds64: too short");
        };
        let table = bytes[28..].chunks_exact(12);
        if count as usize > table.len() {
            self.headers.find(FindingKind::Malformed, format!("ds64: it declares {count} sizes and holds {}", table.len()));
        }
        let others = table.take((count as usize).min(MOST_CHUNKS)).filter_map(|row| Some((*row.first_chunk::<4>()?, number64(row, 4)?))).collect();
        self.large = Some(LargeSizes { audio, others });
        if self.headers.declared_file_bytes == Some(ELSEWHERE + CHUNK_HEADER_BYTES) {
            self.headers.declared_file_bytes = Some(file.saturating_add(CHUNK_HEADER_BYTES));
        }
    }

    fn format(&mut self, bytes: &[u8]) {
        let numbers = (number16(bytes, 0), number16(bytes, 2), number32(bytes, 4), number16(bytes, 12), number16(bytes, 14));
        let (Some(tag), Some(channels), Some(rate_hertz), Some(frame_bytes), Some(bits)) = numbers else {
            return self.headers.find(FindingKind::ImpossibleFormat, format!("the format chunk has only {} bytes", bytes.len()));
        };
        // The first two bytes of the subformat are the tag that the file would have without EXTENSIBLE.
        let subformat = number16(bytes, 24).filter(|_| tag == EXTENSIBLE);
        let format = Format { tag: subformat.unwrap_or(tag), extensible: tag == EXTENSIBLE, channels, rate_hertz, bits, frame_bytes, speaker_mask: number32(bytes, 20).filter(|_| tag == EXTENSIBLE) };
        let sample_bytes = usize::from(bits).div_ceil(8);
        let possible = channels > 0 && rate_hertz > 0 && frame_bytes > 0 && (!format.is_linear() || (bits > 0 && usize::from(channels) * sample_bytes == usize::from(frame_bytes)));
        if !possible {
            self.headers.find(FindingKind::ImpossibleFormat, format!("impossible format: {channels} channels, {rate_hertz} hertz, {bits} bits, {frame_bytes} bytes in a frame"));
        } else if !format.is_linear() {
            self.headers.find(FindingKind::CompressedAudio, format!("the audio is compressed or of an unknown kind (format tag {:#06x})", format.tag));
        }
        self.headers.format = Some(format);
    }

    /// Notes the place of the audio and gives its bytes.
    fn audio(&mut self, start: u64, size: u64, present: u64) -> u64 {
        if self.headers.audio.is_some() {
            self.headers.find(FindingKind::SecondChunk, "a second data chunk is not read");
            return size.min(present);
        }
        let frame_bytes = self.headers.format.as_ref().map_or(1, |format| u64::from(format.frame_bytes.max(1)));
        let to_the_end = present - present % frame_bytes;
        let declared_bytes = self.true_size(b"data", size);
        let unknown = size == ELSEWHERE && self.large.is_none();
        let bytes = if unknown || declared_bytes > present { to_the_end } else { declared_bytes };
        if unknown && self.is_large() {
            self.headers.find(FindingKind::SizeMissing, "the 64-bit size of the audio is missing");
        } else if unknown {
            self.headers.find(FindingKind::SizeUnknown, "the header does not know the size of the audio: it is taken to the end of the file");
        } else if declared_bytes > present {
            self.headers.find(FindingKind::AudioCutShort, format!("the audio is cut short: the header says {declared_bytes} bytes and {present} are there"));
        } else if bytes % frame_bytes != 0 {
            self.headers.find(FindingKind::PartFrame, format!("the audio ends inside a frame ({} bytes too many)", bytes % frame_bytes));
        }
        self.headers.audio = Some(Audio { start, bytes, declared_bytes, frames: None });
        bytes
    }

    /// Looks at what can only be known at the end.
    fn finish(&mut self) {
        for labels in std::mem::take(&mut self.labels) {
            markers::read_labels(&mut self.headers, &labels);
        }
        let headers = &mut self.headers;
        if let (Some(audio), Some(format)) = (&mut headers.audio, headers.format.as_ref().filter(|format| format.is_linear() && format.frame_bytes > 0)) {
            audio.frames = Some(audio.bytes / u64::from(format.frame_bytes));
        }
        if headers.format.is_none() && !headers.findings.iter().any(|finding| finding.kind == FindingKind::ImpossibleFormat) {
            headers.find(FindingKind::NoFormat, "the file has no format chunk");
        }
        if headers.audio.as_ref().is_none_or(|audio| audio.bytes == 0) {
            headers.find(FindingKind::NoAudio, "there is no audio in the file");
        }
        let unknown_size = ELSEWHERE + CHUNK_HEADER_BYTES;
        if let Some(declared) = headers.declared_file_bytes.filter(|declared| *declared != headers.file_bytes && *declared != unknown_size) {
            headers.find(FindingKind::WrongFileSize, format!("the header says a file of {declared} bytes, and it has {}", headers.file_bytes));
        }
        if headers.ixml.as_ref().and_then(|ixml| ixml.audio_sha256.as_deref()).is_some_and(|checksum| checksum.len() != record::CHECKSUM_LENGTH) {
            headers.find(FindingKind::NotSealed, "the recorder did not close this file");
        }
    }
}

/// Tells whether the content of the chunk is read. The others are only named.
fn is_read(name: &[u8; 4]) -> bool {
    matches!(name, b"ds64" | b"fmt " | b"bext" | b"iXML" | b"cue " | b"LIST" | b"smpl" | b"id3 " | b"ID3 ")
}
