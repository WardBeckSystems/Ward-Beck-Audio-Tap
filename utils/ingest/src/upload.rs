// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A file that comes in parts, from a page or a program. It is written into the store as a copy that is not finished.

use crate::copy::{checksum_text, disk_failure, Failure, Partial};
use crate::record::CHECKSUM_LENGTH;
use sha2::{Digest, Sha256};
use std::time::{Duration, Instant};

/// An upload that is not finished. It goes away with this value.
pub struct Upload {
    partial: Partial,
    name: String,
    checksum: Sha256,
    received: u64,
    bytes: u64,
    /// The checksum that the sender gave.
    expected: Option<String>,
    last_part: Instant,
}

impl Upload {
    pub(crate) fn new(partial: Partial, name: &str, bytes: u64, expected: Option<String>) -> Result<Upload, Failure> {
        if bytes == 0 {
            return Err(Failure::Refused("an upload has at least one byte".into()));
        }
        if expected.as_ref().is_some_and(|checksum| checksum.len() != CHECKSUM_LENGTH) {
            return Err(Failure::Refused(format!("a SHA-256 checksum has {CHECKSUM_LENGTH} hexadecimal letters")));
        }
        Ok(Upload { partial, name: name.into(), checksum: Sha256::new(), received: 0, bytes, expected, last_part: Instant::now() })
    }

    /// Adds the part that starts at byte `offset`, and gives the bytes that are there now. After `Failed` the upload is of
    /// no use. After `Refused` it goes on: the sender asked for the wrong place.
    pub fn add(&mut self, offset: u64, part: &[u8]) -> Result<u64, Failure> {
        if offset != self.received {
            return Err(Failure::Refused(format!("the next part starts at byte {}", self.received)));
        }
        if part.len() as u64 > self.bytes - self.received {
            return Err(Failure::Refused(format!("the file was announced with {} bytes", self.bytes)));
        }
        self.partial.append(self.received, part).map_err(disk_failure(&self.partial.path))?;
        self.checksum.update(part);
        self.received += part.len() as u64;
        self.last_part = Instant::now();
        Ok(self.received)
    }

    pub fn is_complete(&self) -> bool { self.received == self.bytes }

    /// Tells whether the sender has been silent for so long.
    pub fn is_silent_for(&self, time: Duration) -> bool { self.last_part.elapsed() > time }

    /// Gives the copy, its checksum as it came in, and its name.
    pub(crate) fn finish(self) -> Result<(Partial, String, String), Failure> {
        if !self.is_complete() {
            return Err(Failure::Refused(format!("only {} of {} bytes came", self.received, self.bytes)));
        }
        let checksum = checksum_text(self.checksum);
        if self.expected.is_some_and(|expected| !expected.eq_ignore_ascii_case(&checksum)) {
            return Err(Failure::Failed("what came is not what the sender announced: the checksums differ".into()));
        }
        Ok((self.partial, checksum, self.name))
    }
}
