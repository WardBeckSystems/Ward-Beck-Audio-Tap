// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Files that are silent, short, wide, faulty or damaged, and what goes around a measurement: targets, store, queue.

mod common;

use common::*;
use sha2::{Digest, Sha256};
use std::sync::mpsc::channel;
use wbs_audio_profile::*;

fn defaults() -> Options {
    Options::default()
}

#[test]
fn digital_silence_is_measured_and_has_no_loudness() {
    let profile = profile_of(&[vec![0.0; 240_000], vec![0.0; 240_000]], 48_000, None, &defaults());
    for name in ["sample_peak", "true_peak", "maximum_momentary", "maximum_short_term"] {
        assert!(matches!(profile.measure(name), Some(Reading::MinusInfinity { .. })), "{name}");
    }
    for name in ["integrated_loudness", "loudness_range", "phase_correlation", "lowest_phase_correlation", "missing_frames"] {
        assert!(not_measured(&profile, name), "{name}");
    }
    assert_eq!((value(&profile, "total_silence"), value(&profile, "lowest_presence"), value(&profile, "dc_offset"), value(&profile, "clipped_runs")), (5.0, 0.0, 0.0, 0.0));
    assert_eq!(profile.silences, [Stretch { start_frame: 0, frame_count: 240_000 }]);
    let text = serde_json::to_string(&profile).unwrap();
    assert!(text.contains(r#""true_peak":{"state":"minus_infinity","unit":"dBTP"}"#) && text.contains(r#""state":"not_measured","reason""#), "{text}");
}

#[test]
fn short_files_say_what_could_not_be_measured() {
    let measured = |seconds: f64| {
        let channel = tones(48_000, &[(seconds, -20.0)]);
        let profile = profile_of(&[channel.clone(), channel], 48_000, None, &defaults());
        ["sample_peak", "maximum_momentary", "integrated_loudness", "maximum_short_term", "loudness_range"].map(|name| !not_measured(&profile, name))
    };
    assert_eq!(measured(0.0), [false; 5]);
    assert_eq!(measured(0.001), [true, false, false, false, false]);
    assert_eq!(measured(0.399), [true, false, false, false, false]);
    assert_eq!(measured(0.4), [true, true, true, false, false]);
    assert_eq!(measured(2.99), [true, true, true, false, false]);
    assert_eq!(measured(3.0), [true; 5]);
}

#[test]
fn one_to_many_channels() {
    for channel_count in [1usize, 2, 3, 6, 16, 64] {
        let mut channels: Vec<Vec<f64>> = (0..channel_count).map(|index| tones(48_000, &[(4.0, -23.0 - index as f64 * 0.5)])).collect();
        channels[channel_count - 1].fill(0.0);
        let profile = profile_of(&channels, 48_000, None, &defaults());
        assert_eq!((profile.channels.len(), profile.file.channel_count), (channel_count, channel_count));
        assert_eq!(profile.channels[channel_count - 1].presence.value(), Some(0.0));
        assert_eq!(value(&profile, "lowest_presence"), 0.0);
        if channel_count > 1 {
            // One channel alone: 3 decibels under a stereo pair of the same level.
            assert!((profile.channels[0].integrated_loudness.value().unwrap() + 26.0).abs() < 0.1);
            assert_eq!(profile.channels[0].presence.value(), Some(1.0));
        }
        assert_eq!(not_measured(&profile, "integrated_loudness"), channel_count != 2, "{channel_count}: the layout is not guessed, and one silent channel has no loudness");
        assert_eq!(profile.file.layout_from == "not declared", channel_count > 2);
        // The caller can say what the file does not.
        if channel_count == 6 {
            let told = profile_of(&channels, 48_000, None, &Options { layout: Some(Layout::named("5.1").unwrap()), ..defaults() });
            assert!(!not_measured(&told, "integrated_loudness") && told.file.layout_from == "caller");
        }
    }
    let pair = [tones(48_000, &[(4.0, -23.0)]), tones(48_000, &[(4.0, -23.0)])];
    let separate = profile_of(&pair, 48_000, None, &Options { layout: Some(Layout::Separate), ..defaults() });
    assert!(not_measured(&separate, "integrated_loudness") && not_measured(&separate, "phase_correlation") && !not_measured(&separate, "true_peak"));
}

#[test]
fn clipping_offset_silence_and_presence_are_where_they_are() {
    let mut left = tones(48_000, &[(1.5, f64::NEG_INFINITY), (3.0, -6.0), (2.0, f64::NEG_INFINITY), (1.0, -6.0), (0.5, f64::NEG_INFINITY)]);
    let right = left.iter().map(|sample| sample * 0.5 + 0.001).collect::<Vec<_>>();
    left[100_000..100_005].fill(1.0);
    left[150_000..150_002].fill(1.0); // two samples are a legal peak
    left[200_000..200_003].fill(-1.0);
    let profile = profile_of_bytes(&wave_bytes(&[left, right], 48_000, Written::Integer24, None), &defaults()).unwrap();
    assert_eq!(profile.clipped, [Event { channel: 0, start_frame: 100_000, frame_count: 5 }, Event { channel: 0, start_frame: 200_000, frame_count: 3 }]);
    assert_eq!((value(&profile, "clipped_runs"), value(&profile, "longest_clipped_run")), (2.0, 5.0));
    assert_eq!((profile.channels[0].clipped_runs, profile.channels[1].clipped_runs), (2, 0));
    assert!((profile.channels[1].dc_offset.value().unwrap() - 0.001).abs() < 1e-5 && value(&profile, "dc_offset") >= 0.000_99);
    assert_eq!((value(&profile, "leading_silence"), value(&profile, "trailing_silence"), value(&profile, "longest_silence"), value(&profile, "total_silence")), (1.5, 0.5, 2.0, 4.0));
    assert_eq!(profile.silences.len(), 2, "half a second is too short for the list");
    assert!((profile.channels[0].presence.value().unwrap() - 0.5).abs() < 0.002);
}

#[test]
fn the_phase_of_a_stereo_pair() {
    let left: Vec<f64> = noise(48_000 * 4, 3).map(|sample| sample * 0.3).collect();
    let other: Vec<f64> = noise(48_000 * 4, 99).map(|sample| sample * 0.3).collect();
    let inverted: Vec<f64> = left.iter().map(|sample| -sample).collect();
    let half: Vec<f64> = left[..96_000].iter().chain(&inverted[96_000..]).copied().collect();
    let phase = |right: Vec<f64>| {
        let profile = profile_of(&[left.clone(), right], 48_000, None, &defaults());
        ["phase_correlation", "lowest_phase_correlation", "share_out_of_phase"].map(|name| value(&profile, name))
    };
    let near = |actual: [f64; 3], expected: [f64; 3]| assert!(actual.iter().zip(&expected).all(|(actual, expected)| (actual - expected).abs() < 0.05), "{actual:?} {expected:?}");
    near(phase(left.clone()), [1.0, 1.0, 0.0]);
    near(phase(inverted), [-1.0, -1.0, 1.0]);
    near(phase(half), [0.0, -1.0, 0.5]);
    assert!(phase(other)[0].abs() < 0.02);
}

#[test]
fn blocks_that_were_repeated_zeroed_or_lost() {
    let sound: Vec<f64> = noise(96_000, 11).map(|sample| sample * 0.5).collect();
    let mut left = sound.clone();
    left.splice(48_480..48_480, sound[48_000..48_480].to_vec());
    left.truncate(96_000);
    let mut right = sound.clone();
    right[30_000..30_480].fill(0.0);
    (right[29_999], right[30_480]) = (0.2, 0.2);
    let bytes = wave_bytes(&[left, right], 48_000, Written::Integer24, None);
    let profile = profile_of_bytes(&bytes, &Options { expected_frames: Some(96_480), ..defaults() }).unwrap();
    assert_eq!(profile.repeated_blocks, [Event { channel: 0, start_frame: 48_480, frame_count: 480 }]);
    assert_eq!(profile.zero_gaps, [Event { channel: 1, start_frame: 30_000, frame_count: 480 }]);
    assert_eq!((value(&profile, "repeated_blocks"), value(&profile, "zero_gaps"), value(&profile, "missing_frames")), (1.0, 1.0, 480.0));
    let blind = profile_of_bytes(&bytes, &Options { block_sizes: Vec::new(), ..defaults() }).unwrap();
    assert!(not_measured(&blind, "repeated_blocks") && not_measured(&blind, "zero_gaps") && not_measured(&blind, "missing_frames"));
    assert!(profile_of_bytes(&bytes, &Options { block_sizes: vec![0], ..defaults() }).is_err());
}

#[test]
fn a_damaged_file_is_measured_as_far_as_it_goes_and_fails() {
    let channel = tones(48_000, &[(5.0, -23.0)]);
    let whole = wave_bytes(&[channel.clone(), channel], 48_000, Written::Integer24, None);
    let options = Options { target: Some(Targets::delivered().named("EBU R 128").unwrap()), ..defaults() };
    let good = profile_of_bytes(&whole, &options).unwrap();
    assert!(good.damage.is_empty() && good.judgement.as_ref().unwrap().outcome == Outcome::Pass);
    let cut = profile_of_bytes(&whole[..whole.len() - 288_001], &options).unwrap();
    assert!(cut.damage[0].starts_with("cut short") && cut.file.frame_count == 5 * 48_000 - 48_001, "{:?} {}", cut.damage, cut.file.frame_count);
    assert_eq!(cut.judgement.unwrap().outcome, Outcome::Fail);
    assert!((value(&good, "integrated_loudness") + 23.0).abs() < 0.1);

    for (bytes, reason) in [(&b"RIFF"[..], "not a WAVE file"), (b"", "not a WAVE file"), (&whole[..60], "no audio in the file"), (b"RIFF\0\0\0\0WAVEdata\0\0\0\0", "no format before the audio")] {
        let error = profile_of_bytes(bytes, &options).unwrap_err();
        assert!(error.ends_with(reason), "{error}");
    }
    assert!(profile_file(std::path::Path::new("/no/such/file.wav"), &options).is_err() && profile_file(&std::env::temp_dir(), &options).is_err());

    let mut broken = tones(48_000, &[(5.0, -23.0)]);
    (broken[1_000], broken[2_000]) = (f64::NAN, f64::INFINITY);
    let profile = profile_of(&[broken], 48_000, None, &options);
    assert!(profile.damage[0].starts_with("2 samples are no number") && value(&profile, "invalid_samples") == 2.0 && value(&profile, "integrated_loudness").is_finite());
}

/// No header byte may stop the program: each one of a good file is changed in turn.
#[test]
fn no_changed_header_byte_stops_the_program() {
    let whole = wave_bytes(&[tones(8_000, &[(0.05, -20.0)])], 8_000, Written::Integer16, Some(4));
    let header = whole.windows(4).position(|bytes| bytes == b"data").unwrap() + 8;
    let folder = Folder::new();
    for place in 0..header {
        for new in [0u8, 1, 0x7F, 0xFF] {
            let mut bytes = whole.clone();
            bytes[place] = new;
            let _ = profile_file(&write(&folder, "changed.wav", &bytes), &defaults());
        }
    }
}

#[test]
fn long_file_forms_are_read() {
    let channel = tones(48_000, &[(1.0, -20.0)]);
    let plain = wave_bytes(std::slice::from_ref(&channel), 48_000, Written::Integer24, None);
    let expected = profile_of_bytes(&plain, &defaults()).unwrap();
    let audio_length = channel.len() * 3;
    let size_at = plain.windows(4).position(|bytes| bytes == b"data").unwrap() + 4;
    // A SPROCKETS file over 4 gigabytes: the size is not known.
    let mut unknown = plain.clone();
    unknown[size_at..size_at + 4].fill(0xFF);
    assert_eq!(profile_of_bytes(&unknown, &defaults()).unwrap(), expected);
    // RF64 and BW64: the size is in the ds64 chunk, and a chunk follows the audio.
    for name in [b"RF64", b"BW64"] {
        let mut long = name.to_vec();
        long.extend(b"\xFF\xFF\xFF\xFFWAVEds64\x1C\0\0\0");
        long.extend([0; 8]);
        long.extend((audio_length as u64).to_le_bytes());
        long.extend([0; 12]);
        long.extend(&unknown[12..]);
        long.extend(b"LIST\x04\0\0\0info");
        let profile = profile_of_bytes(&long, &defaults()).unwrap();
        assert_eq!(profile.file.container.as_bytes(), name);
        assert_eq!((&profile.measures, &profile.audio_sha256, profile.damage.len()), (&expected.measures, &expected.audio_sha256, 0));
    }
}

/// An RF64 file with the size of the audio in its ds64 chunk that `said` gives, and `after` behind the audio.
fn long_file(said: Option<u64>, channel: &[f64], after: &[u8]) -> Vec<u8> {
    let mut plain = wave_bytes(&[channel.to_vec()], 48_000, Written::Integer24, None);
    let size_at = plain.windows(4).position(|bytes| bytes == b"data").unwrap() + 4;
    plain[size_at..size_at + 4].fill(0xFF);
    let mut long = b"RF64\xFF\xFF\xFF\xFFWAVE".to_vec();
    if let Some(said) = said {
        long.extend(b"ds64\x1C\0\0\0");
        long.extend([0; 8]);
        long.extend(said.to_le_bytes());
        long.extend([0; 12]);
    }
    long.extend(&plain[12..]);
    long.extend(after);
    long
}

#[test]
fn a_missing_or_too_small_size_in_the_long_chunk_is_told_and_all_the_audio_is_measured() {
    let channel = tones(48_000, &[(1.0, -20.0)]);
    let right = channel.len() as u64 * 3;
    let expected = profile_of_bytes(&long_file(Some(right), &channel, b""), &defaults()).unwrap();
    assert!(expected.damage.is_empty() && expected.file.frame_count == 48_000);
    for (said, reason) in [(None, "does not say the size"), (Some(0), "says too little: 0 bytes"), (Some(right / 2), "says too little: 72000 bytes"), (Some(right - 9), "says too little"), (Some(right - 3), "says too little")] {
        let profile = profile_of_bytes(&long_file(said, &channel, b""), &defaults()).unwrap();
        assert!(profile.damage.len() == 1 && profile.damage[0].contains(reason), "{said:?}: {:?}", profile.damage);
        assert_eq!((&profile.measures, &profile.audio_sha256), (&expected.measures, &expected.audio_sha256), "{said:?}");
    }
    // Chunks after the audio are no audio, also when the last one was cut short.
    for after in [&b"LIST\x04\0\0\0infoabcd\x01\0\0\0x\0"[..], b"abcd\x01\0\0\0x\0abcd\xFF\0\0\0x", b"iXML\xFF\0\0\0<BW", b"\0"] {
        let profile = profile_of_bytes(&long_file(Some(right), &channel, after), &defaults()).unwrap();
        assert!(profile.damage.is_empty() && profile.audio_sha256 == expected.audio_sha256, "{after:?}: {:?}", profile.damage);
    }
}

#[test]
fn a_measurement_waits_goes_on_and_stops() {
    let folder = Folder::new();
    let path = write(&folder, "take.wav", &wave_bytes(&[tones(8_000, &[(4.0, -20.0)])], 8_000, Written::Integer16, None));
    let mut steps = [Step::Wait, Step::GoOn, Step::GoOn, Step::Wait, Step::Wait].into_iter();
    let waited = profile_file_in_turns(&path, &defaults(), &mut || steps.next().unwrap_or(Step::GoOn)).unwrap().unwrap();
    assert_eq!(waited, profile_file(&path, &defaults()).unwrap());
    let mut asked = 0;
    let stopped = profile_file_in_turns(&path, &defaults(), &mut || {
        asked += 1;
        if asked < 3 { Step::GoOn } else { Step::Stop }
    });
    assert_eq!((stopped, asked), (Ok(None), 3));
}

#[test]
fn every_way_to_write_samples_reads_the_same() {
    let channel = tones(48_000, &[(4.0, -20.0)]);
    for written in [Written::Integer16, Written::Integer24, Written::Float32] {
        let profile = profile_of_bytes(&wave_bytes(&[channel.clone(), channel.clone()], 48_000, written, None), &defaults()).unwrap();
        assert!((value(&profile, "integrated_loudness") + 20.0).abs() < 0.1 && (value(&profile, "sample_peak") + 20.0).abs() < 0.01);
    }
}

#[test]
fn the_file_is_not_changed_and_the_checksum_is_that_of_the_audio() {
    let folder = Folder::new();
    let channels = [tones(48_000, &[(1.0, -20.0)])];
    let path = write(&folder, "take.wav", &wave_bytes(&channels, 48_000, Written::Integer24, None));
    let mut permissions = std::fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(true);
    std::fs::set_permissions(&path, permissions).unwrap();
    let state = || (read(&path), std::fs::metadata(&path).unwrap().modified().unwrap(), std::fs::read_dir(&folder.0).unwrap().count());
    let before = state();
    let profile = profile_file(&path, &defaults()).unwrap();
    assert!(state() == before);
    let expected: String = Sha256::digest(audio_bytes(&channels, Written::Integer24)).iter().map(|byte| format!("{byte:02x}")).collect();
    assert_eq!(profile.audio_sha256, expected);
    assert_eq!((profile.tool.name.as_str(), profile.tool.version.as_str(), profile.is_current()), (TOOL_NAME, env!("CARGO_PKG_VERSION"), true));
    assert_eq!(profile.standards, STANDARDS);
}

#[test]
fn a_profile_is_stored_by_its_checksum() {
    let folder = Folder::new();
    let options = Options { target: Some(Targets::delivered().targets.remove(0)), ..defaults() };
    let profile = profile_of(&[tones(48_000, &[(4.0, -23.0)])], 48_000, None, &options);
    let store = folder.0.join("profiles");
    let path = store_profile(&store, &profile).unwrap();
    assert_eq!(path.file_stem().unwrap().to_str().unwrap(), profile.audio_sha256);
    assert_eq!(read_profile(&store, &profile.audio_sha256).unwrap().unwrap(), profile);
    assert_eq!(std::fs::read_dir(&store).unwrap().count(), 1);
    assert_eq!(read_profile(&store, &"0".repeat(64)), Ok(None));
    assert!(read_profile(&store, "../secret").is_err());
}

#[test]
fn an_edited_target_file_judges() {
    let folder = Folder::new();
    let path = write(&folder, "house.json", br#"{"targets": [{"name": "HOUSE", "source": "the house rules", "limits": [{"measure": "integrated_loudness", "pass": [-17, -15]}, {"measure": "missing_frames", "pass": [0, 0]}]}]}"#);
    let options = |expected_frames| Options { target: Some(Targets::read(&path).unwrap().named("HOUSE").unwrap()), expected_frames, ..defaults() };
    let channel = tones(48_000, &[(4.0, -16.0)]);
    let outcome = |expected_frames| profile_of(&[channel.clone(), channel.clone()], 48_000, None, &options(expected_frames)).judgement.unwrap().outcome;
    assert_eq!((outcome(None), outcome(Some(192_000)), outcome(Some(192_001))), (Outcome::Warn, Outcome::Pass, Outcome::Fail));
    assert!(Targets::read(&path).unwrap().named("EBU R 128").is_err());
}

#[test]
fn the_queue_does_one_file_after_the_other() {
    let folder = Folder::new();
    let (sender, results) = channel();
    let queue = ProfileQueue::start(Box::new(move |path, result| sender.send((path.to_path_buf(), result.is_ok(), std::thread::current().name().map(String::from))).unwrap())).unwrap();
    let files: Vec<_> = (0..4).map(|index| write(&folder, &format!("{index}.wav"), &if index == 1 { b"broken".to_vec() } else { wave_bytes(&[tones(48_000, &[(1.0, -20.0)])], 48_000, Written::Integer24, None) })).collect();
    files.iter().for_each(|path| queue.add(path.clone(), defaults()).unwrap());
    drop(queue);
    let done: Vec<_> = results.iter().collect();
    assert_eq!(done, files.iter().enumerate().map(|(index, path)| (path.clone(), index != 1, Some("audio-profile".to_string()))).collect::<Vec<_>>());
}

#[test]
fn the_command_line_prints_stores_and_gives_its_exit_code() {
    let folder = Folder::new();
    let good = write(&folder, "good.wav", &wave_bytes(&[tones(48_000, &[(4.0, -23.0)]), tones(48_000, &[(4.0, -23.0)])], 48_000, Written::Integer24, None));
    let mono = write(&folder, "mono.wav", &wave_bytes(&[tones(48_000, &[(4.0, -23.0)])], 48_000, Written::Integer24, None));
    let run = |arguments: &[&std::ffi::OsStr]| {
        let output = std::process::Command::new(env!("CARGO_BIN_EXE_wbs-audio-profile")).args(arguments).output().unwrap();
        (output.status.code().unwrap(), String::from_utf8(output.stdout).unwrap())
    };
    let (target, name, store, profiles) = ("--target".as_ref(), "EBU R 128".as_ref(), "--store".as_ref(), folder.0.join("profiles"));
    let (code, text) = run(&[target, name, store, profiles.as_ref(), good.as_ref()]);
    let profile: Profile = serde_json::from_str(&text).unwrap();
    assert_eq!((code, read_profile(&profiles, &profile.audio_sha256).unwrap()), (0, Some(profile)));
    assert_eq!(run(&[target, name, good.as_ref(), mono.as_ref()]).0, 4, "3 LU low");
    assert_eq!(run(&[mono.as_ref()]).0, 0, "not judged");
    assert_eq!(run(&["/no/such/file.wav".as_ref()]).0, 1);
    for wrong in [vec![], vec![target], vec![target, "NO SUCH".as_ref(), good.as_ref()], vec!["--loud".as_ref()], vec!["--layout".as_ref(), "quad".as_ref(), good.as_ref()]] {
        assert_eq!(run(&wrong).0, 2, "{wrong:?}");
    }
    assert_eq!(run(&["--print-targets".as_ref()]).1.trim(), serde_json::to_string_pretty(&Targets::delivered()).unwrap());
}
