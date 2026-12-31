// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Text and numbers out of bytes that nobody has checked.

/// The most characters of one text that go into the record. The whole text stays in the file.
pub(crate) const MOST_CHARACTERS: usize = 8192;

/// Gives the text up to its first zero byte. Bytes that are not UTF-8 are read as Latin-1. Why: the standards say ASCII
/// (American Standard Code for Information Interchange), and older recorders wrote the letters of their own country.
pub(crate) fn text_of(bytes: &[u8]) -> String {
    let bytes = bytes.split(|byte| *byte == 0).next().unwrap_or_default();
    match std::str::from_utf8(bytes) {
        Ok(text) => limited(text),
        Err(_) => limited(&bytes.iter().map(|byte| char::from(*byte)).collect::<String>()),
    }
}

/// Gives `text` without the spaces around it, and at most `MOST_CHARACTERS` of it.
pub(crate) fn limited(text: &str) -> String {
    text.trim().chars().take(MOST_CHARACTERS).collect()
}

/// Gives `Size` bytes at `at`. None: the bytes end before.
pub(crate) fn bytes_at<const SIZE: usize>(bytes: &[u8], at: usize) -> Option<[u8; SIZE]> {
    bytes.get(at..at.checked_add(SIZE)?)?.try_into().ok()
}

/// Gives the 16-bit number at `at`, the low byte first.
pub(crate) fn number16(bytes: &[u8], at: usize) -> Option<u16> {
    bytes_at(bytes, at).map(u16::from_le_bytes)
}

/// Gives the 32-bit number at `at`, the low byte first.
pub(crate) fn number32(bytes: &[u8], at: usize) -> Option<u32> {
    bytes_at(bytes, at).map(u32::from_le_bytes)
}

/// Gives the 64-bit number at `at`, the low byte first.
pub(crate) fn number64(bytes: &[u8], at: usize) -> Option<u64> {
    bytes_at(bytes, at).map(u64::from_le_bytes)
}
