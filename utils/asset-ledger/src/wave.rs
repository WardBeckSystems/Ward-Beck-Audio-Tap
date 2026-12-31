// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The audio of a WAVE file: where it is, what the file says of itself, and its checksum. The file is opened for reading only.
//!
//! The rules are those of SPROCKETS (`identity.rs`, WardBeckSystems/WBSps.ca-Site-building-tools#139), which writes the checksum:
//! SHA-256 (Secure Hash Algorithm, 256 bits) of the audio data alone. RF64 and BW64 (WAVE files above 4 gigabytes) keep
//! their sizes in a chunk `ds64`; they are read too.

use crate::line::{hash_text, is_hash};
use crate::priority::forget_cached;
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;
use uuid::Uuid;

/// The longest iXML chunk that is read. Why: a damaged size must not fill the memory.
const MOST_XML: u64 = 16 << 20;
/// The most chunks of a file. Why: a file of nothing but empty chunks would hold the scrubber for hours.
const MOST_CHUNKS: usize = 1024;
/// The size of one read of the audio.
pub(crate) const READ_SIZE: usize = 1 << 20;

/// A WAVE file that is open for reading.
#[derive(Debug)]
pub struct Wave {
    file: File,
    /// The UUID (Universally Unique Identifier) in the file. None: another machine made it, or it is older than the identifiers.
    pub asset: Option<Uuid>,
    /// The checksum that was put in the file when it was closed. None: it was not closed.
    pub audio_sha256: Option<String>,
    audio_start: u64,
    audio_bytes: u64,
}

/// What the chunks of a file say.
#[derive(Default)]
struct Chunks {
    /// The size of the audio in the `ds64` chunk.
    long_audio_bytes: Option<u64>,
    frame_bytes: u64,
    audio: Option<(u64, u64)>,
    xml: Option<String>,
}

/// Gives the text of the first element `name` of `xml` (Extensible Markup Language).
fn element<'xml>(xml: &'xml str, name: &str) -> Option<&'xml str> {
    let (_, after) = xml.split_once(&format!("<{name}>"))?;
    Some(after.split_once(&format!("</{name}>"))?.0.trim())
}

/// Reads the name and the size of the next chunk. None: the end, or no chunk starts here (a file cut short).
fn chunk_header(file: &mut impl Read) -> std::io::Result<Option<([u8; 4], u64)>> {
    let mut bytes = Vec::new();
    file.take(8).read_to_end(&mut bytes)?;
    let Ok([first, second, third, fourth, size @ ..]) = <[u8; 8]>::try_from(bytes) else { return Ok(None) };
    let name = [first, second, third, fourth];
    Ok(name.iter().all(|letter| (b' '..=b'~').contains(letter)).then(|| (name, u64::from(u32::from_le_bytes(size)))))
}

impl Chunks {
    /// Reads one chunk whose content starts at `start`. Gives its length.
    fn read_one(&mut self, file: &mut impl Read, name: &[u8; 4], size: u64, start: u64, file_bytes: u64) -> std::io::Result<u64> {
        let mut content = |most: u64| {
            let mut bytes = Vec::new();
            file.take(size.min(most)).read_to_end(&mut bytes).map(|_| bytes)
        };
        match name {
            b"ds64" => self.long_audio_bytes = content(16)?.get(8..16).and_then(|bytes| bytes.try_into().ok()).map(u64::from_le_bytes),
            b"fmt " => self.frame_bytes = content(16)?.get(12..14).map_or(1, |bytes| u64::from(u16::from_le_bytes([bytes[0], bytes[1]]))),
            b"data" if self.audio.is_none() => {
                let length = self.audio_bytes(size, file_bytes.saturating_sub(start));
                self.audio = Some((start, length));
                return Ok(length);
            }
            b"iXML" if self.xml.is_none() => self.xml = Some(String::from_utf8_lossy(&content(MOST_XML)?).into_owned()),
            _ => {}
        }
        Ok(size)
    }

    /// Gives the length of the audio. A size that is not known, or that is more than the file has, gives the whole frames to the
    /// end of the file, as SPROCKETS counts them.
    fn audio_bytes(&self, size: u64, present: u64) -> u64 {
        let said = if size == u64::from(u32::MAX) { self.long_audio_bytes } else { Some(size) };
        said.filter(|said| *said <= present).unwrap_or(present - present % self.frame_bytes.max(1))
    }
}

impl Wave {
    /// Opens the file and reads its chunk headers and its iXML, not its audio.
    pub fn open(path: &Path) -> std::io::Result<Wave> {
        let file = File::open(path)?;
        let file_bytes = file.metadata()?.len();
        let mut reader = BufReader::new(file);
        let mut form = Vec::new();
        reader.by_ref().take(12).read_to_end(&mut form)?;
        let refuse = |reason: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, reason.to_string());
        if form.len() < 12 || ![&b"RIFF"[..], b"RF64", b"BW64"].contains(&&form[..4]) || &form[8..] != b"WAVE" {
            return Err(refuse("not a WAVE file"));
        }
        let (mut chunks, mut position, mut count) = (Chunks::default(), 12, 0);
        while let Some((name, size)) = chunk_header(&mut reader)? {
            count += 1;
            if count > MOST_CHUNKS {
                return Err(refuse("too many chunks for a recording"));
            }
            let start = position + 8;
            let length = chunks.read_one(&mut reader, &name, size, start, file_bytes)?;
            position = start + length + length % 2;
            reader.seek(SeekFrom::Start(position))?;
        }
        let (audio_start, audio_bytes) = chunks.audio.ok_or_else(|| refuse("no audio in the file"))?;
        let xml = chunks.xml.unwrap_or_default();
        Ok(Wave {
            file: reader.into_inner(),
            asset: element(&xml, "FILE_UID").and_then(|text| Uuid::parse_str(text).ok()),
            audio_sha256: element(&xml, "AUDIO_SHA256").map(str::to_ascii_lowercase).filter(|text| is_hash(text)),
            audio_start,
            audio_bytes,
        })
    }

    /// Reads all the audio and gives its checksum. `after_each` hears how many bytes each read gave, and gives false to stop.
    /// None: it was stopped.
    pub fn checksum(&mut self, mut after_each: impl FnMut(u64) -> bool) -> std::io::Result<Option<String>> {
        // From the disk, not from the memory where the system keeps what was read or written before: else a flipped bit on
        // the disk stays unseen for as long as the good copy is in the memory.
        forget_cached(&self.file);
        self.file.seek(SeekFrom::Start(self.audio_start))?;
        let (mut left, mut hash, mut bytes) = (self.audio_bytes, Sha256::new(), vec![0u8; READ_SIZE]);
        while left > 0 {
            let wanted = left.min(READ_SIZE as u64) as usize;
            let count = match self.file.read(&mut bytes[..wanted]) {
                Ok(0) => break,
                Ok(count) => count,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            hash.update(&bytes[..count]);
            left -= count as u64;
            if !after_each(count as u64) {
                return Ok(None);
            }
        }
        forget_cached(&self.file);
        Ok(Some(hash_text(hash)))
    }
}
