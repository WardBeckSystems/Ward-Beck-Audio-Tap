// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Reads any part of a finished WAVE file: RIFF (Resource Interchange File Format), and RF64 or BW64 above 4 gigabytes.
//!
//! What a file says of itself (its UUID (Universally Unique Identifier), its checksum, where its audio is) follows the
//! rules of SPROCKETS (`identity.rs`). That code gives no place in the file, and the shared reader `wbs-wave` reads only
//! from the start to the end, so the places are read here.
//!
//! The file is opened one time, for reading only. Each read looks whether the file is still the one that was opened: a
//! file that changed is never played on.

use sha2::{Digest, Sha256};
use std::fs::{File, Metadata};
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::SystemTime;
use uuid::Uuid;

/// The longest chunks that are read. Why: a damaged size must not fill the memory.
const MOST_XML: u64 = 16 << 20;
const MOST_FORMAT: u64 = 40;
const MOST_ORIGINATION: u64 = 602;
/// The size in a 32-bit field that says: the size is in the `ds64` chunk.
const SIZE_IS_ELSEWHERE: u64 = u32::MAX as u64;
/// The size of one read while the checksum is made.
const READ_SIZE: usize = 1 << 20;

/// How one sample is stored.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Coding {
    Unsigned8,
    Integer16,
    Integer24,
    Integer32,
    Float32,
    Float64,
}

impl Coding {
    fn of(code: u16, bits: u16) -> Result<Coding, String> {
        match (code, bits) {
            (1, 8) => Ok(Coding::Unsigned8),
            (1, 16) => Ok(Coding::Integer16),
            (1, 24) => Ok(Coding::Integer24),
            (1, 32) => Ok(Coding::Integer32),
            (3, 32) => Ok(Coding::Float32),
            (3, 64) => Ok(Coding::Float64),
            _ => Err(format!("WAVE format {code} with {bits} bits is not read")),
        }
    }

    fn size(self) -> usize {
        match self {
            Coding::Unsigned8 => 1,
            Coding::Integer16 => 2,
            Coding::Integer24 => 3,
            Coding::Integer32 | Coding::Float32 => 4,
            Coding::Float64 => 8,
        }
    }

    /// Turns the samples in `bytes` into numbers from -1 to 1.
    fn convert(self, bytes: &[u8], samples: &mut [f64]) {
        match self {
            Coding::Unsigned8 => each::<1>(bytes, samples, |raw| (f64::from(raw[0]) - 128.0) / 128.0),
            Coding::Integer16 => each::<2>(bytes, samples, |raw| f64::from(i16::from_le_bytes(raw)) / 32_768.0),
            Coding::Integer24 => each::<3>(bytes, samples, |raw| f64::from(i32::from_le_bytes([0, raw[0], raw[1], raw[2]])) / 2_147_483_648.0),
            Coding::Integer32 => each::<4>(bytes, samples, |raw| f64::from(i32::from_le_bytes(raw)) / 2_147_483_648.0),
            Coding::Float32 => each::<4>(bytes, samples, |raw| finite(f64::from(f32::from_le_bytes(raw)))),
            Coding::Float64 => each::<8>(bytes, samples, |raw| finite(f64::from_le_bytes(raw))),
        }
    }
}

/// Gives silence for a sample that is no number, as the profile counts it.
fn finite(sample: f64) -> f64 {
    if sample.is_finite() { sample } else { 0.0 }
}

fn each<const SIZE: usize>(bytes: &[u8], samples: &mut [f64], convert: impl Fn([u8; SIZE]) -> f64) {
    for (sample, raw) in samples.iter_mut().zip(bytes.as_chunks::<SIZE>().0) {
        *sample = convert(*raw);
    }
}

/// What the headers say.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Headers {
    /// None: the file is older than the identifiers, or another machine made it.
    pub identifier: Option<Uuid>,
    /// The checksum of the audio that was put in when the file was closed. None: it was not closed.
    pub audio_sha256: Option<String>,
    pub sample_rate: u32,
    pub track_count: u16,
    pub frame_count: u64,
    /// The samples from midnight to the first one. None: the file does not say.
    pub samples_of_day: Option<u64>,
    coding: Coding,
    audio_start: u64,
}

impl Headers {
    fn frame_size(&self) -> u64 {
        u64::from(self.track_count) * self.coding.size() as u64
    }
}

/// The chunks of a file, as they are found.
#[derive(Default)]
struct Chunks {
    long_size: Option<u64>,
    format: Option<Vec<u8>>,
    origination: Option<Vec<u8>>,
    xml: Option<String>,
    /// The first byte of the audio, and the size that is said of it.
    audio: Option<(u64, Option<u64>)>,
}

/// Reads the four letters and the size of the next chunk. None: the end, or no chunk starts here.
fn chunk_header(file: &mut impl Read) -> Option<([u8; 4], u64)> {
    let mut bytes = [0u8; 8];
    file.read_exact(&mut bytes).ok()?;
    let [first, second, third, fourth, size @ ..] = bytes;
    let name = [first, second, third, fourth];
    name.iter().all(|letter| (b' '..=b'~').contains(letter)).then(|| (name, u64::from(u32::from_le_bytes(size))))
}

fn content(file: &mut impl Read, size: u64, most: u64) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(size.min(most)).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Gives the 64-bit number at `place` of `bytes`.
fn long_number(bytes: &[u8], place: usize) -> Option<u64> {
    bytes.get(place..place + 8)?.try_into().ok().map(u64::from_le_bytes)
}

/// Gives the text of the first element `name` of `xml` (Extensible Markup Language).
fn element<'xml>(xml: &'xml str, name: &str) -> Option<&'xml str> {
    let (_, after) = xml.split_once(&format!("<{name}>"))?;
    Some(after.split_once(&format!("</{name}>"))?.0.trim())
}

impl Chunks {
    fn read(file: &mut (impl Read + Seek)) -> std::io::Result<Chunks> {
        let (mut chunks, mut position) = (Chunks::default(), 12u64);
        while let Some((name, size)) = chunk_header(file) {
            let start = position + 8;
            let mut length = size;
            match &name {
                b"ds64" => chunks.long_size = long_number(&content(file, size, 28)?, 8),
                b"fmt " => chunks.format = Some(content(file, size, MOST_FORMAT)?),
                b"bext" if chunks.origination.is_none() => chunks.origination = Some(content(file, size, MOST_ORIGINATION)?),
                b"iXML" if chunks.xml.is_none() => chunks.xml = Some(String::from_utf8_lossy(&content(file, size, MOST_XML)?).into_owned()),
                b"data" if chunks.audio.is_none() => {
                    let said = if size == SIZE_IS_ELSEWHERE { chunks.long_size } else { Some(size) };
                    chunks.audio = Some((start, said));
                    let Some(said) = said else { break };
                    length = said;
                }
                _ => {}
            }
            let Some(next) = start.checked_add(length).and_then(|end| end.checked_add(length % 2)) else { break };
            position = next;
            file.seek(SeekFrom::Start(position))?;
        }
        Ok(chunks)
    }

    /// Puts what was found together for a file of `file_length` bytes. An error is the reason why it cannot be played.
    fn headers(self, file_length: u64) -> Result<Headers, String> {
        let format = self.format.ok_or("it has no format chunk")?;
        let word = |place: usize| format.get(place..place + 2).map_or(0, |bytes| u16::from_le_bytes([bytes[0], bytes[1]]));
        // The extended form has the real code at the start of its subformat.
        let code = if word(0) == 0xFFFE { word(24) } else { word(0) };
        let coding = Coding::of(code, word(14))?;
        let (track_count, sample_rate) = (word(2), u32::from(word(4)) | u32::from(word(6)) << 16);
        let frame_size = u64::from(track_count) * coding.size() as u64;
        if track_count == 0 || sample_rate == 0 || u64::from(word(12)) != frame_size {
            return Err("its format chunk is damaged".into());
        }
        let (audio_start, said) = self.audio.ok_or("there is no audio in it")?;
        let present = file_length.saturating_sub(audio_start);
        let size = said.ok_or("it does not say how long its audio is, so it was not closed")?;
        if size > present {
            return Err(format!("it is cut short: it says {size} bytes of audio and has {present}"));
        }
        // A file above 4 gigabytes from before RF64: its size does not fit in its field.
        if size % frame_size != 0 || present - size > SIZE_IS_ELSEWHERE {
            return Err("its size does not agree with its audio".into());
        }
        let xml = self.xml.unwrap_or_default();
        Ok(Headers {
            identifier: element(&xml, "FILE_UID").and_then(|text| Uuid::parse_str(text).ok()),
            audio_sha256: element(&xml, "AUDIO_SHA256").filter(|text| text.len() == 64).map(str::to_ascii_lowercase),
            sample_rate,
            track_count,
            frame_count: size / frame_size,
            samples_of_day: self.origination.and_then(|bytes| long_number(&bytes, 338)),
            coding,
            audio_start,
        })
    }
}

/// What tells one state of a file from another.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    length: u64,
    modified: Option<SystemTime>,
}

impl Stamp {
    fn of(metadata: &Metadata) -> Stamp {
        Stamp { length: metadata.len(), modified: metadata.modified().ok() }
    }
}

/// Tells whether both are one file, not a file and a copy that took its name.
#[cfg(unix)]
fn is_same_file(first: &Metadata, second: &Metadata) -> bool {
    use std::os::unix::fs::MetadataExt;
    (first.dev(), first.ino()) == (second.dev(), second.ino())
}

#[cfg(not(unix))]
fn is_same_file(first: &Metadata, second: &Metadata) -> bool {
    Stamp::of(first) == Stamp::of(second)
}

/// Fills `bytes` from byte `position` of `file`. The place where the file stands is not used.
#[cfg(unix)]
fn read_at(file: &File, bytes: &mut [u8], position: u64) -> std::io::Result<()> {
    std::os::unix::fs::FileExt::read_exact_at(file, bytes, position)
}

#[cfg(windows)]
fn read_at(file: &File, mut bytes: &mut [u8], mut position: u64) -> std::io::Result<()> {
    while !bytes.is_empty() {
        let count = std::os::windows::fs::FileExt::seek_read(file, bytes, position)?;
        if count == 0 {
            return Err(std::io::ErrorKind::UnexpectedEof.into());
        }
        bytes = &mut bytes[count..];
        position += count as u64;
    }
    Ok(())
}

/// What a test does before each read, with the first sample that is read. Why: a slow disk is made with it.
pub(crate) type BeforeRead = std::sync::Arc<dyn Fn(u64) + Send + Sync>;

/// A finished recording that is open for reading.
pub(crate) struct WaveFile {
    path: PathBuf,
    file: File,
    stamp: Stamp,
    pub headers: Headers,
    changed: AtomicBool,
    /// Why the last read failed. None: it did not.
    trouble: Mutex<Option<String>>,
    pub before_read: Option<BeforeRead>,
}

impl WaveFile {
    /// Opens the file at `path`. An error is the reason why it cannot be played.
    pub fn open(path: &Path) -> Result<WaveFile, String> {
        let fail = |error: std::io::Error| format!("it cannot be read: {error}");
        let file = File::open(path).map_err(fail)?;
        let stamp = Stamp::of(&file.metadata().map_err(fail)?);
        let mut reader = BufReader::new(&file);
        let mut form = [0u8; 12];
        reader.read_exact(&mut form).map_err(|_| "it is not a WAVE file")?;
        if &form[..4] == b"fLaC" {
            return Err("it is a FLAC (Free Lossless Audio Codec) copy, which this player does not read; use the recording that it was made from".into());
        }
        if ![b"RIFF", b"RF64", b"BW64"].iter().any(|name| form.starts_with(*name)) || &form[8..] != b"WAVE" {
            return Err("it is not a WAVE file".into());
        }
        let headers = Chunks::read(&mut reader).map_err(fail)?.headers(stamp.length)?;
        Ok(WaveFile { path: path.to_path_buf(), file, stamp, headers, changed: AtomicBool::new(false), trouble: Mutex::new(None), before_read: None })
    }

    fn check_unchanged(&self) -> Result<(), String> {
        let now = self.file.metadata().map_err(|error| error.to_string())?;
        if Stamp::of(&now) != self.stamp {
            self.changed.store(true, Ordering::Release);
        }
        // Once changed, always changed: a second change can give the old time back.
        if self.changed.load(Ordering::Acquire) { Err("the file changed while it was loaded; load it again".into()) } else { Ok(()) }
    }

    /// Fills `frames` from sample `first_sample` on, all tracks side by side. `bytes` is room that the caller keeps.
    pub fn read(&self, first_sample: u64, bytes: &mut Vec<u8>, frames: &mut [f64]) -> Result<(), String> {
        if let Some(before_read) = &self.before_read {
            before_read(first_sample);
        }
        bytes.resize(frames.len() * self.headers.coding.size(), 0);
        let read = read_at(&self.file, bytes, self.headers.audio_start + first_sample * self.headers.frame_size());
        // After the read: what a change before the look left in `bytes` is not used.
        let result = self.check_unchanged().and_then(|()| read.map_err(|error| format!("the file cannot be read: {error}")));
        if result.is_ok() {
            self.headers.coding.convert(bytes, frames);
        }
        *crate::mail::lock(&self.trouble) = result.as_ref().err().cloned();
        result
    }

    pub fn trouble(&self) -> Option<String> {
        crate::mail::lock(&self.trouble).clone()
    }

    /// Tells whether the file is still where it was found. When it is not, the open file still gives the right audio.
    pub fn is_in_place(&self) -> bool {
        self.file.metadata().and_then(|open| Ok(is_same_file(&open, &std::fs::metadata(&self.path)?))).unwrap_or(false)
    }

    /// Reads all the audio and compares it with the checksum in the file. It takes seconds for a long recording.
    pub fn check_audio(&self) -> Result<(), String> {
        let (mut checksum, mut bytes) = (Sha256::new(), vec![0u8; READ_SIZE]);
        let (mut position, end) = (self.headers.audio_start, self.headers.audio_start + self.headers.frame_count * self.headers.frame_size());
        while position < end {
            let part = &mut bytes[..(end - position).min(READ_SIZE as u64) as usize];
            read_at(&self.file, part, position).map_err(|error| format!("it cannot be read: {error}"))?;
            checksum.update(&*part);
            position += part.len() as u64;
        }
        self.check_unchanged()?;
        let now: String = checksum.finalize().iter().map(|byte| format!("{byte:02x}")).collect();
        if self.headers.audio_sha256.as_ref() == Some(&now) { Ok(()) } else { Err("its audio does not have the checksum that it was closed with".into()) }
    }
}
