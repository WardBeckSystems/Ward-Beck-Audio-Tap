// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The recordings that a package is made from. They are opened for reading only.

use crate::request::read_clip;
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs::{File, Metadata};
use std::io::{BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use uuid::Uuid;
use wbs_ingest::{read_headers, Format, Headers};
use wbs_virtual_clips::{AssetFacts, Clip, ReadFailure, Samples, Sources};

/// The size of one read of audio.
const READ_SIZE: usize = 1 << 20;

/// What this crate asks of the program that uses it.
pub trait Recordings {
    /// Gives the files that recording `identifier` is in, the same take more than one time perhaps.
    fn files(&self, identifier: Uuid) -> Result<Vec<PathBuf>, String>;
    /// Gives the EBUCore document of asset `identifier` with these data types of the catalogue, and no others.
    fn document(&self, identifier: Uuid, data_types: &[String]) -> Result<String, String>;
}

/// A finished recording whose audio has the checksum that it was closed with.
#[derive(Clone, Debug)]
struct Recording {
    path: PathBuf,
    audio_start: u64,
    format: Format,
    facts: AssetFacts,
    /// Samples since midnight. None: the file does not say it.
    timecode: Option<u64>,
    size_and_time: (u64, Option<std::time::SystemTime>),
}

fn stamp(metadata: &Metadata) -> (u64, Option<std::time::SystemTime>) {
    (metadata.len(), metadata.modified().ok())
}

/// Gives a finished checksum in small hexadecimal letters.
pub(crate) fn checksum_text(checksum: Sha256) -> String {
    checksum.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Reads `length` bytes from `file` and gives each block to `take`.
pub(crate) fn read_blocks(file: &mut impl Read, length: u64, mut take: impl FnMut(&[u8])) -> std::io::Result<()> {
    let mut block = vec![0u8; READ_SIZE];
    let mut left = length;
    while left > 0 {
        let part = &mut block[..left.min(READ_SIZE as u64) as usize];
        file.read_exact(part)?;
        take(part);
        left -= part.len() as u64;
    }
    Ok(())
}

/// Reads the headers of the file at `path`.
pub(crate) fn headers_of(path: &Path) -> Result<(File, Headers), String> {
    let mut file = File::open(path).map_err(|error| error.to_string())?;
    let length = file.metadata().map_err(|error| error.to_string())?.len();
    let headers = read_headers(&mut file, length).map_err(|error| error.to_string())?;
    Ok((file, headers))
}

impl Recording {
    /// Opens the file at `path`, which has to be recording `identifier`, and reads all of its audio.
    fn open(path: &Path, identifier: Uuid) -> Result<Recording, String> {
        let (mut file, headers) = headers_of(path)?;
        let size_and_time = stamp(&file.metadata().map_err(|error| error.to_string())?);
        if let Some(why) = headers.severe().first() {
            return Err(why.clone());
        }
        let told = headers.ixml.as_ref();
        if told.and_then(|ixml| ixml.file_identifier.as_deref()).and_then(|text| Uuid::parse_str(text.trim()).ok()) != Some(identifier) {
            return Err("the file does not have this identifier".into());
        }
        let stored = told.and_then(|ixml| ixml.audio_sha256.clone()).filter(|stored| !stored.trim().is_empty()).ok_or("the recording is not finished: it has no checksum")?;
        let (Some(format), Some(audio)) = (headers.format.clone(), headers.audio.clone()) else { return Err("no audio in the file".into()) };
        if !format.is_linear() || ![16, 24, 32].contains(&format.bits) {
            return Err("its audio is not PCM (Pulse-Code Modulation) in whole numbers of 16, 24 or 32 bits".into());
        }
        let sample_count = audio.frames.ok_or("its header does not say how long the audio is")?;
        let mut checksum = Sha256::new();
        file.seek(SeekFrom::Start(audio.start)).and_then(|_| read_blocks(&mut file, audio.bytes, |block| checksum.update(block))).map_err(|error| error.to_string())?;
        let found = checksum_text(checksum);
        if !stored.eq_ignore_ascii_case(&found) {
            return Err("its audio has changed since it was closed".into());
        }
        let facts = AssetFacts { sample_rate: format.rate_hertz, sample_count, track_count: format.channels, audio_sha256: Some(found) };
        Ok(Recording { path: path.to_path_buf(), audio_start: audio.start, format, facts, timecode: headers.bext.map(|bext| bext.time_reference), size_and_time })
    }

    fn is_unchanged(&self) -> bool {
        std::fs::metadata(&self.path).is_ok_and(|metadata| stamp(&metadata) == self.size_and_time)
    }
}

/// The samples of one open recording, as the renderer asks for them.
struct RecordingSamples {
    file: BufReader<File>,
    audio_start: u64,
    sample_size: usize,
    frame_size: usize,
    /// The byte that the file is at.
    position: u64,
    bytes: Vec<u8>,
}

impl RecordingSamples {
    fn read_bytes(&mut self, first_sample: u64, length: usize) -> std::io::Result<()> {
        let start = self.audio_start + first_sample * self.frame_size as u64;
        if start != self.position {
            self.file.seek(SeekFrom::Start(start))?;
        }
        self.bytes.resize(length, 0);
        self.file.read_exact(&mut self.bytes)?;
        self.position = start + length as u64;
        Ok(())
    }
}

impl Samples for RecordingSamples {
    fn read(&mut self, first_sample: u64, frames: &mut [f64]) -> Result<(), ReadFailure> {
        self.read_bytes(first_sample, frames.len() * self.sample_size).map_err(|_| {
            // The place of the file is not known after an error.
            self.position = u64::MAX;
            ReadFailure::Failed
        })?;
        for (level, sample) in frames.iter_mut().zip(self.bytes.chunks_exact(self.sample_size)) {
            // The sample goes to the top of 32 bits, whatever its size.
            let mut whole = [0u8; 4];
            whole[4 - self.sample_size..].copy_from_slice(sample);
            *level = f64::from(i32::from_le_bytes(whole)) / 2_147_483_648.0;
        }
        Ok(())
    }
}

/// The recordings and clips of one delivery. Each recording is read through and checked one time.
pub(crate) struct Library<'recordings> {
    recordings: &'recordings dyn Recordings,
    clips: HashMap<Uuid, Clip>,
    opened: Mutex<HashMap<Uuid, Recording>>,
}

impl Library<'_> {
    pub fn new<'recordings>(recordings: &'recordings dyn Recordings, clips: &[Value]) -> Result<Library<'recordings>, String> {
        let mut known = HashMap::new();
        for record in clips {
            let clip = read_clip(record)?;
            if let Some(other) = known.insert(clip.uuid, clip) {
                return Err(format!("clip {} is given two times", other.uuid));
            }
        }
        Ok(Library { recordings, clips: known, opened: Mutex::default() })
    }

    fn opened(&self) -> MutexGuard<'_, HashMap<Uuid, Recording>> {
        self.opened.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Gives the recording: the first of its files that is finished and unchanged. None: there is no file.
    fn recording(&self, identifier: Uuid) -> Result<Option<Recording>, String> {
        if let Some(known) = self.opened().get(&identifier) {
            return Ok(Some(known.clone()));
        }
        let mut first_reason = None;
        for path in self.recordings.files(identifier)? {
            match Recording::open(&path, identifier) {
                Ok(recording) => {
                    self.opened().insert(identifier, recording.clone());
                    return Ok(Some(recording));
                }
                Err(why) => first_reason = first_reason.or(Some(why)),
            }
        }
        first_reason.map_or(Ok(None), Err)
    }

    /// Gives a clip that is the whole recording, with all of its tracks and its timecode.
    pub fn whole(&self, identifier: Uuid) -> Result<Clip, String> {
        use wbs_virtual_clips::{Piece, Source, SourceKind};
        let recording = self.recording(identifier).and_then(|found| found.ok_or_else(|| "no such recording".to_string())).map_err(|why| format!("recording {identifier}: {why}"))?;
        let facts = &recording.facts;
        let last_sample = facts.sample_count.checked_sub(1).ok_or_else(|| format!("recording {identifier}: it has no audio"))?;
        let source = Source { audio_sha256: facts.audio_sha256.clone(), ..Source::new(SourceKind::Asset, identifier, facts.sample_rate) };
        let piece = Piece::new(source, 0, last_sample, (1..=facts.track_count).map(Some).collect());
        Ok(Clip { uuid: Uuid::now_v7(), name: None, sample_rate: facts.sample_rate, timecode_origin_samples: recording.timecode, pieces: vec![piece], other: Default::default() })
    }

    /// Fails when a file of a recording is not as it was when it was checked.
    pub fn check_unchanged(&self) -> Result<(), String> {
        let changed = self.opened().iter().find(|(_, recording)| !recording.is_unchanged()).map(|(identifier, _)| *identifier);
        changed.map_or(Ok(()), |identifier| Err(format!("recording {identifier} changed while the package was made")))
    }
}

impl Sources for Library<'_> {
    fn asset(&self, identifier: Uuid) -> Result<Option<AssetFacts>, String> {
        Ok(self.recording(identifier)?.map(|recording| recording.facts))
    }

    fn clip(&self, identifier: Uuid) -> Result<Option<Clip>, String> {
        Ok(self.clips.get(&identifier).cloned())
    }

    fn open(&self, identifier: Uuid) -> Result<Box<dyn Samples>, String> {
        let recording = self.recording(identifier)?.ok_or("no such recording")?;
        let file = File::open(&recording.path).map_err(|error| error.to_string())?;
        let sample_size = usize::from(recording.format.bits / 8);
        Ok(Box::new(RecordingSamples { file: BufReader::with_capacity(READ_SIZE, file), audio_start: recording.audio_start, sample_size, frame_size: usize::from(recording.format.frame_bytes), position: u64::MAX, bytes: Vec::new() }))
    }
}
