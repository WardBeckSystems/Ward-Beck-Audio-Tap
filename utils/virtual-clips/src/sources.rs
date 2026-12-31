// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What this crate asks of the program that uses it: the facts of a recording, a clip by its identifier, and samples.

use crate::Clip;
use uuid::Uuid;

/// What is true of a recording now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AssetFacts {
    pub sample_rate: u32,
    /// The number of samples of each track. For a recording that still grows: those that are there now.
    pub sample_count: u64,
    pub track_count: u16,
    /// The SHA-256 (Secure Hash Algorithm, 256 bits) of the audio, as 64 hexadecimal digits. None: not known.
    /// The checksum that is stored in a file proves only that it is the same take; one that is calculated from the
    /// audio proves that the audio is the same.
    pub audio_sha256: Option<String>,
}

/// The recordings and clips that a clip can point at.
pub trait Sources {
    /// Gives the facts of recording `identifier`; `Ok(None)` when there is no such recording.
    fn asset(&self, identifier: Uuid) -> Result<Option<AssetFacts>, String>;
    /// Gives clip `identifier`; `Ok(None)` when there is no such clip.
    fn clip(&self, identifier: Uuid) -> Result<Option<Clip>, String>;
    /// Opens recording `identifier` to read its samples.
    fn open(&self, identifier: Uuid) -> Result<Box<dyn Samples>, String>;
}

/// The samples of one open recording.
///
/// The renderer calls `read` from the thread that calls the renderer. If that is an audio thread, `read` must do no
/// file work and take no memory: it copies what another thread has read before, or gives [`ReadFailure::NotReady`].
pub trait Samples: Send {
    /// Fills `frames` with whole frames from sample `first_sample` on, all tracks of the recording side by side, each
    /// from -1 to 1. The part asked for is always inside the recording. Two pieces can read one recording in turn.
    fn read(&mut self, first_sample: u64, frames: &mut [f64]) -> Result<(), ReadFailure>;
}

/// Why samples could not be read. It has no text, because it is made on the audio thread.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ReadFailure {
    /// The samples are not in memory yet: ask again later.
    NotReady,
    /// The samples cannot be read: the file is gone, cut short or damaged.
    Failed,
}
