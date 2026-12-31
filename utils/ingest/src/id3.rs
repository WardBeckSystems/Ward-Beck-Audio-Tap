// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The text frames of an ID3 tag (versions 2.2, 2.3 and 2.4) in the chunk `id3 `.
//!
//! Pictures and other frames are left out of the record. They stay in the file.

use crate::headers::NamedText;
use crate::text::{bytes_at, limited, text_of};

/// The most text frames that are read.
const MOST_FRAMES: usize = 1000;
/// The bytes before the first frame.
const HEADER_BYTES: usize = 10;

/// Gives a size of four bytes with seven bits each.
fn seven_bit_size(bytes: [u8; 4]) -> usize {
    bytes.iter().fold(0, |size, byte| size << 7 | usize::from(byte & 0x7F))
}

/// Reads the text frames. The second value says what is wrong with the tag.
pub(crate) fn parse(bytes: &[u8]) -> (Vec<NamedText>, Option<String>) {
    let mut texts = Vec::new();
    let (Some(b"ID3"), Some(size)) = (bytes.get(..3), bytes_at(bytes, 6).map(seven_bit_size)) else { return (texts, Some("no ID3 tag in it".into())) };
    let (version, flags) = (bytes[3], bytes[5]);
    if !(2..=4).contains(&version) {
        return (texts, Some(format!("ID3 version 2.{version} is not read")));
    }
    let end = (HEADER_BYTES + size).min(bytes.len());
    let mut body = bytes[HEADER_BYTES..end].to_vec();
    if flags & 0x80 != 0 && version < 4 {
        body = without_stuffing(&body);
    }
    let mut rest = &body[extended_header(&body, version, flags).min(body.len())..];
    while let Some((name, content, after)) = frame(rest, version) {
        rest = after;
        if texts.len() == MOST_FRAMES {
            return (texts, Some(format!("only the first {MOST_FRAMES} texts are read")));
        }
        if let Some(text) = content.and_then(|content| frame_text(&name, content)).filter(|text| !text.is_empty()) {
            texts.push(NamedText { name, text });
        }
    }
    let cut = HEADER_BYTES + size > bytes.len();
    (texts, cut.then(|| "the ID3 tag is longer than its chunk".into()))
}

/// Gives the bytes of the extended header.
fn extended_header(body: &[u8], version: u8, flags: u8) -> usize {
    let Some(size) = bytes_at::<4>(body, 0).filter(|_| flags & 0x40 != 0) else { return 0 };
    match version {
        3 => (u32::from_be_bytes(size) as usize).saturating_add(4),
        4 => seven_bit_size(size),
        _ => 0,
    }
}

/// Takes out the zero byte that stands after each byte 255. Why: old players took such a pair for audio.
fn without_stuffing(body: &[u8]) -> Vec<u8> {
    let mut before = 0;
    body.iter().copied().filter(|byte| { let stuffing = before == 0xFF && *byte == 0; before = *byte; !stuffing }).collect()
}

/// Splits the next frame off: its name, its content (None: packed or encrypted) and what follows. None: the padding, or the end.
fn frame(rest: &[u8], version: u8) -> Option<(String, Option<&[u8]>, &[u8])> {
    let name_length = if version == 2 { 3 } else { 4 };
    let name = rest.get(..name_length)?;
    if !name.iter().all(|letter| letter.is_ascii_uppercase() || letter.is_ascii_digit()) {
        return None;
    }
    let (size, start) = match version {
        2 => (rest.get(3..6)?.iter().fold(0, |size, byte| size << 8 | usize::from(*byte)), 6),
        3 => (u32::from_be_bytes(bytes_at(rest, 4)?) as usize, 10),
        _ => (seven_bit_size(bytes_at(rest, 4)?), 10),
    };
    let body = rest.get(start..)?;
    let content = body.get(..size)?;
    let packed = match version {
        2 => 0,
        3 => rest[9] & 0xC0,
        _ => rest[9] & 0x0F,
    };
    Some((String::from_utf8_lossy(name).into_owned(), (packed == 0).then_some(content), &body[size..]))
}

/// Gives the text of a text frame or of a comment. None: another frame.
fn frame_text(name: &str, content: &[u8]) -> Option<String> {
    let (encoding, text) = content.split_first()?;
    let text = match name {
        "COMM" | "COM" => text.get(3..)?, // The language of the comment.
        _ if name.starts_with('T') => text,
        _ => return None,
    };
    let text = match encoding {
        1 | 2 => wide_text(text, *encoding == 2),
        3 => String::from_utf8_lossy(text).into_owned(),
        _ => text.split(|byte| *byte == 0).map(text_of).collect::<Vec<_>>().join("\0"),
    };
    // A zero stands between a description and its text, and between two values.
    Some(limited(&text.split('\0').map(|part| part.trim_start_matches('\u{feff}')).filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" / ")))
}

/// Gives a text of 16-bit characters. A mark at its start says which byte is first.
fn wide_text(bytes: &[u8], high_byte_first: bool) -> String {
    let high_byte_first = high_byte_first || bytes.starts_with(&[0xFE, 0xFF]);
    let units: Vec<u16> = bytes.chunks_exact(2).map(|pair| if high_byte_first { u16::from_be_bytes([pair[0], pair[1]]) } else { u16::from_le_bytes([pair[0], pair[1]]) }).collect();
    String::from_utf16_lossy(&units)
}
