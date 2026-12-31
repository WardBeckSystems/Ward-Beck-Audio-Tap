// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! One line of the chain, as bytes: what is written, and what is accepted when it is read.
//!
//! `{"sequence":7,"time":"…","entry":{…},"previous":"<hash of line 6>","hash":"<hash of this line>"}`
//!
//! The hash is SHA-256 (Secure Hash Algorithm, 256 bits) of the bytes of the line before `,"hash":`. Why the bytes and not the
//! values: then no other way to write the same JSON (JavaScript Object Notation) passes, and nothing has to be put in order.

use crate::error::{Error, Result};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

/// The hash that the first line of a ledger names as the one before it.
pub const NOTHING_BEFORE: &str = "0000000000000000000000000000000000000000000000000000000000000000";
/// The longest line, with its end. Why: the last line is found by reading the end of the file.
pub const LONGEST_LINE: usize = 16 << 10;
/// What stands between the hashed part of a line and its hash.
const HASH_KEY: &str = ",\"hash\":\"";
/// The characters of a hash.
pub(crate) const HASH_LENGTH: usize = 64;
/// The bytes of a line after its hashed part: the key, the hash, the quotation mark and the brace.
const SEAL_LENGTH: usize = HASH_KEY.len() + HASH_LENGTH + 2;

/// Gives finished SHA-256 bytes as text, in small hexadecimal letters.
pub(crate) fn hash_text(hash: Sha256) -> String {
    hash.finalize().iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Gives the hash of `bytes` as text.
pub(crate) fn hash_of(bytes: &[u8]) -> String {
    hash_text(Sha256::new_with_prefix(bytes))
}

/// Tells whether `text` has the form of a hash.
pub(crate) fn is_hash(text: &str) -> bool {
    text.len() == HASH_LENGTH && text.bytes().all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

/// The bytes between the last good line and this one, without the last end of a line: a write that a crash or a full disk cut
/// short. Why without: the next write puts that end there when it is missing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Interruption {
    pub bytes: u64,
    pub sha256: String,
}

impl Interruption {
    pub(crate) fn of(bytes: &[u8]) -> Interruption {
        let bytes = bytes.strip_suffix(b"\n").unwrap_or(bytes);
        Interruption { bytes: bytes.len() as u64, sha256: hash_of(bytes) }
    }
}

/// Entries that this program could not write before this line, or whose writing the disk did not confirm.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Missed {
    pub count: u64,
    pub since: String,
    /// The first reason.
    pub reason: String,
}

/// A line that was read and whose own hash is right.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Line {
    pub sequence: u64,
    /// UTC (Coordinated Universal Time) of the computer that wrote it. The order is the sequence, not the time.
    pub time: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub interruption: Option<Interruption>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missed: Option<Missed>,
    pub entry: Value,
    pub previous: String,
    /// Not in the hashed part, so it is put in after that is read.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub hash: String,
}

impl Line {
    /// Gives the bytes to write, with the end of the line, and puts the hash in.
    pub(crate) fn seal(&mut self) -> Result<Vec<u8>> {
        self.hash.clear();
        let mut text = serde_json::to_string(self).map_err(|error| Error::Refused(error.to_string()))?;
        // A torn line that holds this key too early would look like an altered one.
        if text.contains("\"hash\":") {
            return Err(Error::Refused("an entry has no key named hash".into()));
        }
        text.pop();
        self.hash = hash_of(text.as_bytes());
        text.push_str(&format!("{HASH_KEY}{}\"}}\n", self.hash));
        if text.len() > LONGEST_LINE {
            return Err(Error::Refused(format!("the entry is longer than {LONGEST_LINE} bytes")));
        }
        Ok(text.into_bytes())
    }

    /// Reads a line without its end. None: it is not a line of a ledger, or its hash is wrong.
    pub(crate) fn read(bytes: &[u8]) -> Option<Line> {
        let (hashed, seal) = bytes.split_at_checked(bytes.len().checked_sub(SEAL_LENGTH)?)?;
        let hash = std::str::from_utf8(seal).ok()?.strip_prefix(HASH_KEY)?.strip_suffix("\"}")?;
        if hash != hash_of(hashed) {
            return None;
        }
        let mut line: Line = serde_json::from_slice(&[hashed, b"}"].concat()).ok()?;
        line.hash = hash.to_string();
        Some(line)
    }

    /// Tells whether bytes that are not a good line were a whole one: they have all of the hash and more. A write that was
    /// cut short never has.
    pub(crate) fn was_whole(bytes: &[u8]) -> bool {
        let key = HASH_KEY.as_bytes();
        bytes.windows(key.len()).rposition(|window| window == key).is_some_and(|position| bytes.len() - position >= SEAL_LENGTH)
    }
}
