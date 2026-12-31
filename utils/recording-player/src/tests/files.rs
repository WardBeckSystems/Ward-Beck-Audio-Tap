// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Which files are played, and which are refused with a reason.

use super::*;
use crate::wave::WaveFile;
use std::fs::OpenOptions;
use std::io::{Seek, SeekFrom, Write};

fn refused(rig: &Rig, request: &Request) -> String {
    reason(rig.bank.load(1, request))
}

/// Changes `bytes` at `place` of the file.
fn change(path: &Path, place: u64, bytes: &[u8]) {
    unprotect(path);
    let mut file = OpenOptions::new().write(true).open(path).unwrap();
    file.seek(SeekFrom::Start(place)).unwrap();
    file.write_all(bytes).unwrap();
}

fn place_of(path: &Path, text: &[u8]) -> u64 {
    std::fs::read(path).unwrap().windows(text.len()).position(|part| part == text).unwrap() as u64
}

#[test]
fn a_recording_that_does_not_fit_is_refused_with_the_reason() {
    let rig = Rig::new();
    let unknown = Uuid::from_u128(5);
    assert!(matches!(rig.bank.load(1, &Request::recording(unknown)), Err(Refused::NotFound(reason)) if reason.contains("no file with this identifier")));
    assert!(matches!(rig.bank.load(9, &Request::recording(unknown)), Err(Refused::NotFound(reason)) if reason.contains("no player 9")));

    let (path, identifier) = record(2, 1_000);
    let request = Request::recording(identifier);
    assert!(refused(&rig, &Request { first_sample: Some(10), last_sample: Some(1_000), ..request.clone() }).contains("not a part of 0 … 999"));
    assert!(refused(&rig, &Request { first_sample: Some(10), last_sample: Some(9), ..request.clone() }).contains("not a part of"));
    assert!(refused(&rig, &Request { tracks: Some(vec![3]), ..request.clone() }).contains("no track 3"));
    assert!(refused(&rig, &Request { tracks: Some(vec![]), ..request.clone() }).contains("name 1 … 2 tracks"));
    assert!(refused(&rig, &Request::recording(record(3, 1_000).1)).contains("3 tracks and the player has 2 channels; name the tracks"));

    // Another sample rate, in the format chunk.
    let rate = place_of(&path, b"fmt ") + 12;
    change(&path, rate, &44_100u32.to_le_bytes());
    assert!(refused(&rig, &request).contains("44100 samples a second and the bus has 48000"));
}

#[test]
fn a_recording_that_is_not_finished_is_refused() {
    let rig = Rig::new();
    let (path, identifier) = record(2, 1_000);
    let request = Request::recording(identifier);
    let checksum = place_of(&path, b"<AUDIO_SHA256>") + 14;
    change(&path, checksum, &[b' '; 64]);
    assert!(refused(&rig, &request).contains("not finished"));

    let (path, identifier) = record(2, 1_000);
    unprotect(&path);
    let length = std::fs::metadata(&path).unwrap().len();
    OpenOptions::new().write(true).open(&path).unwrap().set_len(length - 600).unwrap();
    assert!(refused(&rig, &Request::recording(identifier)).contains("cut short"));
}

#[test]
fn copies_of_one_recording_are_one_and_two_different_ones_are_refused() {
    let mut rig = Rig::new();
    let (path, identifier) = record(2, 1_000);
    let copy = path.with_file_name(format!("{}.wav", new_name("copy")));
    std::fs::copy(&path, &copy).unwrap();
    rig.load(1, &Request::recording(identifier));
    std::fs::remove_file(&copy).unwrap();
    // Another take that has its identifier.
    let (other, other_identifier) = record(2, 2_000);
    let place = place_of(&other, format!("<FILE_UID>{other_identifier}").as_bytes()) + 10;
    change(&other, place, identifier.to_string().as_bytes());
    assert!(refused(&rig, &Request::recording(identifier)).contains("two files have this identifier"));
    std::fs::remove_file(other).unwrap();
}

#[test]
fn audio_that_was_changed_before_the_load_is_found_when_it_is_asked() {
    let mut rig = Rig::new();
    let (path, identifier) = record(2, 100_000);
    let request = Request { check_audio: true, ..Request::recording(identifier) };
    rig.load(1, &request);
    assert!(rig.player(1).audio_checked);
    let length = std::fs::metadata(&path).unwrap().len();
    change(&path, length - 7, &[1, 2, 3]);
    assert!(refused(&rig, &request).contains("does not have the checksum"));
    rig.load(1, &Request::recording(identifier));
    assert!(!rig.player(1).audio_checked, "without the question the status says that nobody looked");
}

#[test]
fn a_flac_copy_is_refused_and_the_recording_is_played() {
    let mut rig = Rig::new();
    let (_, identifier) = record(2, 5_000);
    let made = wbs_sprockets::derive(json!({"uuid": identifier.to_string(), "make": "flac"}).as_object().unwrap()).unwrap();
    let copy: Uuid = made["files"][0]["uuid"].as_str().unwrap().parse().unwrap();
    assert!(refused(&rig, &Request::recording(copy)).contains("FLAC"));
    rig.load(1, &Request::recording(identifier));
}

/// Turns the header of a file into that of RF64, as SPROCKETS does when a file passes 4 gigabytes, and makes the file so
/// long. It has holes, so it takes no room on the disk.
fn make_long(path: &Path, frame_count: u64) -> u64 {
    let (audio, frame_size) = (place_of(path, b"data") + 8, 6);
    let size = frame_count * frame_size;
    let mut start = b"RF64\xff\xff\xff\xffWAVEds64\x1c\0\0\0".to_vec();
    for number in [audio + size - 8, size, frame_count] {
        start.extend(number.to_le_bytes());
    }
    change(path, 0, &start);
    change(path, audio - 4, &u32::MAX.to_le_bytes());
    OpenOptions::new().write(true).open(path).unwrap().set_len(audio + size).unwrap();
    audio
}

#[test]
fn a_recording_above_4_gigabytes_is_played_from_any_sample() {
    let mut rig = Rig::new();
    let (path, identifier) = record(2, 10);
    let frame_count = 800_000_000u64;
    let audio = make_long(&path, frame_count);
    assert!(std::fs::metadata(&path).unwrap().len() > 4 << 30);
    // The last second has sound.
    change(&path, audio + (frame_count - 48_000) * 6, &bytes_of((0..48_000).flat_map(|position| [whole(0, position), whole(1, position)])));
    rig.load(1, &Request::recording(identifier));
    assert_eq!(rig.player(1).last_sample, Some(frame_count - 1));
    rig.bank.seek(&[(1, frame_count - 40_000)]).unwrap();
    rig.bank.play(&[1]).unwrap();
    rig.run(50_000);
    assert_same(sounding(&rig.take(0)), &stereo(8_000..48_000));
    std::fs::remove_file(path).unwrap();
}

/// The same with a file that the SPROCKETS writer made itself. It writes 4.5 gigabytes, so it runs only when it is asked:
/// `cargo test -p wbs-recording-player --release -- --ignored`.
#[test]
#[ignore = "it writes 4.5 gigabytes"]
fn a_long_file_of_the_sprockets_writer_is_played() {
    let mut rig = Rig::new();
    let (source, identifier) = write_take(bin(), "long source", 2, &[0; 60]);
    let frame_count = 750_000_000u64;
    let audio = make_long(&source, frame_count);
    change(&source, audio + (frame_count - 48_000) * 6, &bytes_of((0..48_000).flat_map(|position| [whole(0, position), whole(1, position)])));
    // The checksum of the long audio, so that SPROCKETS takes it as finished and unchanged.
    let long = wbs_sprockets::read_identity(&source).unwrap();
    let checksum = wbs_sprockets::audio_checksum(&source, &long).unwrap();
    let place = place_in_start(&source, b"<AUDIO_SHA256>") + 14;
    change(&source, place, checksum.as_bytes());
    let made = wbs_sprockets::derive(json!({"uuid": identifier.to_string(), "make": "export"}).as_object().unwrap()).unwrap();
    std::fs::remove_file(source).unwrap();
    let path = PathBuf::from(made["path"].as_str().unwrap());
    let mut form = [0; 4];
    std::io::Read::read_exact(&mut std::fs::File::open(&path).unwrap(), &mut form).unwrap();
    assert_eq!(&form, b"RF64");
    rig.load(1, &Request { check_audio: true, ..Request::recording(made["uuid"].as_str().unwrap().parse().unwrap()) });
    rig.bank.seek(&[(1, frame_count - 40_000)]).unwrap();
    rig.bank.play(&[1]).unwrap();
    rig.run(50_000);
    assert_same(sounding(&rig.take(0)), &stereo(8_000..48_000));
    std::fs::remove_file(path).unwrap();
}

/// As `place_of`, without the whole file in memory.
fn place_in_start(path: &Path, text: &[u8]) -> u64 {
    let mut start = vec![0; 100_000];
    std::io::Read::read_exact(&mut std::fs::File::open(path).unwrap(), &mut start).unwrap();
    start.windows(text.len()).position(|part| part == text).unwrap() as u64
}

#[test]
fn every_coding_gives_the_same_half() {
    let file = |code: u16, bits: u16, audio: &[u8]| {
        let mut file = b"RIFF\0\0\0\0WAVEfmt \x10\0\0\0".to_vec();
        for number in [code, 1, 48_000u32 as u16, 0, 0, 0, bits / 8, bits] {
            file.extend(number.to_le_bytes());
        }
        file.extend(b"data");
        file.extend((audio.len() as u32).to_le_bytes());
        file.extend(audio);
        let path = bin().join(format!("{}.wav", new_name("coding")));
        std::fs::write(&path, file).unwrap();
        let mut frames = [9.0];
        WaveFile::open(&path).map(|file| { file.read(0, &mut Vec::new(), &mut frames).unwrap(); frames[0] })
    };
    assert_eq!(file(1, 8, &[192]), Ok(0.5));
    assert_eq!(file(1, 16, &[0, 0x40]), Ok(0.5));
    assert_eq!(file(1, 24, &[0, 0, 0xC0]), Ok(-0.5));
    assert_eq!(file(1, 32, &[0, 0, 0, 0x40]), Ok(0.5));
    assert_eq!(file(3, 32, &0.5f32.to_le_bytes()), Ok(0.5));
    assert_eq!(file(3, 32, &f32::NAN.to_le_bytes()), Ok(0.0));
    assert_eq!(file(3, 64, &0.5f64.to_le_bytes()), Ok(0.5));
    assert!(file(7, 8, &[0]).unwrap_err().contains("not read"));
}

#[test]
fn a_damaged_file_is_refused_and_never_a_panic() {
    let (path, _) = record(2, 200);
    let good = std::fs::read(&path).unwrap();
    let broken = bin().join(format!("{}.wav", new_name("broken")));
    let mut opened = 0;
    for place in 0..good.len() - 1_200 {
        for value in [0, 0x7F, 0xFF] {
            let mut bytes = good.clone();
            bytes[place] = value;
            std::fs::write(&broken, bytes).unwrap();
            opened += usize::from(WaveFile::open(&broken).is_ok());
        }
    }
    for length in (0..good.len()).step_by(7) {
        std::fs::write(&broken, &good[..length]).unwrap();
        assert!(WaveFile::open(&broken).is_err(), "cut at {length}");
    }
    assert!(opened > 0);
}
