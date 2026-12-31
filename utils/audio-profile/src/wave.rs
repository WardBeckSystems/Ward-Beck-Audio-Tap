// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Reads a WAVE file from the start to the end: RIFF (Resource Interchange File Format), and RF64 / BW64 for files over
//! 4 gigabytes. The checksum of the audio is made in the same pass.
//!
//! The extent of the audio is found by the same rule as the identity of a SPROCKETS recording
//! (WardBeckSystems/WBSps.ca-Site-building-tools#139), so both give the same checksum. One damaged file is an exception: an
//! RF64 or BW64 file whose `ds64` chunk says less audio than there is. It is measured to the end, and that is told.

use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::Path;

/// The size of one read from the disk.
const READ_SIZE: usize = 1 << 20;
/// The most channels and the range of sample rates that a file may name. Why: a damaged header must not fill the memory.
const MOST_CHANNELS: u16 = 1024;
const RATES: std::ops::RangeInclusive<u32> = 8_000..=768_000;
/// Chunks that programs put after the audio. Why: one of them ends the audio also when the file was cut short inside it.
const CHUNKS_AFTER_AUDIO: [&[u8; 4]; 13] = [b"LIST", b"iXML", b"bext", b"axml", b"chna", b"cue ", b"smpl", b"inst", b"id3 ", b"ID3 ", b"JUNK", b"PAD ", b"FLLR"];
/// The format codes of the format chunk.
const CODE_INTEGER: u16 = 1;
const CODE_FLOAT: u16 = 3;
const CODE_EXTENSIBLE: u16 = 0xFFFE;

/// How one sample is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SampleFormat {
    Unsigned8,
    Integer16,
    Integer24,
    Integer32,
    Float32,
    Float64,
}

impl SampleFormat {
    fn of(code: u16, bits: u16) -> Result<SampleFormat, String> {
        match (code, bits) {
            (CODE_INTEGER, 8) => Ok(SampleFormat::Unsigned8),
            (CODE_INTEGER, 16) => Ok(SampleFormat::Integer16),
            (CODE_INTEGER, 24) => Ok(SampleFormat::Integer24),
            (CODE_INTEGER, 32) => Ok(SampleFormat::Integer32),
            (CODE_FLOAT, 32) => Ok(SampleFormat::Float32),
            (CODE_FLOAT, 64) => Ok(SampleFormat::Float64),
            _ => Err(format!("WAVE format {code} with {bits} bits is not supported")),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            SampleFormat::Unsigned8 => "integer 8",
            SampleFormat::Integer16 => "integer 16",
            SampleFormat::Integer24 => "integer 24",
            SampleFormat::Integer32 => "integer 32",
            SampleFormat::Float32 => "float 32",
            SampleFormat::Float64 => "float 64",
        }
    }

    fn size(self) -> usize {
        match self {
            SampleFormat::Unsigned8 => 1,
            SampleFormat::Integer16 => 2,
            SampleFormat::Integer24 => 3,
            SampleFormat::Integer32 | SampleFormat::Float32 => 4,
            SampleFormat::Float64 => 8,
        }
    }

    /// Splits interleaved `bytes` into one list of samples for each channel; full scale is 1.
    fn split(self, bytes: &[u8], channels: &mut [Vec<f64>]) {
        match self {
            SampleFormat::Unsigned8 => split_with::<1>(bytes, channels, |raw| (f64::from(raw[0]) - 128.0) / 128.0),
            SampleFormat::Integer16 => split_with::<2>(bytes, channels, |raw| f64::from(i16::from_le_bytes(raw)) / 32_768.0),
            SampleFormat::Integer24 => split_with::<3>(bytes, channels, |raw| f64::from(i32::from_le_bytes([0, raw[0], raw[1], raw[2]])) / 2_147_483_648.0),
            SampleFormat::Integer32 => split_with::<4>(bytes, channels, |raw| f64::from(i32::from_le_bytes(raw)) / 2_147_483_648.0),
            SampleFormat::Float32 => split_with::<4>(bytes, channels, |raw| f64::from(f32::from_le_bytes(raw))),
            SampleFormat::Float64 => split_with::<8>(bytes, channels, f64::from_le_bytes),
        }
    }
}

/// Splits interleaved samples of `SIZE` bytes, each made a number by `convert`.
fn split_with<const SIZE: usize>(bytes: &[u8], channels: &mut [Vec<f64>], convert: impl Fn([u8; SIZE]) -> f64) {
    let (samples, _) = bytes.as_chunks::<SIZE>();
    let channel_count = channels.len();
    for (channel_index, channel) in channels.iter_mut().enumerate() {
        channel.clear();
        channel.extend(samples.iter().skip(channel_index).step_by(channel_count).map(|raw| convert(*raw)));
    }
}

/// What the format chunk says.
#[derive(Clone, Copy, Debug)]
pub struct Format {
    pub channel_count: usize,
    pub rate: u32,
    pub sample_format: SampleFormat,
    /// The loudspeaker of each channel. None: the file does not say.
    pub speaker_mask: Option<u32>,
}

impl Format {
    fn parse(bytes: &[u8]) -> Result<Format, String> {
        let word = |at: usize| bytes.get(at..at + 2).map(|pair| u16::from_le_bytes([pair[0], pair[1]]));
        let double_word = |at: usize| Some(u32::from(word(at)?) | u32::from(word(at + 2)?) << 16);
        let short = || "the format chunk is too short".to_string();
        let (code, channel_count, rate, bits) = (word(0).ok_or_else(short)?, word(2).ok_or_else(short)?, double_word(4).ok_or_else(short)?, word(14).ok_or_else(short)?);
        let extensible = code == CODE_EXTENSIBLE;
        let code = if extensible { word(24).ok_or_else(short)? } else { code };
        if channel_count == 0 || channel_count > MOST_CHANNELS {
            return Err(format!("{channel_count} channels"));
        }
        if !RATES.contains(&rate) {
            return Err(format!("a sample rate of {rate} hertz"));
        }
        let speaker_mask = if extensible { double_word(20).filter(|mask| *mask != 0) } else { None };
        Ok(Format { channel_count: usize::from(channel_count), rate, sample_format: SampleFormat::of(code, bits)?, speaker_mask })
    }

    fn frame_size(&self) -> usize {
        self.channel_count * self.sample_format.size()
    }
}

/// An open WAVE file, at the start of its audio.
pub struct WaveReader {
    file: BufReader<File>,
    pub format: Format,
    /// RIFF, RF64 or BW64.
    pub container: String,
    /// What is wrong with the headers. Empty: nothing.
    pub damage: Vec<String>,
    bytes_left: u64,
    checksum: Sha256,
    bytes: Vec<u8>,
}

/// The chunks before the audio.
struct Chunks {
    format: Format,
    audio_start: u64,
    /// The size that the header says. None: it says that the size is not known.
    declared: Option<u64>,
    /// True: the size of the audio has to be in the `ds64` chunk.
    is_size_in_long_chunk: bool,
}

/// Reads the four letters and the size of the next chunk. None at the end, or where no chunk starts.
fn chunk_header(file: &mut impl Read) -> Option<([u8; 4], u32)> {
    let mut bytes = [0u8; 8];
    file.read_exact(&mut bytes).ok()?;
    let name = [bytes[0], bytes[1], bytes[2], bytes[3]];
    let size = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    name.iter().all(|letter| (b' '..=b'~').contains(letter)).then_some((name, size))
}

/// Reads at most `most` bytes of a chunk of `size` bytes.
fn chunk_bytes(file: &mut impl Read, size: u32, most: u64) -> Result<Vec<u8>, String> {
    let mut bytes = Vec::new();
    file.take(u64::from(size).min(most)).read_to_end(&mut bytes).map_err(|error| error.to_string())?;
    Ok(bytes)
}

/// The most chunks before the audio. Why: each one reads the file anew, and a file of nothing but empty chunks takes hours.
const MOST_CHUNKS: usize = 1024;

/// Reads the chunks up to the audio.
fn read_chunks(file: &mut BufReader<File>) -> Result<Chunks, String> {
    let (mut position, mut format, mut long_size, mut count) = (12u64, None, None, 0);
    while let Some((name, size)) = chunk_header(file) {
        count += 1;
        if count > MOST_CHUNKS {
            return Err("too many chunks for a recording".into());
        }
        let start = position + 8;
        match &name {
            b"ds64" => {
                let bytes = chunk_bytes(file, size, 28)?;
                long_size = bytes.get(8..16).and_then(|part| part.try_into().ok()).map(u64::from_le_bytes);
            }
            b"fmt " => format = Some(Format::parse(&chunk_bytes(file, size, 40)?)?),
            b"data" => {
                let declared = if size == u32::MAX { long_size } else { Some(u64::from(size)) };
                return Ok(Chunks { format: format.ok_or("no format before the audio")?, audio_start: start, declared, is_size_in_long_chunk: size == u32::MAX });
            }
            _ => {}
        }
        position = start + u64::from(size) + u64::from(size % 2);
        file.seek(SeekFrom::Start(position)).map_err(|error| error.to_string())?;
    }
    Err("no audio in the file".into())
}

/// Gives the length of the audio in bytes, and what is wrong with it. `present`: the bytes from its start to the end of
/// the file.
///
/// Why: a header can say more than the file has (cut short), or that it does not know. Then the audio goes to the end of
/// the file, in whole frames.
fn audio_length(declared: Option<u64>, present: u64, frame_size: u64) -> (u64, Option<String>) {
    let whole_frames = present - present % frame_size;
    match declared {
        None => (whole_frames, None),
        Some(size) if size > present => (whole_frames, Some(format!("cut short: the header says {size} bytes of audio, the file has {present}"))),
        Some(0) if present >= frame_size => (0, Some(format!("the header says no audio, but {present} bytes follow: the file was not closed"))),
        Some(size) if size % frame_size != 0 => (size, Some(format!("the audio ends inside a frame ({size} bytes, {frame_size} in a frame)"))),
        Some(size) => (size, None),
    }
}

/// Tells if chunks go on from `position` to the end of the file, and not audio.
fn is_end_of_audio(file: &mut (impl Read + Seek), mut position: u64, file_length: u64) -> std::io::Result<bool> {
    let mut is_after_a_chunk = false;
    while position + 8 <= file_length {
        file.seek(SeekFrom::Start(position))?;
        let Some((name, size)) = chunk_header(file) else { return Ok(false) };
        let end = position + 8 + u64::from(size);
        if end > file_length {
            return Ok(is_after_a_chunk || CHUNKS_AFTER_AUDIO.contains(&&name));
        }
        is_after_a_chunk = true;
        position = end + u64::from(size % 2);
    }
    // One byte can be a filler. More bytes, too few for a chunk, are the last frames.
    Ok(is_after_a_chunk || file_length.saturating_sub(position) <= 1)
}

/// Checks the size of the audio in the `ds64` chunk of an RF64 or BW64 file. Gives what is wrong with it: then the audio goes
/// to the end of the file. A size that is too large is found by `audio_length`.
fn long_size_fault(file: &mut (impl Read + Seek), chunks: &Chunks, file_length: u64) -> std::io::Result<Option<String>> {
    if !chunks.is_size_in_long_chunk {
        return Ok(None);
    }
    let Some(size) = chunks.declared else { return Ok(Some("the ds64 chunk does not say the size of the audio".into())) };
    let present = file_length.saturating_sub(chunks.audio_start);
    if size > present || is_end_of_audio(file, chunks.audio_start + size + size % 2, file_length)? {
        return Ok(None);
    }
    Ok(Some(format!("the ds64 chunk says too little: {size} bytes of audio, and audio goes on after them to {present}")))
}

impl WaveReader {
    /// Opens the file at `path` for reading only.
    pub fn open(path: &Path) -> Result<WaveReader, String> {
        let file = File::open(path).map_err(|error| error.to_string())?;
        let file_length = file.metadata().map_err(|error| error.to_string())?.len();
        let mut file = BufReader::with_capacity(READ_SIZE, file);
        let mut form = [0u8; 12];
        file.read_exact(&mut form).map_err(|_| "not a WAVE file")?;
        if ![b"RIFF", b"RF64", b"BW64"].iter().any(|name| form.starts_with(*name)) || &form[8..] != b"WAVE" {
            return Err("not a WAVE file".into());
        }
        let chunks = read_chunks(&mut file)?;
        // A RIFF file with no size is a recording of SPROCKETS from before RF64: nothing is wrong with it.
        let long_fault = if form.starts_with(b"RIFF") { None } else { long_size_fault(&mut file, &chunks, file_length).map_err(|error| error.to_string())? };
        let Chunks { format, audio_start, declared, .. } = chunks;
        let declared = declared.filter(|_| long_fault.is_none());
        let (bytes_left, damage) = audio_length(declared, file_length.saturating_sub(audio_start), format.frame_size() as u64);
        file.seek(SeekFrom::Start(audio_start)).map_err(|error| error.to_string())?;
        let container = String::from_utf8_lossy(&form[..4]).into_owned();
        Ok(WaveReader { file, format, container, damage: long_fault.into_iter().chain(damage).collect(), bytes_left, checksum: Sha256::new(), bytes: Vec::new() })
    }

    /// Reads at most `frame_count` frames into one list for each channel, and gives the number of frames. 0: the end.
    pub fn read(&mut self, frame_count: usize, channels: &mut [Vec<f64>]) -> Result<usize, String> {
        let frame_size = self.format.frame_size();
        let wanted = (frame_count * frame_size).min(self.bytes_left as usize);
        self.bytes.resize(wanted, 0);
        self.file.read_exact(&mut self.bytes).map_err(|error| format!("the file could not be read to its end: {error}"))?;
        self.bytes_left -= wanted as u64;
        self.checksum.update(&self.bytes);
        let whole = wanted - wanted % frame_size;
        self.format.sample_format.split(&self.bytes[..whole], channels);
        Ok(whole / frame_size)
    }

    /// Gives the SHA-256 (Secure Hash Algorithm, 256 bits) of the audio, in small hexadecimal letters.
    pub fn checksum(self) -> String {
        self.checksum.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_length_of_the_audio_follows_the_header_or_the_file() {
        assert_eq!(audio_length(Some(600), 601, 6), (600, None), "a padding byte is no audio");
        assert_eq!(audio_length(None, 605, 6), (600, None));
        let (length, damage) = audio_length(Some(6_000), 605, 6);
        assert!(length == 600 && damage.unwrap().starts_with("cut short"));
        assert!(audio_length(Some(0), 60, 6).1.unwrap().contains("not closed"));
        assert_eq!(audio_length(Some(0), 0, 6), (0, None));
        assert!(audio_length(Some(601), 601, 6).1.unwrap().contains("inside a frame"));
    }

    #[test]
    fn a_file_of_nothing_but_chunks_is_refused() {
        let path = std::env::temp_dir().join(format!("wbs-audio-profile-chunks-{}.wav", std::process::id()));
        let open = |count: usize| {
            let format = b"fmt \x10\0\0\0\x01\0\x01\0\x80\xbb\0\0\0\x77\x01\0\x02\0\x10\0";
            std::fs::write(&path, [&b"RIFF\0\0\0\0WAVE"[..], format, &b"JUNK\0\0\0\0".repeat(count), b"data\0\0\0\0"].concat()).unwrap();
            WaveReader::open(&path).map(|_| ())
        };
        assert_eq!((open(1000), open(1024)), (Ok(()), Err("too many chunks for a recording".into())));
        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn each_sample_format_reaches_full_scale() {
        let mut channels = vec![Vec::new()];
        for (format, bytes, expected) in [
            (SampleFormat::Unsigned8, vec![0u8], -1.0),
            (SampleFormat::Integer16, vec![0, 0x80], -1.0),
            (SampleFormat::Integer24, vec![0, 0, 0x40], 0.5),
            (SampleFormat::Integer32, vec![0, 0, 0, 0x80], -1.0),
            (SampleFormat::Float32, 0.25f32.to_le_bytes().to_vec(), 0.25),
            (SampleFormat::Float64, (-2.0f64).to_le_bytes().to_vec(), -2.0),
        ] {
            format.split(&bytes, &mut channels);
            assert_eq!(channels[0], [expected], "{format:?}");
        }
    }
}
