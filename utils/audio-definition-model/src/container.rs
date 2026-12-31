// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The chunks of a WAVE file: RIFF (Resource Interchange File Format), RF64 and BW64, read and laid out.
//!
//! Where the layout comes from: ITU-R BS.2088-2, sections 2 to 4 (BW64, `ds64`, the size rules, the padding byte) and annex 2
//! (the format chunk). RF64 is the older name of the same layout (EBU (European Broadcasting Union) Tech 3306).
//!
//! A size in the file is never believed: each chunk is compared with the length of the file, and one that is longer than
//! what is there is marked as cut short.

use crate::channel_allocation::ChannelAllocation;
use crate::document::Document;
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// The four letters of a chunk.
pub type ChunkName = [u8; 4];

/// The size in a 32-bit field that says: the size is in the `ds64` chunk (section 2.4).
const SIZE_IS_ELSEWHERE: u32 = u32::MAX;
/// The size of the name and the size field before each chunk, and of the form with its type at the start of a file.
const CHUNK_HEADER_SIZE: u64 = 8;
const FORM_SIZE: u64 = 12;
/// The size of the `ds64` chunk without its table, and of one row in the table (section 4.1).
const SIZES_SIZE: usize = 28;
const SIZES_ROW_SIZE: usize = 12;
/// The longest `axml`, `chna`, `iXML`, `ds64` or format chunk that is read. Why: a damaged size must not fill the memory.
const MOST_METADATA: u64 = 256 << 20;
/// The most chunks in a file. Why: a file of zero-length chunks must not fill it either.
const MOST_CHUNKS: usize = 1 << 16;

/// A chunk of the file.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Chunk {
    pub name: ChunkName,
    /// The first byte of its content, and the number of bytes that the file says it has.
    pub start: u64,
    pub length: u64,
    /// The file ends before the chunk does.
    pub is_cut_short: bool,
}

/// What the format chunk says of the audio.
#[derive(Clone, Debug, PartialEq)]
pub struct Format {
    /// The content of the chunk as it is in the file.
    pub bytes: Vec<u8>,
    /// Whether the audio is PCM (Pulse-Code Modulation) in whole numbers.
    pub is_linear: bool,
    pub channel_count: u16,
    pub sample_rate: u32,
    /// The bytes of one sample of every channel, and the bits of one sample.
    pub frame_size: u16,
    pub bit_depth: u16,
}

/// The subformat of PCM in the extended form of the format chunk.
const LINEAR_SUBFORMAT: [u8; 16] = [1, 0, 0, 0, 0, 0, 0x10, 0, 0x80, 0, 0, 0xAA, 0, 0x38, 0x9B, 0x71];

impl Format {
    fn read(bytes: Vec<u8>) -> Result<Format, String> {
        if bytes.len() < 16 {
            return Err("the format chunk is shorter than 16 bytes".into());
        }
        let short = |at: usize| u16::from_le_bytes([bytes[at], bytes[at + 1]]);
        let is_linear = match short(0) {
            1 => true,
            // The extended form: PCM when its subformat says so and all the bits of a sample are used.
            0xFFFE => bytes.get(24..40) == Some(&LINEAR_SUBFORMAT[..]) && short(18) == short(14),
            _ => false,
        };
        let format = Format { is_linear, channel_count: short(2), sample_rate: u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]), frame_size: short(12), bit_depth: short(14), bytes };
        if format.channel_count == 0 || format.sample_rate == 0 || format.frame_size == 0 {
            return Err("the format chunk has no channels, no sample rate or no frame size".into());
        }
        let expected = u32::from(format.channel_count) * u32::from(format.bit_depth.div_ceil(8));
        if is_linear && expected != u32::from(format.frame_size) {
            return Err(format!("the format chunk says {} bytes for a frame, where {expected} are expected", format.frame_size));
        }
        Ok(format)
    }

    /// Gives the plain PCM format chunk of the same audio. Why: ITU-R BS.2088-2 section 2.6.2 says not to use the extended form,
    /// so that its loudspeaker positions cannot contradict the model.
    pub(crate) fn plain_linear(&self) -> Vec<u8> {
        let mut bytes = self.bytes[..16].to_vec();
        bytes[..2].copy_from_slice(&1u16.to_le_bytes());
        bytes
    }
}

/// The chunks of a WAVE file that was opened, and its format. The metadata is read when it is asked for.
#[derive(Clone, Debug)]
pub struct WaveFile {
    pub path: PathBuf,
    /// `RIFF`, `RF64` or `BW64`.
    pub form: ChunkName,
    pub format: Format,
    pub chunks: Vec<Chunk>,
    /// The audio. When the file could not say its size (`audio_size_is_known`), it goes to the end of the file in whole frames.
    pub audio: Chunk,
    pub audio_size_is_known: bool,
    /// Where the chunks stop making sense, when that is before the end of the file.
    pub damaged_at: Option<u64>,
    pub file_length: u64,
}

/// The 64-bit sizes of a `ds64` chunk.
struct LongSizes {
    audio: u64,
    others: Vec<(ChunkName, u64)>,
}

impl LongSizes {
    fn read(bytes: &[u8]) -> Result<LongSizes, String> {
        let long = |at: usize| bytes.get(at..at + 8).and_then(|bytes| bytes.try_into().ok()).map(u64::from_le_bytes);
        let row_count = bytes.get(24..SIZES_SIZE).and_then(|bytes| bytes.try_into().ok()).map(u32::from_le_bytes);
        let (Some(audio), Some(row_count)) = (long(8), row_count) else { return Err(format!("the ds64 chunk is shorter than {SIZES_SIZE} bytes")) };
        let rows: Vec<(ChunkName, u64)> = bytes[SIZES_SIZE..].chunks_exact(SIZES_ROW_SIZE).take(row_count as usize).filter_map(|row| Some((row[..4].try_into().ok()?, u64::from_le_bytes(row[4..].try_into().ok()?)))).collect();
        if rows.len() != row_count as usize {
            return Err(format!("the ds64 chunk says {row_count} sizes and has {}", rows.len()));
        }
        Ok(LongSizes { audio, others: rows })
    }

    fn of(&self, name: &ChunkName) -> Option<u64> {
        if name == b"data" { Some(self.audio) } else { self.others.iter().find(|(known, _)| known == name).map(|(_, size)| *size) }
    }
}

/// Reads the chunks of one file, one after the other.
struct ChunkReader {
    file: BufReader<File>,
    file_length: u64,
    position: u64,
    long_sizes: Option<LongSizes>,
    /// The size of the audio is not known, so it was taken as all the rest of the file.
    is_audio_to_the_end: bool,
}

impl ChunkReader {
    /// Reads the name and the size of the next chunk. None: the end of the file, or something that is not a chunk.
    fn next_header(&mut self) -> std::io::Result<Option<(ChunkName, u32)>> {
        if self.file_length.saturating_sub(self.position) < CHUNK_HEADER_SIZE {
            return Ok(None);
        }
        self.file.seek(SeekFrom::Start(self.position))?;
        let mut header = [0u8; CHUNK_HEADER_SIZE as usize];
        self.file.read_exact(&mut header)?;
        let name = [header[0], header[1], header[2], header[3]];
        let size = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
        Ok(name.iter().all(|letter| (b' '..=b'~').contains(letter)).then_some((name, size)))
    }

    /// Makes the chunk of a header, with its real size, and goes on to the next one.
    fn chunk(&mut self, name: ChunkName, size: u32) -> Result<Chunk, String> {
        let start = self.position + CHUNK_HEADER_SIZE;
        let length = match (&self.long_sizes, size) {
            // A RIFF file above 4 gigabytes cannot say how long its audio is. SPROCKETS writes the largest number then, and puts
            // nothing behind the audio.
            (None, SIZE_IS_ELSEWHERE) if &name == b"data" => {
                self.is_audio_to_the_end = true;
                self.file_length - start
            }
            (Some(sizes), SIZE_IS_ELSEWHERE) => sizes.of(&name).ok_or_else(|| format!("the size of the chunk {} is missing in ds64", readable(&name)))?,
            _ => size.into(),
        };
        let end = start.saturating_add(length);
        self.position = end.saturating_add(length % 2);
        Ok(Chunk { name, start, length, is_cut_short: end > self.file_length })
    }

    fn content(&mut self, chunk: &Chunk) -> Result<Vec<u8>, String> {
        let name = readable(&chunk.name);
        if chunk.is_cut_short {
            return Err(format!("the chunk {name} is cut short: it says {} bytes, and the file ends before", chunk.length));
        }
        if chunk.length > MOST_METADATA {
            return Err(format!("the chunk {name} has {} bytes, more than the {MOST_METADATA} that are read", chunk.length));
        }
        let mut bytes = vec![0u8; chunk.length as usize];
        self.file.seek(SeekFrom::Start(chunk.start)).and_then(|_| self.file.read_exact(&mut bytes)).map_err(|error| error.to_string())?;
        Ok(bytes)
    }

    /// Reads the form at the start, and the 64-bit sizes that must follow when it is not RIFF.
    fn read_form(&mut self) -> Result<ChunkName, String> {
        let mut form = [0u8; FORM_SIZE as usize];
        self.file.read_exact(&mut form).map_err(|_| "not a WAVE file".to_string())?;
        let name = [form[0], form[1], form[2], form[3]];
        if ![b"RIFF", b"RF64", b"BW64"].contains(&&name) || &form[8..] != b"WAVE" {
            return Err("not a WAVE file".into());
        }
        self.position = FORM_SIZE;
        if &name != b"RIFF" {
            let (first, size) = self.next_header().map_err(|error| error.to_string())?.filter(|(first, _)| first == b"ds64").ok_or("the first chunk is not ds64")?;
            let start = self.position;
            let chunk = self.chunk(first, size)?;
            self.long_sizes = Some(LongSizes::read(&self.content(&chunk)?)?);
            self.position = start;
        }
        Ok(name)
    }

    /// Reads the headers of all the chunks. Gives where they stop making sense too.
    fn read_chunks(&mut self) -> Result<(Vec<Chunk>, Option<u64>), String> {
        let mut chunks = Vec::new();
        while let Some((name, size)) = self.next_header().map_err(|error| error.to_string())? {
            if chunks.len() == MOST_CHUNKS {
                return Err(format!("more than {MOST_CHUNKS} chunks"));
            }
            chunks.push(self.chunk(name, size)?);
        }
        let is_whole = self.position >= self.file_length;
        Ok((chunks, (!is_whole).then_some(self.position)))
    }
}

/// Gives the name of a chunk as text.
pub(crate) fn readable(name: &ChunkName) -> String {
    String::from_utf8_lossy(name).trim_end().to_string()
}

impl WaveFile {
    /// Reads the headers of the file at `path`. It is opened for reading only, and the audio is not read.
    pub fn open(path: &Path) -> Result<WaveFile, String> {
        WaveFile::open_unnamed(path).map_err(|error| format!("{}: {error}", path.display()))
    }

    fn open_unnamed(path: &Path) -> Result<WaveFile, String> {
        let file = File::open(path).map_err(|error| error.to_string())?;
        let file_length = file.metadata().map_err(|error| error.to_string())?.len();
        let mut reader = ChunkReader { file: BufReader::new(file), file_length, position: 0, long_sizes: None, is_audio_to_the_end: false };
        let form = reader.read_form()?;
        let (chunks, damaged_at) = reader.read_chunks()?;
        let only = |name: &ChunkName| only_chunk(&chunks, name);
        let format = Format::read(reader.content(&only(b"fmt ")?.ok_or("no format chunk")?)?)?;
        let mut audio = only(b"data")?.ok_or("no audio in the file")?;
        let audio_size_is_known = !reader.is_audio_to_the_end;
        if !audio_size_is_known {
            audio.length -= audio.length % u64::from(format.frame_size);
        }
        Ok(WaveFile { path: path.to_path_buf(), form, format, chunks, audio, audio_size_is_known, damaged_at, file_length })
    }

    /// Reads the content of the chunk `name`. None: the file has none. ITU-R BS.2088-2 section 9 allows one of each.
    pub fn content(&self, name: &ChunkName) -> Result<Option<Vec<u8>>, String> {
        let read = || {
            let Some(chunk) = only_chunk(&self.chunks, name)? else { return Ok(None) };
            let file = File::open(&self.path).map_err(|error| error.to_string())?;
            ChunkReader { file: BufReader::new(file), file_length: self.file_length, position: 0, long_sizes: None, is_audio_to_the_end: false }.content(&chunk).map(Some)
        };
        read().map_err(|error: String| format!("{}: {error}", self.path.display()))
    }

    pub fn has_chunk(&self, name: &ChunkName) -> bool {
        self.chunks.iter().any(|chunk| chunk.name == *name)
    }

    /// Reads the document in the `axml` chunk. None: the file has none.
    pub fn document(&self) -> Result<Option<Document>, String> {
        self.content(b"axml")?.map(|bytes| Document::read(&bytes)).transpose().map_err(|error| format!("{}: axml: {error}", self.path.display()))
    }

    /// Reads the `chna` chunk. None: the file has none.
    pub fn channel_allocation(&self) -> Result<Option<ChannelAllocation>, String> {
        self.content(b"chna")?.map(|bytes| ChannelAllocation::read(&bytes)).transpose().map_err(|error| format!("{}: chna: {error}", self.path.display()))
    }
}

/// Gives the chunk `name`, of which there may be only one.
fn only_chunk(chunks: &[Chunk], name: &ChunkName) -> Result<Option<Chunk>, String> {
    let mut found = chunks.iter().filter(|chunk| chunk.name == *name);
    match (found.next(), found.next()) {
        (Some(_), Some(_)) => Err(format!("more than one chunk {}", readable(name))),
        (chunk, _) => Ok(chunk.copied()),
    }
}

/// How the chunks of a new file are laid out, when all their lengths are known before the first byte is written.
#[derive(Debug, PartialEq)]
pub struct FileLayout {
    /// The bytes before the first chunk: the form, and the `ds64` chunk when the file needs it.
    pub start: Vec<u8>,
    /// The name and the size field of each chunk.
    pub headers: Vec<[u8; CHUNK_HEADER_SIZE as usize]>,
    pub file_length: u64,
}

/// Lays out a file of `chunks` (their names and lengths).
///
/// It is a RIFF file while its sizes fit in 32 bits, as section 2.5 asks for. Above that it is BW64: the form and the audio have
/// their size in `ds64`, and so has each other chunk that is too long.
pub fn lay_out(chunks: &[(ChunkName, u64)]) -> FileLayout {
    let content: u64 = chunks.iter().map(|(_, length)| CHUNK_HEADER_SIZE + length + length % 2).sum();
    let is_long = |size: u64| size >= u64::from(SIZE_IS_ELSEWHERE);
    let form_type = b"WAVE";
    let short_size = form_type.len() as u64 + content;
    if !is_long(short_size) {
        let start = [&b"RIFF"[..], &(short_size as u32).to_le_bytes(), form_type].concat();
        let headers = chunks.iter().map(|(name, length)| header(name, *length as u32)).collect();
        return FileLayout { start, headers, file_length: CHUNK_HEADER_SIZE + short_size };
    }
    let rows: Vec<&(ChunkName, u64)> = chunks.iter().filter(|(name, length)| name != b"data" && is_long(*length)).collect();
    let sizes_size = SIZES_SIZE + rows.len() * SIZES_ROW_SIZE;
    let form_size = short_size + CHUNK_HEADER_SIZE + sizes_size as u64;
    let audio_size = chunks.iter().find(|(name, _)| name == b"data").map_or(0, |(_, length)| *length);
    let mut start = [&b"BW64"[..], &SIZE_IS_ELSEWHERE.to_le_bytes(), form_type, &header(b"ds64", sizes_size as u32)].concat();
    start.extend(form_size.to_le_bytes());
    start.extend(audio_size.to_le_bytes());
    // The two dummy numbers of section 4.2.
    start.extend(0u64.to_le_bytes());
    start.extend((rows.len() as u32).to_le_bytes());
    for (name, length) in rows {
        start.extend(name);
        start.extend(length.to_le_bytes());
    }
    let headers = chunks.iter().map(|(name, length)| header(name, if name == b"data" || is_long(*length) { SIZE_IS_ELSEWHERE } else { *length as u32 })).collect();
    FileLayout { start, headers, file_length: CHUNK_HEADER_SIZE + form_size }
}

fn header(name: &ChunkName, size: u32) -> [u8; CHUNK_HEADER_SIZE as usize] {
    let mut bytes = [0u8; CHUNK_HEADER_SIZE as usize];
    bytes[..4].copy_from_slice(name);
    bytes[4..].copy_from_slice(&size.to_le_bytes());
    bytes
}

#[cfg(test)]
#[path = "container_tests.rs"]
pub(crate) mod tests;
