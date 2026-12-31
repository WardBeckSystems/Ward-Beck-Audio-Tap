// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The checksums of a file, made while it is read once: SHA-256 (Secure Hash Algorithm, 256 bits) of all of it, and of its audio.

use sha2::{Digest, Sha256};
use std::io::Read;

/// What was read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Sums {
    pub bytes: u64,
    pub sha256: String,
    /// The checksum of the bytes that are the audio. None: they were not named.
    pub audio: Option<String>,
}

fn text_of(checksum: Sha256) -> String {
    checksum.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Reads through to another reader and makes the checksums of what goes by. `go_on` is asked at each piece.
pub(crate) struct Summing<'source> {
    source: Box<dyn Read + 'source>,
    go_on: &'source dyn Fn(u64) -> std::io::Result<()>,
    whole: Sha256,
    part: Sha256,
    /// The place of the audio: its start and its bytes.
    audio: Option<(u64, u64)>,
    bytes: u64,
}

impl<'source> Summing<'source> {
    pub fn new(source: impl Read + 'source, audio: Option<(u64, u64)>, go_on: &'source dyn Fn(u64) -> std::io::Result<()>) -> Summing<'source> {
        Summing { source: Box::new(source), go_on, whole: Sha256::new(), part: Sha256::new(), audio, bytes: 0 }
    }

    pub fn sums(self) -> Sums {
        Sums { bytes: self.bytes, sha256: text_of(self.whole), audio: self.audio.map(|_| text_of(self.part)) }
    }
}

impl Read for Summing<'_> {
    fn read(&mut self, piece: &mut [u8]) -> std::io::Result<usize> {
        let count = loop {
            match self.source.read(piece) {
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                result => break result?,
            }
        };
        let (from, to) = (self.bytes, self.bytes + count as u64);
        self.whole.update(&piece[..count]);
        if let Some((start, length)) = self.audio {
            let inside = |place: u64| (place.clamp(from, to) - from) as usize;
            self.part.update(&piece[inside(start)..inside(start.saturating_add(length))]);
        }
        self.bytes = to;
        (self.go_on)(count as u64)?;
        Ok(count)
    }
}
