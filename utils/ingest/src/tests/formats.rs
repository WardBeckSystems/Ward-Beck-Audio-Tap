// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Every kind of header, as other makers write them.

use super::*;
use crate::{read_headers, Container, FindingKind, Headers};
use std::io::Cursor;

fn read(bytes: &[u8]) -> Headers {
    read_headers(&mut Cursor::new(bytes), bytes.len() as u64).unwrap()
}

fn numbers(values: &[u32]) -> Vec<u8> {
    values.iter().flat_map(|value| value.to_le_bytes()).collect()
}

/// A file with everything in it.
fn full() -> Vec<u8> {
    let labels = [b"adtl".to_vec(), chunk(b"labl", &[&numbers(&[1])[..], b"Verse\0"].concat()), chunk(b"note", &[&numbers(&[1])[..], b"too loud\0"].concat()), chunk(b"ltxt", &numbers(&[2, 4800, 0, 0, 0])), chunk(b"labl", &[&numbers(&[9])[..], b"Lost\0"].concat())].concat();
    let information = [b"INFO".to_vec(), chunk(b"INAM", b"Night Birds\0"), chunk(b"IART", "Zoë".as_bytes())].concat();
    let title = [b"TIT2".to_vec(), 9u32.to_be_bytes().to_vec(), vec![0, 0], vec![1, 0xFF, 0xFE, b'L', 0, b'o', 0, b'n', 0]].concat();
    let comment = [b"COMM".to_vec(), 13u32.to_be_bytes().to_vec(), vec![0, 0], b"\0engabout\0owl".to_vec()].concat();
    let tag = [b"ID3\x03\0\0\0\0\0".to_vec(), vec![(title.len() + comment.len()) as u8], title, comment].concat();
    riff(&[
        bext("Dawn chorus, take two", 2),
        format(2),
        ixml("<PROJECT>Marsh &amp; Meadow</PROJECT><SCENE>12A</SCENE><TAKE>2</TAKE><FILE_UID>SDaRy788T1234</FILE_UID><SPEED><TIMECODE_RATE>25/1</TIMECODE_RATE></SPEED><TRACK_LIST><TRACK_COUNT>2</TRACK_COUNT><TRACK><CHANNEL_INDEX>1</CHANNEL_INDEX><NAME>Boom</NAME></TRACK><TRACK><CHANNEL_INDEX>2</CHANNEL_INDEX><NAME>Hydrophone</NAME></TRACK></TRACK_LIST>"),
        chunk(b"LIST", &labels),
        chunk(b"data", &audio(1, 600)),
        chunk(b"cue ", &numbers(&[2, 1, 0, 0, 0, 0, 10, 2, 0, 0, 0, 0, 50])),
        chunk(b"LIST", &information),
        chunk(b"smpl", &numbers(&[0, 0, 20_833, 60, 0, 0, 0, 1, 0, 7, 0, 5, 90, 0, 3])),
        chunk(b"axml", b"<ebuCoreMain/>"),
        chunk(b"id3 ", &tag),
        chunk(b"junk", &[0; 5]),
    ])
}

#[test]
fn every_chunk_goes_into_the_record() {
    let headers = read(&full());
    assert_eq!(headers.findings, []);
    let bext = headers.bext.as_ref().unwrap();
    assert_eq!((bext.description.as_str(), bext.originator.as_str(), bext.time_reference), ("Dawn chorus, take two", "Foreign Recorder 8", 2_430_000_000));
    assert_eq!((bext.origination_date.as_str(), bext.origination_time.as_str()), ("2026-11-05", "14:03:22"));
    assert!(bext.umid.as_ref().unwrap().starts_with("060a2b34"));
    let loudness = bext.declared_loudness.as_ref().unwrap();
    assert_eq!((loudness.integrated, loudness.maximum_momentary, loudness.maximum_short_term), (Some(-23.01), None, Some(-18.5)));
    let ixml = headers.ixml.as_ref().unwrap();
    assert_eq!((ixml.project.as_deref(), ixml.scene.as_deref(), ixml.file_identifier.as_deref()), (Some("Marsh & Meadow"), Some("12A"), Some("SDaRy788T1234")));
    assert_eq!(ixml.tracks.iter().map(|track| track.name.as_deref().unwrap()).collect::<Vec<_>>(), ["Boom", "Hydrophone"]);
    assert_eq!(headers.cues.len(), 3, "two markers, and a name without a marker");
    assert_eq!((headers.cues[0].sample, headers.cues[0].label.as_deref(), headers.cues[0].note.as_deref()), (Some(10), Some("Verse"), Some("too loud")));
    assert_eq!((headers.cues[1].length_samples, headers.cues[2].sample), (Some(4800), None));
    assert_eq!(headers.information.iter().map(|text| text.text.as_str()).collect::<Vec<_>>(), ["Night Birds", "Zoë"]);
    assert_eq!(headers.id3.iter().map(|text| text.text.as_str()).collect::<Vec<_>>(), ["Lon", "about / owl"]);
    let sampler = headers.sampler.as_ref().unwrap();
    assert_eq!((sampler.unity_note, sampler.loops[0].start, sampler.loops[0].end, sampler.loops[0].play_count), (60, 5, 90, 3));
    assert_eq!(headers.axml_bytes, Some(14));
    assert_eq!(headers.audio.as_ref().unwrap().frames, Some(100));
    assert_eq!(headers.chunks.len(), 11, "each chunk is named with its place, also the ones that are not read");
}

/// Makes an RF64 or BW64 file. `audio_size` is what `ds64` says of the audio.
fn large(form: &[u8; 4], audio_size: u64, with_sizes: bool) -> Vec<u8> {
    let mut sizes = Vec::new();
    for size in [0u64, audio_size, 100] {
        sizes.extend(size.to_le_bytes());
    }
    sizes.extend(1u32.to_le_bytes());
    sizes.extend(b"axml");
    sizes.extend(4u64.to_le_bytes());
    let unknown = |name: &[u8; 4], content: &[u8]| [name.as_slice(), &u32::MAX.to_le_bytes(), content].concat();
    let mut chunks = if with_sizes { vec![chunk(b"ds64", &sizes)] } else { vec![] };
    chunks.extend([format(1), unknown(b"data", &audio(3, 300)), unknown(b"axml", b"<a/>")]);
    let mut bytes = riff(&chunks);
    let file_size = bytes.len() as u64 - 8;
    bytes[..4].copy_from_slice(form);
    bytes[4..8].copy_from_slice(&u32::MAX.to_le_bytes());
    if with_sizes {
        bytes[20..28].copy_from_slice(&file_size.to_le_bytes());
    }
    bytes
}

#[test]
fn sizes_of_64_bits_are_read() {
    for (form, container) in [(b"RF64", Container::Rf64), (b"BW64", Container::Bw64)] {
        let headers = read(&large(form, 300, true));
        assert_eq!(headers.findings, []);
        assert_eq!((headers.container, headers.audio.as_ref().unwrap().bytes, headers.axml_bytes), (container, 300, Some(4)));
    }
}

#[test]
fn sizes_of_64_bits_that_lie_or_are_missing_are_severe() {
    for size in [301 + 12 + 1, u64::MAX, u64::MAX - 7] {
        let headers = read(&large(b"RF64", size, true));
        assert!(headers.findings.iter().any(|finding| finding.kind == FindingKind::AudioCutShort), "{size}: {:?}", headers.findings);
        assert!(headers.audio.unwrap().bytes <= headers.file_bytes);
    }
    assert!(read(&large(b"RF64", 0, false)).findings.iter().any(|finding| finding.kind == FindingKind::SizeMissing));
}

/// A file of 5 gigabytes that needs no room on the disk.
#[cfg(unix)]
#[test]
fn a_file_above_four_gigabytes_has_its_later_chunks_read() {
    use std::io::{Seek, SeekFrom, Write};
    let place = Place::new();
    let path = place.card().join("long.wav");
    let audio_bytes = 5_000_000_001u64 / 3 * 3;
    let mut bytes = large(b"RF64", audio_bytes, true);
    let audio_start = bytes.windows(4).position(|window| window == b"data").unwrap() + 8;
    bytes.truncate(audio_start);
    let mut file = std::fs::File::create_new(&path).unwrap();
    file.write_all(&bytes).unwrap();
    file.seek(SeekFrom::Start(audio_start as u64 + audio_bytes + audio_bytes % 2)).unwrap();
    file.write_all(&bext("after the audio", 0)).unwrap();
    let length = file.metadata().unwrap().len();
    let headers = read_headers(&mut std::fs::File::open(&path).unwrap(), length).unwrap();
    assert_eq!(headers.audio.unwrap().bytes, audio_bytes);
    assert_eq!(headers.bext.unwrap().description, "after the audio");
}

#[test]
fn letters_that_are_not_utf_8_are_read_as_latin_1() {
    let mut bytes = riff(&[bext("Caf_", 0), format(1), chunk(b"data", &audio(1, 30))]);
    let at = bytes.windows(4).position(|window| window == b"Caf_").unwrap() + 3;
    bytes[at] = 0xE9;
    assert_eq!(read(&bytes).bext.unwrap().description, "Café");
}
