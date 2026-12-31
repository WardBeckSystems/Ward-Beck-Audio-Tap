// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The Audio Definition Model is added to a recording by making a new linked file. The source is only read.
//!
//! This follows the write-once rule of WardBeckSystems/WBSps.ca-Site-building-tools#138, as `derive.rs` of SPROCKETS (M411) does:
//! - the new file stands beside its source as `<name> adm.wav`, with a number when that name is taken; a file that exists is
//!   never opened for writing;
//! - it has a UUID (Universally Unique Identifier) of its own and names its source, in the iXML chunk (recording_identity.rs);
//! - a source that is not finished, or whose audio no longer has its checksum, is refused: else the link would lie;
//! - every sample and every other chunk of the source is copied as it is. What changes: the identity in iXML, an extended
//!   format chunk becomes the plain one of the same audio, and the empty places `JUNK` and `ds64` are laid out again;
//! - when all is written, the file is read again, goes to the disk and becomes read-only. When something fails, the new file is
//!   removed, and only that file.
//!
//! docs/METADATA-IN-FILES.md has the rules for metadata in files, and a table of what each export carries.
//!
//! This reads and writes all of the audio, so call it from the thread of a request or a thread of its own, never from the audio
//! thread. It holds no lock and changes nothing outside the new file.

use crate::channel_allocation::ChannelAllocation;
use crate::check::check_strictly;
use crate::container::{lay_out, Chunk, ChunkName, WaveFile};
use crate::declaration::{AudioFacts, Declaration};
use crate::document::{AudioFormatExtended, Document};
use crate::recording_identity::{Link, RecordingIdentity, StoredChecksum};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::fs::{File, Metadata};
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;
use uuid::Uuid;

/// The most names that are tried for a new file when its name is taken.
const MOST_NAMES: usize = 1000;
/// The size of one read of audio.
const READ_SIZE: usize = 1 << 20;
/// A file with no checksum that changed in this time is still being written, on this machine or on another one.
const STILL_WRITTEN: Duration = Duration::from_secs(10);
/// The chunks that are laid out again and not copied: the empty place, and the 64-bit sizes.
const LAID_OUT_AGAIN: [&ChunkName; 2] = [b"JUNK", b"ds64"];
const MODEL_CHUNKS: [&ChunkName; 2] = [b"axml", b"chna"];

/// What to do when the source has a model already.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExistingModel {
    Refuse,
    /// The new file gets the new model in the place of the old one. Other metadata in the same chunk stays.
    Replace,
}

/// A new file that was made from a recording.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct LinkedFile {
    pub path: PathBuf,
    #[serde(rename = "uuid")]
    pub identifier: String,
    /// The identifier of the source, as the source has it. None: it has none.
    #[serde(rename = "source_uuid")]
    pub source_identifier: Option<String>,
    /// SHA-256 (Secure Hash Algorithm, 256 bits) of the audio. It is that of the source too.
    pub audio_sha256: String,
    /// What was done to the source, as it is in the file.
    pub recipe: serde_json::Value,
    /// Why the finished file is not read-only. None: it is.
    pub not_read_only: Option<String>,
    /// The tracks that nobody declared. They are in the audio and not in the model.
    pub undeclared_tracks: Vec<u16>,
}

/// The content of a chunk of the new file.
enum Content {
    Bytes(Vec<u8>),
    /// The same bytes as this chunk of the source.
    Copy(Chunk),
}

impl Content {
    fn length(&self) -> u64 {
        match self {
            Content::Bytes(bytes) => bytes.len() as u64,
            Content::Copy(chunk) => chunk.length,
        }
    }
}

/// Adds the model that `declaration` describes to a copy of the recording at `source`. This is the function for SPROCKETS.
///
/// A source that has a model already is refused.
pub fn add_to_recording(source: &Path, declaration: &Declaration) -> Result<LinkedFile, String> {
    let format = WaveFile::open(source)?.format;
    let facts = AudioFacts { channel_count: format.channel_count, sample_rate: format.sample_rate, bit_depth: format.bit_depth };
    let (model, allocation) = declaration.build(facts)?;
    let recipe = serde_json::json!({"make": "adm", "declaration": declaration});
    write_linked_file(source, &model, &allocation, &recipe, ExistingModel::Refuse)
}

/// Makes a new file from the recording at `source` with `model` and `allocation` in it. `recipe` says what was done, and is
/// stored in the new file.
pub fn write_linked_file(source: &Path, model: &AudioFormatExtended, allocation: &ChannelAllocation, recipe: &serde_json::Value, existing: ExistingModel) -> Result<LinkedFile, String> {
    let wave = WaveFile::open(source)?;
    let named = |error: String| format!("{}: {error}", source.display());
    check_source(&wave, existing).map_err(named)?;
    check_strictly(model, allocation, wave.format.channel_count)?;
    let mut document = wave.document()?.unwrap_or_else(|| Document::new(model.clone()));
    document.set_model(model.clone());
    let identity = RecordingIdentity::read(wave.content(b"iXML")?.as_deref()).map_err(named)?;
    let before = std::fs::metadata(source).map_err(|error| named(error.to_string()))?;
    let stored = identity.stored_checksum();
    check_finished(&wave, &before, &stored).map_err(named)?;
    let checksum = checksum_of(&wave).map_err(|error| named(error.to_string()))?;
    if matches!(&stored, StoredChecksum::Value(value) if *value != checksum) {
        return Err(named("its audio or its header has changed since it was recorded".into()));
    }

    let identifier = Uuid::now_v7().to_string();
    let source_file_name = source.file_name().unwrap_or_default().to_string_lossy();
    let link = Link { identifier: identifier.clone(), source_file_name: &source_file_name, recipe: &recipe.to_string(), checksum: &checksum };
    let contents = contents_of(&wave, document.write(), allocation.write()?, identity.linked(&link));
    let (file, path) = new_file(source)?;
    let written = write_all(&wave, file, &contents).map_err(|error| error.to_string()).and_then(|(file, copied)| {
        check_unchanged(source, &before, &checksum, &copied)?;
        check_written(&path, &document, allocation)?;
        file.sync_all().map_err(|error| error.to_string())?;
        Ok(file)
    });
    let file = written.map_err(|error| {
        // Half of a new file is of no use. This removes only the file that was made here.
        let _ = std::fs::remove_file(&path);
        format!("could not make {}: {error}", path.display())
    })?;
    let declared = allocation.tracks();
    Ok(LinkedFile {
        path,
        identifier,
        source_identifier: identity.identifier(),
        audio_sha256: checksum,
        recipe: recipe.clone(),
        not_read_only: make_read_only(&file).err(),
        undeclared_tracks: (1..=wave.format.channel_count).filter(|track| !declared.contains(track)).collect(),
    })
}

/// Checks that the source is a whole file of PCM (Pulse-Code Modulation) audio, and that a model may be added to it.
fn check_source(wave: &WaveFile, existing: ExistingModel) -> Result<(), String> {
    if let Some(position) = wave.damaged_at {
        return Err(format!("no chunk starts at byte {position}: the file is damaged or not finished"));
    }
    if wave.chunks.iter().any(|chunk| chunk.is_cut_short) {
        return Err("the file is cut short".into());
    }
    if !wave.format.is_linear {
        return Err("its audio is not PCM in whole numbers, the only kind that ITU-R BS.2088 describes".into());
    }
    if wave.audio.length == 0 || !wave.audio.length.is_multiple_of(u64::from(wave.format.frame_size)) {
        return Err("its audio is empty or ends inside a sample".into());
    }
    if wave.has_chunk(b"bxml") {
        return Err("it has compressed metadata (bxml), which this does not read; a second model beside it is not allowed (ITU-R BS.2088 section 9)".into());
    }
    let has_model = wave.has_chunk(b"chna") || wave.document()?.is_some_and(|document| document.model().is_some());
    if has_model && existing == ExistingModel::Refuse {
        return Err("it has an Audio Definition Model already".into());
    }
    Ok(())
}

/// Checks that nobody is still writing the source.
fn check_finished(wave: &WaveFile, metadata: &Metadata, stored: &StoredChecksum) -> Result<(), String> {
    match stored {
        StoredChecksum::Value(_) => Ok(()),
        StoredChecksum::Unfinished => Err("not finished: it has no checksum yet. A repaired copy (make \"repair\") is a finished file".into()),
        // Only the checksum can prove that this is all of the audio and nothing else.
        StoredChecksum::Absent if !wave.audio_size_is_known => Err("its header does not say how long the audio is, and it has no checksum".into()),
        // A time in the future gives an error: the clock of a network drive that is ahead.
        StoredChecksum::Absent if metadata.modified().is_ok_and(|modified| modified.elapsed().is_ok_and(|age| age >= STILL_WRITTEN)) => Ok(()),
        StoredChecksum::Absent => Err(format!("still being written, perhaps; wait {} s after the last change", STILL_WRITTEN.as_secs())),
    }
}

/// Lists the chunks of the new file: those of the source in their order, with the new metadata before the audio.
///
/// Why before: a program that reads from the start has the model first, and the audio stays the last thing in a recording of
/// SPROCKETS, whose repair takes all that is behind the start of the audio.
fn contents_of(wave: &WaveFile, document: Vec<u8>, allocation: Vec<u8>, identity: Vec<u8>) -> Vec<(ChunkName, Content)> {
    let mut contents = Vec::new();
    let mut identity = Some(identity);
    let has_identity_later = |start: u64| wave.chunks.iter().any(|chunk| &chunk.name == b"iXML" && chunk.start > start);
    let mut metadata = Some([(*b"chna", Content::Bytes(allocation)), (*b"axml", Content::Bytes(document))]);
    for chunk in wave.chunks.iter().filter(|chunk| !LAID_OUT_AGAIN.contains(&&chunk.name) && !MODEL_CHUNKS.contains(&&chunk.name)) {
        match &chunk.name {
            b"fmt " => contents.push((chunk.name, Content::Bytes(wave.format.plain_linear()))),
            b"iXML" => contents.extend(identity.take().map(|bytes| (chunk.name, Content::Bytes(bytes)))),
            b"data" => {
                if !has_identity_later(chunk.start) {
                    contents.extend(identity.take().map(|bytes| (*b"iXML", Content::Bytes(bytes))));
                }
                contents.extend(metadata.take().into_iter().flatten());
                // Its length is the real one, also when the header could not say it.
                contents.push((chunk.name, Content::Copy(wave.audio)));
            }
            _ => contents.push((chunk.name, Content::Copy(*chunk))),
        }
    }
    contents
}

/// Makes the first file that does not exist yet of `<name> adm.wav`, `<name> adm (2).wav` …, beside `source`.
fn new_file(source: &Path) -> Result<(File, PathBuf), String> {
    let mut stem = source.file_stem().unwrap_or_default().to_os_string();
    stem.push(" adm");
    for number in 1..=MOST_NAMES {
        let mut name = stem.clone();
        name.push(if number == 1 { ".wav".to_string() } else { format!(" ({number}).wav") });
        let path = source.with_file_name(name);
        match File::options().read(true).write(true).create_new(true).open(&path) {
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(format!("could not make {}: {error}", path.display())),
            Ok(file) => return Ok((file, path)),
        }
    }
    Err(format!("{}: {MOST_NAMES} files with the model are beside it already", source.display()))
}

/// Reads `length` bytes of `source` from byte `start` in blocks, and gives each block to `take`.
fn read_blocks(source: &mut File, start: u64, length: u64, mut take: impl FnMut(&[u8]) -> std::io::Result<()>) -> std::io::Result<()> {
    source.seek(SeekFrom::Start(start))?;
    let mut block = vec![0u8; READ_SIZE.min(length as usize)];
    let mut left = length;
    while left > 0 {
        let part = &mut block[..left.min(READ_SIZE as u64) as usize];
        source.read_exact(part)?;
        take(part)?;
        left -= part.len() as u64;
    }
    Ok(())
}

/// Gives a finished checksum as text, in small hexadecimal letters.
fn checksum_text(checksum: Sha256) -> String {
    checksum.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Reads all the audio of the source and gives its checksum.
fn checksum_of(wave: &WaveFile) -> std::io::Result<String> {
    let mut checksum = Sha256::new();
    read_blocks(&mut File::open(&wave.path)?, wave.audio.start, wave.audio.length, |block| {
        checksum.update(block);
        Ok(())
    })?;
    Ok(checksum_text(checksum))
}

/// Writes the new file. Gives it back with the checksum of the audio that was copied.
fn write_all(wave: &WaveFile, file: File, contents: &[(ChunkName, Content)]) -> std::io::Result<(File, String)> {
    let lengths: Vec<(ChunkName, u64)> = contents.iter().map(|(name, content)| (*name, content.length())).collect();
    let layout = lay_out(&lengths);
    let mut source = File::open(&wave.path)?;
    let mut file = BufWriter::with_capacity(READ_SIZE, file);
    let mut checksum = Sha256::new();
    file.write_all(&layout.start)?;
    for (header, (name, content)) in layout.headers.iter().zip(contents) {
        file.write_all(header)?;
        match content {
            Content::Bytes(bytes) => file.write_all(bytes)?,
            Content::Copy(chunk) => read_blocks(&mut source, chunk.start, chunk.length, |block| {
                if name == b"data" {
                    checksum.update(block);
                }
                file.write_all(block)
            })?,
        }
        if content.length() % 2 == 1 {
            file.write_all(&[0])?;
        }
    }
    let file = file.into_inner().map_err(|error| error.into_error())?;
    Ok((file, checksum_text(checksum)))
}

/// Checks that the source did not change while it was copied.
fn check_unchanged(source: &Path, before: &Metadata, checksum: &str, copied: &str) -> Result<(), String> {
    let after = std::fs::metadata(source).map_err(|error| error.to_string())?;
    let is_same = after.len() == before.len() && after.modified().ok() == before.modified().ok() && checksum == copied;
    if is_same { Ok(()) } else { Err(format!("{} changed while it was copied", source.display())) }
}

/// Reads the headers and the model of the new file again, and compares them with what was meant.
fn check_written(path: &Path, document: &Document, allocation: &ChannelAllocation) -> Result<(), String> {
    let wave = WaveFile::open(path)?;
    let is_whole = wave.damaged_at.is_none() && !wave.chunks.iter().any(|chunk| chunk.is_cut_short);
    if is_whole && wave.document()?.as_ref() == Some(document) && wave.channel_allocation()?.as_ref() == Some(allocation) {
        Ok(())
    } else {
        Err("it does not read as it was written".into())
    }
}

/// Makes the open file read-only, and reads the permission again. An error is the reason why it is not.
fn make_read_only(file: &File) -> Result<(), String> {
    let read = || file.metadata().map(|metadata| metadata.permissions()).map_err(|error| error.to_string());
    let mut permissions = read()?;
    permissions.set_readonly(true);
    file.set_permissions(permissions).map_err(|error| format!("the disk refuses the permission ({error})"))?;
    if read()?.readonly() { Ok(()) } else { Err("the disk does not keep file permissions".into()) }
}

#[cfg(test)]
#[path = "linked_file_tests.rs"]
mod tests;
