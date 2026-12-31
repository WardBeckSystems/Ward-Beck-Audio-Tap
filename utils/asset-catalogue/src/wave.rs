// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The WAVE files: what a file says of its identity, and a new file with the same chunks and other metadata.
//!
//! The metadata goes into the chunk `axml`, which EBU (European Broadcasting Union) Tech 3285 supplement 5 has for XML
//! (Extensible Markup Language) such as EBUCore. No other chunk changes: not the audio, not bext, not iXML.
//!
//! Nothing here writes to a file that exists. `write_with` makes a new one, and write_back.rs puts it in the place of an
//! export.

use crate::ebucore::{parse, WRITER};
use crate::entry::FileFacts;
use crate::error::{refused, Error, Result};
use crate::markers;
use crate::xml::{children_named, is_ebucore, text_of};
use sha2::{Digest, Sha256};
use std::fs::File;
use std::io::{BufReader, BufWriter, Read, Seek, SeekFrom, Write};
use std::path::Path;
use uuid::Uuid;

/// The longest chunk of metadata that is read. Why: a damaged size must not fill the memory.
const LONGEST_METADATA: u64 = 16 << 20;
/// The most chunks of a file. Why: a file of zeros would give a chunk for every eight of them.
const MOST_CHUNKS: usize = 1000;
/// The most metadata of one file that is read. Why: a file can have the longest chunk hundreds of times.
const MOST_METADATA: u64 = 4 * LONGEST_METADATA;
/// The chunks that are read, and not only passed.
const READ_CHUNKS: [&[u8; 4]; 7] = [b"iXML", b"axml", b"fmt ", b"ds64", b"bext", b"cue ", b"LIST"];
/// Why the chunks of a file with sizes of 64 bits are not copied.
const ABOVE_4_GIGABYTES: &str = "it is made for more than 4 gigabytes (RF64 or BW64), and nothing is written into such a file";
/// The size in a 32-bit field that says: the size is in the chunk `ds64`.
const SIZE_IS_ELSEWHERE: u64 = u32::MAX as u64;
/// Why the chunks of a FLAC (Free Lossless Audio Codec) file are not copied: it has none.
const IS_FLAC: &str = "it is a FLAC file";
/// The size of one read of audio.
const READ_SIZE: usize = 1 << 20;

/// One chunk: its four letters, where its content starts, and how long that is.
#[derive(Debug, Clone, PartialEq)]
struct Chunk {
    name: [u8; 4],
    start: u64,
    length: u64,
    /// True: this program wrote the markers in it.
    is_our_markers: bool,
}

/// What a WAVE file says of itself.
#[derive(Debug, Default)]
pub(crate) struct WaveFile {
    pub uuid: Option<String>,
    /// The checksum of the audio, as the recorder stored it when it closed the file.
    pub audio_sha256: Option<String>,
    /// The asset that this file was made from.
    pub source: Option<String>,
    /// How this file was made from its source: `make` is `export`, `repair` or `flac`. Null: the file does not say it.
    pub recipe: serde_json::Value,
    /// When the recorder started the take, with the zone of its clock, as the file says it. It is checked where it is used.
    capture_start: Option<String>,
    /// Our markers of the notes, as they are in the file: the chunk `cue ` and the list `adtl` (markers.rs).
    markers: Vec<u8>,
    /// The text of the chunk `axml`.
    axml: Option<String>,
    /// The content of the chunks `fmt ` and `bext`.
    format: Vec<u8>,
    broadcast: Vec<u8>,
    /// The bytes of the whole file.
    length: u64,
    chunks: Vec<Chunk>,
    /// The file is RF64 or BW64: its sizes have 64 bits.
    is_long: bool,
    /// Why the chunks cannot be copied one by one: a size is wrong. None: they can.
    pub(crate) fault: Option<String>,
}

/// Gives a failure of the disk with the path.
pub(crate) fn disk_error(path: &Path, error: &std::io::Error) -> Error {
    Error::Storage(format!("{}: {error}", path.display()))
}

/// Reads a chunk of metadata.
fn metadata_bytes(file: &mut impl Read, length: u64) -> std::io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    file.take(length.min(LONGEST_METADATA)).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Reads a chunk of metadata as text.
fn metadata_text(file: &mut impl Read, length: u64) -> std::io::Result<String> {
    // Some programs fill the chunk with zeros.
    Ok(String::from_utf8_lossy(&metadata_bytes(file, length)?).trim_end_matches(['\0', ' ']).to_string())
}

/// Gives the UUID (Universally Unique Identifier) in `text`. None: it has another form.
fn uuid_in(text: String) -> Option<String> {
    Uuid::parse_str(&text).ok().filter(|uuid| !uuid.is_nil()).map(|uuid| uuid.to_string())
}

/// Gives the checksum in `text`. None: it has another form.
fn checksum_in(text: String) -> Option<String> {
    Some(text.to_ascii_lowercase()).filter(|text| text.len() == 64 && text.bytes().all(|byte| byte.is_ascii_hexdigit()))
}

/// Gives the length of the audio of a file whose sizes have 64 bits, and what is wrong with it. `said` is the size in the chunk
/// `ds64`, and `left` is what the file has.
fn long_audio(said: Option<u64>, left: u64) -> (u64, Option<String>) {
    match said {
        Some(size) if size <= left => (size, None),
        Some(size) => (left, Some(format!("its chunk ds64 says {size} bytes of audio, and the file has {left}"))),
        None => (left, Some("the size of its audio is missing: it has no whole chunk ds64 before the audio".into())),
    }
}

/// Gives the recipe in `text`. None: it has another form.
fn recipe_in(text: String) -> Option<serde_json::Value> {
    serde_json::from_str(&text).ok()
}

impl WaveFile {
    /// Reads the headers and the metadata of the file at `path`, not its audio.
    pub fn read(path: &Path) -> Result<WaveFile> {
        let fail = |error: std::io::Error| disk_error(path, &error);
        let file = File::open(path).map_err(fail)?;
        let file_length = file.metadata().map_err(fail)?.len();
        let mut file = BufReader::new(file);
        let mut form = [0u8; 12];
        let is_read = file.read_exact(&mut form).is_ok();
        if is_read && &form[..4] == b"fLaC" {
            return WaveFile::read_flac(path, file_length);
        }
        let is_long = [b"RF64", b"BW64"].iter().any(|long| form[..4] == long[..]);
        if !is_read || !(is_long || &form[..4] == b"RIFF") || &form[8..] != b"WAVE" {
            return refused(format!("{}: not a WAVE file", path.display()));
        }
        let mut wave = WaveFile { length: file_length, is_long, ..WaveFile::default() };
        let (mut position, mut metadata) = (12, 0);
        let (mut ixml, mut long_size) = (None, None);
        while position < file_length {
            let mut header = [0u8; 8];
            if file.read_exact(&mut header).is_err() {
                wave.fault = Some("there are loose bytes at its end".into());
                break;
            }
            let mut chunk = Chunk { name: [header[0], header[1], header[2], header[3]], start: position + 8, length: u64::from(u32::from_le_bytes([header[4], header[5], header[6], header[7]])), is_our_markers: false };
            if !chunk.name.iter().all(|letter| (b' '..=b'~').contains(letter)) || wave.chunks.len() == MOST_CHUNKS {
                wave.fault = Some("there is something other than a chunk in it".into());
                break;
            }
            if READ_CHUNKS.contains(&&chunk.name) {
                metadata += chunk.length.min(LONGEST_METADATA);
            }
            if metadata > MOST_METADATA {
                wave.fault = Some("there is more metadata in it than is read".into());
                break;
            }
            match &chunk.name {
                b"iXML" if ixml.is_none() => ixml = Some(metadata_text(&mut file, chunk.length).map_err(fail)?),
                b"axml" => wave.axml = Some(metadata_text(&mut file, chunk.length).map_err(fail)?),
                b"fmt " => wave.format = metadata_bytes(&mut file, chunk.length).map_err(fail)?,
                b"ds64" if is_long => long_size = metadata_bytes(&mut file, chunk.length.min(16)).map_err(fail)?.get(8..16).and_then(|bytes| bytes.try_into().ok()).map(u64::from_le_bytes),
                b"data" if is_long && chunk.length == SIZE_IS_ELSEWHERE => (chunk.length, wave.fault) = long_audio(long_size, file_length.saturating_sub(chunk.start)),
                b"bext" => wave.broadcast = metadata_bytes(&mut file, chunk.length).map_err(fail)?,
                b"cue " | b"LIST" => {
                    let content = metadata_bytes(&mut file, chunk.length).map_err(fail)?;
                    chunk.is_our_markers = markers::are_ours(&chunk.name, &content);
                    if chunk.is_our_markers {
                        markers::push_chunk(&mut wave.markers, &chunk.name, &content);
                    }
                }
                _ => {}
            }
            position = chunk.start + chunk.length + chunk.length % 2;
            let end = chunk.start + chunk.length;
            wave.chunks.push(chunk);
            if end > file_length {
                wave.fault = Some("the size of a chunk goes past its end (a file above 4 gigabytes, or a damaged one)".into());
                break;
            }
            file.seek(SeekFrom::Start(position)).map_err(fail)?;
        }
        wave.read_identity(&ixml.unwrap_or_default());
        Ok(wave)
    }

    /// Reads the comments of a FLAC (Free Lossless Audio Codec) copy, which SPROCKETS writes with the names of the iXML elements.
    /// Nothing is ever written to it, and its technical format is not read here.
    fn read_flac(path: &Path, length: u64) -> Result<WaveFile> {
        let comments = wbs_asset_address::flac_comments(path).map_err(Error::Refused)?;
        let comment = |wanted: &str| comments.iter().find(|(name, _)| name.eq_ignore_ascii_case(wanted)).map(|(_, text)| text.trim().to_string());
        Ok(WaveFile {
            uuid: comment("FILE_UID").and_then(uuid_in),
            source: comment("PARENT_UID").and_then(uuid_in),
            audio_sha256: comment("AUDIO_SHA256").and_then(checksum_in),
            recipe: comment("RECIPE").and_then(recipe_in).unwrap_or_default(),
            length,
            fault: Some(IS_FLAC.into()),
            ..WaveFile::default()
        })
    }

    /// Takes the identity from the iXML. What is not there, or not in the right form, is absent.
    fn read_identity(&mut self, ixml: &str) {
        let Ok(document) = parse(ixml) else { return };
        let root = document.root_element();
        let inside = |object: &'static str, name: &'static str| children_named(root, object).flat_map(|object| children_named(object, name)).find_map(text_of);
        self.uuid = children_named(root, "FILE_UID").find_map(text_of).and_then(uuid_in);
        self.source = inside("HISTORY", "PARENT_UID").and_then(uuid_in);
        self.audio_sha256 = inside("WARD_BECK", "AUDIO_SHA256").and_then(checksum_in);
        self.recipe = inside("WARD_BECK", "RECIPE").and_then(recipe_in).unwrap_or_default();
        self.capture_start = inside("WARD_BECK", "CAPTURE_START");
    }

    /// Tells whether the file says that it is an export: it names its source, and its recipe is an export. A capture and a
    /// repaired copy are not.
    pub fn is_export(&self) -> bool {
        self.source.is_some() && self.recipe["make"] == "export"
    }

    /// Gives what the headers say, for the data types.
    pub fn facts<'file>(&'file self, asset: &'file str) -> FileFacts<'file> {
        let audio = self.chunks.iter().find(|chunk| &chunk.name == b"data").filter(|_| self.fault.is_none());
        let file_length = (!self.is_export()).then_some(self.length);
        FileFacts { asset, format: &self.format, broadcast: &self.broadcast, audio_length: audio.map(|chunk| chunk.length), file_length, capture_start: self.capture_start.as_deref() }
    }

    /// Gives where the audio starts and how many bytes it has, also in a file above 4 gigabytes. None: there is none to be found.
    pub fn audio_place(&self) -> Option<(u64, u64)> {
        self.chunks.iter().find(|chunk| &chunk.name == b"data").map(|chunk| (chunk.start, chunk.length))
    }

    pub fn is_flac(&self) -> bool {
        self.fault.as_deref() == Some(IS_FLAC)
    }

    /// Tells whether the file has exactly this document and these markers.
    pub fn has(&self, document: &str, markers: &[u8]) -> bool {
        self.axml.as_deref().map(str::trim_end) == Some(document.trim_end()) && self.markers == markers
    }

    /// Checks that no other program has markers in the file. Why: a file has one chunk `cue `, and theirs must not be lost.
    pub fn check_markers_are_ours(&self) -> Result<()> {
        let is_theirs = |chunk: &Chunk| &chunk.name == b"cue " && !chunk.is_our_markers;
        if self.chunks.iter().any(is_theirs) { refused("the file has markers of another program in its chunk cue, which are kept") } else { Ok(()) }
    }

    /// Gives the sample rate in the header. None: the header does not say it.
    pub fn sample_rate(&self) -> Option<u32> {
        self.format.get(4..8).and_then(|bytes| bytes.try_into().ok()).map(u32::from_le_bytes).filter(|rate| *rate > 0)
    }

    /// Checks that the chunk `axml` is absent or was written by this program. Why: another program can keep its audio
    /// definition model there, and that must not be lost.
    pub fn check_document_is_ours(&self) -> Result<()> {
        let Some(text) = &self.axml else { return Ok(()) };
        let ours = parse(text).is_ok_and(|document| is_ebucore(document.root_element(), "ebuCoreMain") && document.root_element().attribute("writingLibraryName") == Some(WRITER));
        if ours { Ok(()) } else { refused("the file has metadata of another program in its chunk axml, which is kept") }
    }

    /// Writes a new file at `target`: every chunk of the file at `path` as it is, then `markers` (whole chunks, in the place of our
    /// old ones), and `document` as the last chunk. Then it reads the new file back and checks that its audio has the stored checksum.
    pub fn write_with(&self, path: &Path, target: &Path, document: &str, markers: &[u8]) -> Result<()> {
        if let Some(fault) = self.is_long.then_some(ABOVE_4_GIGABYTES).or(self.fault.as_deref()) {
            return refused(format!("the file cannot be copied: {fault}"));
        }
        let Some(checksum) = &self.audio_sha256 else { return refused("the file has no checksum of its audio: it is not finished") };
        let kept: Vec<&Chunk> = self.chunks.iter().filter(|chunk| &chunk.name != b"axml" && !chunk.is_our_markers).collect();
        let size = 4 + kept.iter().map(|chunk| 8 + chunk.length + chunk.length % 2).sum::<u64>() + markers.len() as u64 + 8 + document.len() as u64 + document.len() as u64 % 2;
        let Ok(size) = u32::try_from(size) else { return refused("the file would be above 4 gigabytes, which a WAVE file cannot be") };
        self.copy(path, target, &kept, size, markers, document).map_err(|error| disk_error(target, &error))?;
        let now = WaveFile::read(target)?.audio_checksum(target)?;
        if now == *checksum { Ok(()) } else { refused("the audio does not have its checksum: it has changed since the export was made") }
    }

    fn copy(&self, path: &Path, target: &Path, kept: &[&Chunk], size: u32, markers: &[u8], document: &str) -> std::io::Result<()> {
        let mut source = File::open(path)?;
        let mut out = BufWriter::with_capacity(READ_SIZE, File::create_new(target)?);
        out.write_all(b"RIFF")?;
        out.write_all(&size.to_le_bytes())?;
        out.write_all(b"WAVE")?;
        for chunk in kept {
            out.write_all(&chunk.name)?;
            out.write_all(&(chunk.length as u32).to_le_bytes())?;
            source.seek(SeekFrom::Start(chunk.start))?;
            if std::io::copy(&mut (&source).take(chunk.length), &mut out)? != chunk.length {
                return Err(std::io::ErrorKind::UnexpectedEof.into());
            }
            out.write_all(&[0][..(chunk.length % 2) as usize])?;
        }
        out.write_all(markers)?;
        out.write_all(b"axml")?;
        out.write_all(&(document.len() as u32).to_le_bytes())?;
        out.write_all(document.as_bytes())?;
        out.write_all(&[0][..document.len() % 2])?;
        // On the disk before it takes the place of the old one: a power failure must not leave half a file.
        out.into_inner().map_err(std::io::IntoInnerError::into_error)?.sync_all()
    }

    /// Reads all the audio of the file at `path` and gives its SHA-256 (Secure Hash Algorithm, 256 bits).
    pub fn audio_checksum(&self, path: &Path) -> Result<String> {
        let Some(chunk) = self.chunks.iter().find(|chunk| &chunk.name == b"data") else { return refused(format!("{}: no audio in the file", path.display())) };
        let fail = |error: std::io::Error| disk_error(path, &error);
        let mut file = File::open(path).map_err(fail)?;
        file.seek(SeekFrom::Start(chunk.start)).map_err(fail)?;
        let (mut audio, mut checksum, mut bytes) = (file.take(chunk.length), Sha256::new(), vec![0u8; READ_SIZE]);
        loop {
            match audio.read(&mut bytes).map_err(fail)? {
                0 => return Ok(checksum.finalize().iter().map(|byte| format!("{byte:02x}")).collect()),
                count => checksum.update(&bytes[..count]),
            }
        }
    }
}
