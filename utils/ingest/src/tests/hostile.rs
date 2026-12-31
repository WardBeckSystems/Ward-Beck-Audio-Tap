// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Files that lie, and names and paths that try to leave their folder.

use super::*;
use crate::{read_headers, safe_name, waves_in, FindingKind, Headers, State};
use std::io::Cursor;

fn read(bytes: &[u8]) -> Headers {
    read_headers(&mut Cursor::new(bytes), bytes.len() as u64).unwrap()
}

fn kinds(bytes: &[u8]) -> Vec<FindingKind> {
    read(bytes).findings.iter().map(|finding| finding.kind).collect()
}

/// A good file with `extra` before the audio.
fn with(extra: Vec<u8>) -> Vec<u8> {
    riff(&[format(1), extra, chunk(b"data", &audio(1, 30))])
}

fn data() -> Vec<u8> {
    chunk(b"data", &audio(1, 30))
}

/// Changes the 32-bit size of the chunk `name`.
fn resize(mut bytes: Vec<u8>, name: &[u8; 4], size: u32) -> Vec<u8> {
    let at = bytes.windows(4).position(|window| window == name).unwrap() + 4;
    bytes[at..at + 4].copy_from_slice(&size.to_le_bytes());
    bytes
}

#[test]
fn a_fault_that_makes_the_audio_useless_is_severe() {
    use FindingKind::*;
    let mut no_channels = format(1);
    no_channels[10] = 0;
    let mut wrong_frame = format(2);
    wrong_frame[20] = 1;
    let cases: Vec<(&str, Vec<u8>, FindingKind)> = vec![
        ("nothing", vec![], NotWave),
        ("a text", b"this is no audio at all".to_vec(), NotWave),
        ("only the start", b"RIFF\x04\0\0\0WAVE".to_vec(), NoAudio),
        ("no format", riff(&[data()]), NoFormat),
        ("a short format", riff(&[chunk(b"fmt ", &[1, 0]), data()]), ImpossibleFormat),
        ("no channels", riff(&[no_channels, data()]), ImpossibleFormat),
        ("a frame that does not fit", riff(&[wrong_frame, data()]), ImpossibleFormat),
        ("no audio", riff(&[format(1)]), NoAudio),
        ("empty audio", riff(&[format(1), chunk(b"data", &[])]), NoAudio),
        ("audio that is cut short", resize(plain(1), b"data", 5000), AudioCutShort),
    ];
    for (what, bytes, kind) in cases {
        let headers = read(&bytes);
        assert!(headers.findings.iter().any(|finding| finding.kind == kind), "{what}: {:?}", headers.findings);
        assert!(!headers.severe().is_empty(), "{what}");
    }
}

#[test]
fn a_fault_beside_the_audio_is_told_and_is_not_severe() {
    use FindingKind::*;
    let count = u32::MAX.to_le_bytes();
    let long_tag = b"ID3\x03\0\0\x7F\x7F\x7F\x7FTIT2\x7F\xFF\xFF\xFF\0\0".to_vec();
    let cases: Vec<(&str, Vec<u8>, FindingKind)> = vec![
        ("bext", with(chunk(b"bext", &[7; 601])), Malformed),
        ("iXML that ends inside an element", with(chunk(b"iXML", b"<BWFXML><SCENE>1")), Malformed),
        ("iXML with a wrong end", with(chunk(b"iXML", b"<BWFXML></SCENE></BWFXML>")), Malformed),
        ("iXML with entities of its own", with(chunk(b"iXML", b"<!DOCTYPE a [<!ENTITY b \"bb\">]><BWFXML>&b;</BWFXML>")), Malformed),
        ("iXML that is no UTF-8", with(chunk(b"iXML", b"<BWFXML><NOTE>\xFF</NOTE></BWFXML>")), Malformed),
        ("iXML with a deep nest", with(chunk(b"iXML", "<A>".repeat(100_000).as_bytes())), Malformed),
        ("a cue count that lies", with(chunk(b"cue ", &count)), Malformed),
        ("a short cue", with(chunk(b"cue ", &[1])), Malformed),
        ("a loop count that lies", with(chunk(b"smpl", &[&[0; 28][..], &count, &[0; 4]].concat())), Malformed),
        ("a short LIST", with(chunk(b"LIST", b"ab")), Malformed),
        ("no ID3 tag", with(chunk(b"id3 ", b"none")), Malformed),
        ("an ID3 tag that is too long", with(chunk(b"id3 ", &long_tag)), Malformed),
        ("ds64 in a RIFF file", with(chunk(b"ds64", &[0xFF; 28])), Malformed),
        ("a second format", with(format(2)), SecondChunk),
        ("a second data chunk", with(data()), SecondChunk),
        ("a wrong file size", resize(plain(1), b"RIFF", 12), WrongFileSize),
        ("bytes that are no chunk", [plain(1), vec![1; 9]].concat(), TrailingBytes),
        ("an unknown size", resize(plain(1), b"data", u32::MAX), SizeUnknown),
        ("a last chunk that is cut", [plain(1), b"junk\xFF\xFF\0\0abc".to_vec()].concat(), ChunkCutShort),
        ("a million chunks", riff(&[plain(1)[12..].to_vec(), b"junk\0\0\0\0".repeat(1_000_000)]), TooManyChunks),
    ];
    for (what, bytes, kind) in cases {
        assert!(kinds(&bytes).contains(&kind), "{what}: {:?}", kinds(&bytes));
        assert_eq!(read(&bytes).severe(), Vec::<String>::new(), "{what}");
    }
}

/// Every place where a file can be cut, and every byte of the headers with another value: no panic, and never more audio
/// than there is.
#[test]
fn no_cut_and_no_wrong_byte_breaks_the_reader() {
    let list = [b"INFO".to_vec(), chunk(b"INAM", b"Name")].concat();
    let tag = b"ID3\x04\0\x40\0\0\0\x14\0\0\0\x06\0\0TIT2\0\0\0\x03\0\0\x03ab".to_vec();
    let whole = riff(&[bext("x", 2), format(1), ixml("<TRACK_LIST><TRACK><NAME>a&#65;</NAME></TRACK></TRACK_LIST>"), chunk(b"cue ", &[1; 28]), chunk(b"LIST", &list), chunk(b"smpl", &[1; 60]), chunk(b"id3 ", &tag), data()]);
    let mut large = whole.clone();
    large[..4].copy_from_slice(b"RF64");
    large.splice(12..12, chunk(b"ds64", &[1; 40]));
    for whole in [whole, large] {
        for length in 0..whole.len() {
            read(&whole[..length]);
        }
        for place in 0..whole.len() {
            for value in [0, 1, 0x7F, 0x80, 0xFF] {
                let mut changed = whole.clone();
                changed[place] = value;
                let headers = read(&changed);
                assert!(headers.audio.is_none_or(|audio| audio.start + audio.bytes <= changed.len() as u64));
            }
        }
    }
}

#[test]
fn a_name_cannot_leave_its_folder_or_hide() {
    for (name, safe) in [
        ("../../etc/passwd", "_.._etc_passwd"),
        ("..", "unnamed"),
        ("", "unnamed"),
        (".hidden.wav", "hidden.wav"),
        ("C:\\take.wav", "C__take.wav"),
        ("a\nb\0.wav", "a_b_.wav"),
        ("gpj\u{202e}vaw.wav", "gpj_vaw.wav"),
        ("NUL.wav", "_NUL.wav"),
        ("com1", "_com1"),
        ("Café 東京.WAV", "Café 東京.WAV"),
        ("end. . ", "end"),
    ] {
        assert_eq!(safe_name(name), safe, "{name:?}");
        assert_eq!(safe_name(&safe_name(name)), safe, "a safe name stays");
    }
    let long = safe_name(&format!("{}.wav", "é".repeat(300)));
    assert!(long.len() <= 200 && long.ends_with("é.wav"), "{long}");
}

#[test]
fn only_the_named_folders_are_read() {
    let place = Place::new();
    let store = place.store();
    let secret = place.0.join("secret.wav");
    std::fs::write(&secret, plain(1)).unwrap();
    let inside = place.store_folder().join("inside.wav");
    std::fs::write(&inside, plain(1)).unwrap();
    for path in [secret.clone(), place.card().join("../secret.wav"), PathBuf::from("secret.wav"), place.card(), inside] {
        assert!(matches!(place.import(&store, &path), Err(Failure::Refused(_))), "{}", path.display());
    }
    assert!(Store::open(&place.allowed(), &place.card(), 0).is_err(), "a source folder is no store");
    assert!(Allowed::new(vec!["card".into()], vec![]).is_err());
    assert!(Allowed::default().source(&secret).is_err(), "nothing is allowed until the owner names it");
}

#[cfg(unix)]
#[test]
fn links_and_pipes_are_not_followed() {
    use std::os::unix::fs::symlink;
    let place = Place::new();
    let store = place.store();
    let secret = place.0.join("secret.wav");
    std::fs::write(&secret, plain(1)).unwrap();
    symlink(&secret, place.card().join("link.wav")).unwrap();
    symlink(&place.0, place.card().join("folder")).unwrap();
    let pipe = place.card().join("pipe.wav");
    let name = std::ffi::CString::new(pipe.to_str().unwrap()).unwrap();
    // SAFETY: the text ends with a zero.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
    for path in [place.card().join("link.wav"), place.card().join("folder/secret.wav"), pipe] {
        assert!(matches!(place.import(&store, &path), Err(Failure::Refused(_))), "{}", path.display());
    }
    place.put("good.WAV", &plain(2));
    place.put("._good.WAV", b"what a Mac leaves on a card");
    place.put("notes.txt", b"no audio");
    assert_eq!(waves_in(&place.allowed(), &place.card()).unwrap(), [place.card().join("good.WAV")]);
    // A link in the place of the quarantine must not lead the files away.
    symlink(&place.0, place.store_folder().join("Quarantine")).unwrap();
    assert!(place.import(&store, &place.put("bad.wav", b"bad")).is_err());
    assert!(!place.0.join("bad.wav").exists());
}

#[test]
fn a_bad_file_goes_to_the_quarantine_with_its_reason_and_all_its_bytes() {
    let place = Place::new();
    let store = place.store();
    let bytes = resize(plain(1), b"data", 5000);
    let (record, path) = place.arrive(&store, &place.put("cut.wav", &bytes));
    assert_eq!((record.state, path.clone()), (State::Quarantined, place.store_folder().join("Quarantine/cut.wav")));
    assert!(record.reasons[0].contains("cut short"), "{:?}", record.reasons);
    assert_eq!(std::fs::read(path).unwrap(), bytes);
    assert_eq!((store.count(), place.stored()), (0, vec!["Quarantine".to_string()]));
    assert!(matches!(place.import(&store, &place.card().join("cut.wav")), Ok(Outcome::AlreadyThere { state: State::Quarantined, .. })));
}

/// A file with the name of the quarantine does not stand in the place of the folder.
#[test]
fn no_file_takes_the_name_of_the_quarantine() {
    let place = Place::new();
    let store = place.store();
    let good = place.put("quarantine", &riff(&[format(1), chunk(b"data", &audio(1, 300))]));
    let (record, path) = place.arrive(&store, &good);
    assert_eq!((record.state, path.file_name().unwrap().to_str()), (State::Imported, Some("quarantine (2)")));
    let bad = place.put("bad.wav", b"no recording at all");
    assert_eq!(place.arrive(&store, &bad).0.state, State::Quarantined);
}

/// The severe findings have a limit, and the first one always counts.
#[test]
fn the_findings_of_one_file_have_a_limit() {
    let mut headers = Headers::default();
    for kind in [FindingKind::TrailingBytes, FindingKind::NoAudio] {
        (0..5000).for_each(|number| headers.find(kind, format!("fault {number}")));
    }
    assert_eq!((headers.findings.len(), headers.severe().len()), (200, 100));
}
