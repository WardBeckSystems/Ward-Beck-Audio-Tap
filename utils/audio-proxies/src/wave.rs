// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The source of a proxy: a WAVE file, opened for reading only, with its UUID (Universally Unique Identifier), the
//! checksum that its recorder stored in it, and where its audio is.
//!
//! Why a reader of its own: a utility cannot depend on a module, and SPROCKETS writes these fields (its identity.rs,
//! WardBeckSystems/WBSps.ca-Site-building-tools#139). The rules for the length of the audio are the same as there, so
//! that the checksum of the same bytes is counted.

use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;
use uuid::Uuid;

/// The size in a 32-bit field that says: the size is in the chunk `ds64` of an RF64 or BW64 file, or nobody knows it.
const SIZE_IS_ELSEWHERE: u64 = u32::MAX as u64;
/// The longest iXML chunk that is read. Why: a damaged size must not fill the memory.
const MOST_XML: u64 = 16 << 20;
/// The format codes of a WAVE file: PCM (Pulse-Code Modulation), float, and "the code is in the extension".
const PCM: u16 = 1;
const FLOAT: u16 = 3;
const EXTENSIBLE: u16 = 0xFFFE;

/// How one sample is stored, little end first.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleFormat {
    Integer16,
    Integer24,
    Integer32,
    Float32,
}

impl SampleFormat {
    /// Gives the size of one sample in bytes.
    pub fn size(self) -> usize {
        match self {
            SampleFormat::Integer16 => 2,
            SampleFormat::Integer24 => 3,
            SampleFormat::Integer32 | SampleFormat::Float32 => 4,
        }
    }
}

/// How the audio is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Format {
    pub sample: SampleFormat,
    pub channels: usize,
    pub sample_rate: u32,
}

impl Format {
    /// Gives the size of one frame (a sample of every channel) in bytes.
    pub fn frame_size(&self) -> usize {
        self.sample.size() * self.channels
    }
}

/// What tells that a file is still the one that was read: where it is, its length and the time of its last change.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Witness {
    pub path: PathBuf,
    pub length: u64,
    /// In nanoseconds since 1970.
    pub modified: u64,
}

/// An open WAVE file.
pub struct Source {
    file: File,
    pub witness: Witness,
    pub identifier: Uuid,
    /// None: the recording is still growing, or it was cut short.
    pub stored_checksum: Option<String>,
    pub format: Format,
    audio_start: u64,
    audio_length: u64,
}

/// Gives the text of the first element `name` of `xml`.
fn element<'xml>(xml: &'xml str, name: &str) -> Option<&'xml str> {
    let (_, after) = xml.split_once(&format!("<{name}>"))?;
    Some(after.split_once(&format!("</{name}>"))?.0.trim())
}

/// Tells if `text` is a SHA-256 (Secure Hash Algorithm, 256 bits) in hexadecimal.
pub fn is_checksum(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|letter| letter.is_ascii_hexdigit())
}

/// Reads the four letters and the size of the next chunk. None at the end, or where no chunk starts.
fn chunk_header(file: &mut impl Read) -> Option<([u8; 4], u64)> {
    let mut bytes = [0u8; 8];
    file.read_exact(&mut bytes).ok()?;
    let [first, second, third, fourth, size @ ..] = bytes;
    let name = [first, second, third, fourth];
    name.iter().all(|letter| (b' '..=b'~').contains(letter)).then_some((name, u64::from(u32::from_le_bytes(size))))
}

/// Gives the length of the audio that starts at `audio_start`, when the file says `size`. None: it does not say one.
///
/// Why: a recording above 4 gigabytes from before RF64 does not say its size, and a damaged file says too much. Then the
/// audio goes to the end of the file, in whole frames. The checksum tells afterwards whether that is right.
fn audio_length(size: Option<u64>, audio_start: u64, file_length: u64, frame_size: u64) -> u64 {
    let present = file_length - audio_start.min(file_length);
    size.filter(|size| *size <= present).unwrap_or(present - present % frame_size.max(1))
}

/// Tells whether a file with these first twelve bytes is RF64 (EBU (European Broadcasting Union) Tech 3306) or BW64 (ITU-R
/// (International Telecommunication Union, Radiocommunication Sector) BS.2088): a WAVE file whose sizes have 64 bits, in the
/// chunk `ds64`. SPROCKETS makes RF64 above 4 gigabytes. None: it is no WAVE file.
fn is_long(form: &[u8; 12]) -> Option<bool> {
    match (&form[..4], &form[8..]) {
        (b"RIFF", b"WAVE") => Some(false),
        (b"RF64" | b"BW64", b"WAVE") => Some(true),
        _ => None,
    }
}

/// Reads the size of the audio from the content of the chunk `ds64`. None: the chunk is too short.
fn long_size(file: &mut impl Read, size: u64) -> std::io::Result<Option<u64>> {
    let mut sizes = Vec::new();
    file.take(size.min(16)).read_to_end(&mut sizes)?;
    Ok(sizes.get(8..16).and_then(|bytes| bytes.try_into().ok()).map(u64::from_le_bytes))
}

/// Reads the format chunk. An error is a form that is not made here.
fn format_of(chunk: &[u8]) -> Result<Format, String> {
    let short = |at: usize| chunk.get(at..at + 2).map(|bytes| u16::from_le_bytes([bytes[0], bytes[1]])).ok_or("the format chunk is too short");
    let code = match short(0)? {
        EXTENSIBLE => short(24)?,
        code => code,
    };
    let (channels, sample_rate, frame_size, bits) = (usize::from(short(2)?), u32::from(short(4)?) | u32::from(short(6)?) << 16, usize::from(short(12)?), short(14)?);
    let sample = match (code, bits) {
        (PCM, 16) => SampleFormat::Integer16,
        (PCM, 24) => SampleFormat::Integer24,
        (PCM, 32) => SampleFormat::Integer32,
        (FLOAT, 32) => SampleFormat::Float32,
        _ => return Err(format!("format {code} with {bits} bits is not read here")),
    };
    let format = Format { sample, channels, sample_rate };
    if channels == 0 || sample_rate == 0 || format.frame_size() != frame_size {
        return Err("the format chunk is damaged".into());
    }
    Ok(format)
}

/// The most chunks of a file. Why: a page waits for the answer, and a file of nothing but empty chunks takes minutes.
const MOST_CHUNKS: usize = 1024;

/// The chunks of a WAVE file that are of use here.
#[derive(Default)]
struct Chunks {
    format: Vec<u8>,
    /// The first byte of the audio, and its length.
    audio: Option<(u64, u64)>,
    /// The size of the audio in the chunk `ds64`.
    long_size: Option<u64>,
    xml: String,
}

/// Reads the chunks after the first 12 bytes of `file`. The audio itself is passed over.
fn read_chunks(file: &mut BufReader<&File>, file_length: u64, is_long: bool) -> std::io::Result<Chunks> {
    let mut chunks = Chunks::default();
    let (mut position, mut count) = (12u64, 0);
    while let Some((name, size)) = chunk_header(file) {
        count += 1;
        if count > MOST_CHUNKS {
            return Err(std::io::Error::other("it has too many chunks for a recording"));
        }
        let start = position + 8;
        let mut length = size;
        match &name {
            b"fmt " => {
                chunks.format.clear();
                file.take(size.min(40)).read_to_end(&mut chunks.format)?;
            }
            b"ds64" if is_long => chunks.long_size = long_size(file, size)?,
            b"data" if chunks.audio.is_none() => {
                let frame_size = chunks.format.get(12..14).map_or(1, |bytes| u64::from(u16::from_le_bytes([bytes[0], bytes[1]])));
                let said = if size == SIZE_IS_ELSEWHERE { chunks.long_size } else { Some(size) };
                length = audio_length(said, start, file_length, frame_size);
                chunks.audio = Some((start, length));
            }
            b"iXML" if chunks.xml.is_empty() => {
                let mut bytes = Vec::new();
                file.take(size.min(MOST_XML)).read_to_end(&mut bytes)?;
                chunks.xml = String::from_utf8_lossy(&bytes).into_owned();
            }
            _ => {}
        }
        position = start + length + length % 2;
        file.seek(SeekFrom::Start(position))?;
    }
    Ok(chunks)
}

/// Gives the length of the open file and the time of its last change, in nanoseconds since 1970.
fn length_and_time(file: &File) -> std::io::Result<(u64, u64)> {
    let metadata = file.metadata()?;
    let modified = metadata.modified()?.duration_since(UNIX_EPOCH).map_or(0, |since| since.as_nanos() as u64);
    Ok((metadata.len(), modified))
}

impl Source {
    /// Opens the WAVE file at `path` and reads its chunk headers and its iXML, not its audio.
    pub fn open(path: &Path) -> Result<Source, String> {
        let fail = |error: std::io::Error| format!("the file cannot be read: {error}");
        // Before it is opened: to open a pipe would wait for ever.
        if !std::fs::metadata(path).map_err(fail)?.is_file() {
            return Err("this is not a file".into());
        }
        let file = File::open(path).map_err(fail)?;
        let (length, modified) = length_and_time(&file).map_err(fail)?;
        let mut reader = BufReader::new(&file);
        let mut form = [0u8; 12];
        let is_long = reader.read_exact(&mut form).ok().and_then(|()| is_long(&form)).ok_or("this is not a WAVE file")?;
        let chunks = read_chunks(&mut reader, length, is_long).map_err(fail)?;
        let (audio_start, audio_length) = chunks.audio.ok_or("there is no audio in the file")?;
        let identifier = element(&chunks.xml, "FILE_UID").and_then(|text| Uuid::parse_str(text).ok()).ok_or("the recording has no UUID")?;
        let stored_checksum = element(&chunks.xml, "AUDIO_SHA256").filter(|text| is_checksum(text)).map(str::to_ascii_lowercase);
        let format = format_of(&chunks.format)?;
        let witness = Witness { path: path.to_path_buf(), length, modified };
        Ok(Source { file, witness, identifier, stored_checksum, format, audio_start, audio_length })
    }

    /// Gives the number of whole frames of the audio.
    pub fn frames(&self) -> u64 {
        self.audio_length / self.format.frame_size() as u64
    }

    /// Tells if the open file has the length and the time that it had when it was opened.
    pub fn is_unchanged(&self) -> bool {
        length_and_time(&self.file).is_ok_and(|now| now == (self.witness.length, self.witness.modified))
    }

    /// Reads all the bytes of the audio in blocks of `frames` frames and gives each block to `take`, which can stop it with an error.
    /// The last block can be shorter, and can end in a part of a frame when the file is damaged.
    pub fn read_audio<Failure: From<String>>(&self, frames: usize, mut take: impl FnMut(&[u8]) -> Result<(), Failure>) -> Result<(), Failure> {
        let fail = |error: std::io::Error| Failure::from(format!("the file cannot be read: {error}"));
        let mut file = &self.file;
        file.seek(SeekFrom::Start(self.audio_start)).map_err(fail)?;
        let mut block = vec![0u8; frames.max(1) * self.format.frame_size()];
        let mut left = self.audio_length;
        while left > 0 {
            let size = left.min(block.len() as u64) as usize;
            file.read_exact(&mut block[..size]).map_err(fail)?;
            take(&block[..size])?;
            left -= size as u64;
        }
        Ok(())
    }
}

/// Gives the sample in `bytes` as a whole number in which full scale is 2^31. A float above full scale is held there,
/// and a float that is not a number is silence.
#[inline(always)]
pub fn sample_value(format: SampleFormat, bytes: &[u8]) -> i32 {
    match format {
        SampleFormat::Integer16 => i32::from_le_bytes([0, 0, bytes[0], bytes[1]]),
        SampleFormat::Integer24 => i32::from_le_bytes([0, bytes[0], bytes[1], bytes[2]]),
        SampleFormat::Integer32 => i32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]),
        SampleFormat::Float32 => (f64::from(f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]])) * 2_147_483_648.0) as i32,
    }
}
