// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The markers of a WAVE file, as review notes go into an exported copy (WardBeckSystems/WBSps.ca-Site-building-tools#157): the
//! chunk `cue ` with the samples, and the list `adtl` with the text (`labl`) and the length (`ltxt`) of each.
//!
//! Our cue points have numbers of their own, from `FIRST_NUMBER`. So the next write knows them and replaces only them. Readers show
//! the text, and use the number only to join the two chunks.

/// The number of our first cue point: the letters "WB" and two zeros.
const FIRST_NUMBER: u32 = 0x5742_0000;
/// The most markers in one file. Why: the numbers after them are not ours.
const MOST_MARKERS: usize = 10_000;
/// The longest text of a marker, in characters. The whole note stays in the catalogue.
const LONGEST_LABEL: usize = 500;

/// One marker: a sample of the file, how many samples it lasts (0: a point), and its text.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Marker {
    pub sample: u64,
    pub duration: u64,
    pub label: String,
}

/// Adds a chunk with its size, and a byte to make it even.
pub(crate) fn push_chunk(bytes: &mut Vec<u8>, name: &[u8; 4], content: &[u8]) {
    bytes.extend_from_slice(name);
    bytes.extend((content.len() as u32).to_le_bytes());
    bytes.extend_from_slice(content);
    bytes.extend(vec![0; content.len() % 2]);
}

/// Gives the text on one line and not too long. A zero would end it for the reader.
fn label_of(text: &str) -> String {
    let line = text.split(|character: char| character.is_whitespace() || character.is_control()).filter(|word| !word.is_empty()).collect::<Vec<_>>().join(" ");
    if line.chars().count() <= LONGEST_LABEL { line } else { line.chars().take(LONGEST_LABEL - 1).chain(['…']).collect() }
}

/// Gives the two chunks for the markers. A marker past what 32 bits can count is left out. No marker gives no chunk.
pub(crate) fn chunks(markers: &[Marker]) -> Vec<u8> {
    let (mut points, mut texts) = (Vec::new(), b"adtl".to_vec());
    let mut count = 0u32;
    for marker in markers.iter().take(MOST_MARKERS) {
        let (Ok(sample), Ok(duration)) = (u32::try_from(marker.sample), u32::try_from(marker.duration)) else { continue };
        let number = (FIRST_NUMBER + count).to_le_bytes();
        count += 1;
        // The number, the place in the play order, the chunk of the audio, the start of that chunk and of its block, the sample.
        for part in [&number[..], &sample.to_le_bytes(), b"data", &[0; 8], &sample.to_le_bytes()] {
            points.extend_from_slice(part);
        }
        push_chunk(&mut texts, b"labl", &[&number[..], label_of(&marker.label).as_bytes(), &[0]].concat());
        if duration > 0 {
            // A region: its length, its purpose, and no country, language, dialect or code page.
            push_chunk(&mut texts, b"ltxt", &[&number[..], &duration.to_le_bytes(), b"rgn ", &[0; 8]].concat());
        }
    }
    let mut bytes = Vec::new();
    if count > 0 {
        push_chunk(&mut bytes, b"cue ", &[&count.to_le_bytes()[..], &points].concat());
        push_chunk(&mut bytes, b"LIST", &texts);
    }
    bytes
}

fn is_our_number(bytes: Option<&[u8]>) -> bool {
    bytes.and_then(|bytes| bytes.try_into().ok()).map(u32::from_le_bytes).is_some_and(|number| (FIRST_NUMBER..FIRST_NUMBER + MOST_MARKERS as u32).contains(&number))
}

/// Tells whether this program wrote the chunk `name`: every marker in it has one of our numbers.
pub(crate) fn are_ours(name: &[u8; 4], content: &[u8]) -> bool {
    if name == b"cue " {
        let points = content.get(4..).unwrap_or_default();
        return !points.is_empty() && points.chunks(24).all(|point| point.len() == 24 && is_our_number(point.get(..4)));
    }
    let Some(mut rest) = content.strip_prefix(b"adtl").filter(|rest| !rest.is_empty()) else { return false };
    while !rest.is_empty() {
        let length = rest.get(4..8).and_then(|bytes| bytes.try_into().ok()).map(u32::from_le_bytes).unwrap_or_default() as usize;
        if !is_our_number(rest.get(8..12)) || rest.len() < 8 + length {
            return false;
        }
        rest = rest.get(8 + length + length % 2..).unwrap_or_default();
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn our_markers_are_known_again_and_those_of_others_are_not() {
        let marker = |sample, duration, label: &str| Marker { sample, duration, label: label.into() };
        let bytes = chunks(&[marker(48_000, 0, "too loud\nhere\0"), marker(96_000, 480, "é"), marker(1 << 40, 0, "far")]);
        let points = u32::from_le_bytes(bytes[4..8].try_into().unwrap()) as usize;
        assert_eq!((&bytes[..4], points, &bytes[8..12]), (&b"cue "[..], 4 + 2 * 24, &2u32.to_le_bytes()[..]));
        assert_eq!(&bytes[32..36], 48_000u32.to_le_bytes());
        let list = &bytes[8 + points..];
        assert!(list.windows(14).any(|window| window == b"too loud here\0"));
        assert!(are_ours(b"cue ", &bytes[8..8 + points]) && are_ours(b"LIST", &list[8..]));
        assert!(!are_ours(b"LIST", b"INFOIART\x02\0\0\0a\0") && !are_ours(b"LIST", b"adtl") && !are_ours(b"cue ", &[0; 4]));
        let mut theirs = bytes[8..8 + points].to_vec();
        theirs[4..8].copy_from_slice(&1u32.to_le_bytes());
        assert!(!are_ours(b"cue ", &theirs));
        assert_eq!(chunks(&[]), Vec::<u8>::new());
    }

    #[test]
    fn a_long_text_is_cut_at_a_character() {
        let label = label_of(&"é".repeat(LONGEST_LABEL + 1));
        assert_eq!((label.chars().count(), label.ends_with('…')), (LONGEST_LABEL, true));
    }
}
