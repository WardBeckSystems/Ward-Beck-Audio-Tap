// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! MATCH from the stored profile (WardBeckSystems/WBSps.ca-Site-building-tools#155). What comes out is measured again.

use super::*;
use crate::What;
use wbs_audio_profile::{profile_file, store_profile, Options};
use wbs_fault_detectors::matched::{measure_stereo, Levels, TARGET_LOUDNESS, TRUE_PEAK_CEILING};
use wbs_virtual_clips::{Clip, Piece, Source, SourceKind};

const SECONDS: u64 = 4;

/// A tone of 997 hertz with its peak at `level`, and short clicks of `peak` in it when that is another level.
fn tone(level: f64, peak: f64) -> (PathBuf, Uuid) {
    let frame = move |position: u64| {
        let sine = level * (std::f64::consts::TAU * 997.0 * position as f64 / 48_000.0).sin();
        ((if peak != level && position % 12_000 < 3 { peak } else { sine }) * 8_388_607.0) as i32
    };
    record_audio(2, &bytes_of((0..SECONDS * 48_000).flat_map(|position| [frame(position); 2])))
}

/// Measures the recording and stores its profile, as the background work does: one at a time.
///
/// Why: two tests with the same sound write the same file.
fn measure(path: &Path) {
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    store_profile(&bin().join("profiles"), &profile_file(path, &Options::default()).unwrap()).unwrap();
}

/// Plays `player` from its start and measures what comes out.
fn output(rig: &mut Rig, players: &[usize], place: usize) -> Levels {
    rig.run(1_000);
    rig.forget();
    rig.bank.play(players).unwrap();
    rig.run(SECONDS * 48_000 + 4_000);
    let heard = rig.take(place);
    let heard = sounding(&heard);
    measure_stereo(heard.len(), 48_000, |place| heard[place / 2][place % 2]).unwrap()
}

#[test]
fn a_loud_and_a_quiet_take_play_equally_loud() {
    let (loud, quiet) = (tone(0.7, 0.7), tone(0.03, 0.03));
    measure(&loud.0);
    measure(&quiet.0);
    let before = [&loud, &quiet].map(|take| std::fs::read(&take.0).unwrap());
    let mut rig = Rig::new();
    rig.load(1, &Request::recording(loud.1));
    rig.load(2, &Request::recording(quiet.1));
    assert!((rig.player(1).matching.on, rig.player(1).matching.state) == (false, "off"), "the first state is: as recorded");
    let plain = [output(&mut rig, &[1], 0), output(&mut rig, &[2], 1)];
    assert!(plain[0].loudness > plain[1].loudness + 20.0);
    rig.bank.set_match(&[1, 2], true).unwrap();
    for player in [1, 2] {
        let levels = output(&mut rig, &[player], player - 1);
        assert!((levels.loudness - TARGET_LOUDNESS).abs() < 0.1, "{levels:?}");
        let status = rig.player(player).matching;
        assert_eq!((status.on, status.state, status.held_by_peak, status.reason), (true, "matched", false, None));
        assert!((status.loudness.unwrap() - TARGET_LOUDNESS).abs() < 1e-9);
        assert!((status.gain_decibels - (TARGET_LOUDNESS - plain[player - 1].loudness)).abs() < 0.1);
    }
    assert!(before == [&loud, &quiet].map(|take| std::fs::read(&take.0).unwrap()), "no file is written");
}

#[test]
fn the_true_peak_holds_the_gain_and_the_comparison_takes_the_lower_loudness() {
    // Quiet, with hard peaks: it cannot reach the target.
    let (peaks, loud) = (tone(0.02, 0.6), tone(0.5, 0.5));
    measure(&peaks.0);
    measure(&loud.0);
    let mut rig = Rig::new();
    rig.load(1, &Request::recording(peaks.1));
    rig.load(2, &Request::recording(loud.1));
    rig.bank.set_match(&[1, 2], true).unwrap();
    let levels = output(&mut rig, &[1], 0);
    assert!(rig.player(1).matching.held_by_peak);
    assert!(levels.true_peak <= TRUE_PEAK_CEILING + 0.01 && levels.loudness < TARGET_LOUDNESS - 1.0, "{levels:?}");
    let alone = output(&mut rig, &[2], 1);
    assert!((alone.loudness - TARGET_LOUDNESS).abs() < 0.1);
    rig.bank.compare(Some([1, 2])).unwrap();
    assert!(rig.bank.status().compare.unwrap().equally_loud);
    let first = output(&mut rig, &[1, 2], PLAYERS);
    rig.bank.choose(2).unwrap();
    let second = output(&mut rig, &[1, 2], PLAYERS);
    assert!((first.loudness - second.loudness).abs() < 0.1, "{first:?} {second:?}");
    rig.bank.compare(None).unwrap();
    assert!((rig.player(2).matching.loudness.unwrap() - TARGET_LOUDNESS).abs() < 1e-9, "alone it has the target again");
}

#[test]
fn what_was_not_measured_plays_as_it_is_and_says_so() {
    let take = tone(0.5, 0.5);
    let mut rig = Rig::new();
    rig.bank.set_match(&[1], true).unwrap();
    assert_eq!(rig.player(1).matching.state, "empty");
    rig.load(1, &Request::recording(take.1));
    let levels = output(&mut rig, &[1], 0);
    assert!((levels.true_peak - 20.0 * 0.5f64.log10()).abs() < 0.1);
    let status = rig.player(1).matching;
    assert_eq!((status.on, status.state, status.gain_decibels, status.loudness), (true, "not measured", 0.0, None));
    assert!(status.reason.unwrap().contains("not measured yet"));
    // Compared with one that was: they are not called equally loud.
    let other = tone(0.1, 0.1);
    measure(&other.0);
    rig.load(2, &Request::recording(other.1));
    rig.bank.set_match(&[2], true).unwrap();
    rig.bank.compare(Some([1, 2])).unwrap();
    assert!(!rig.bank.status().compare.unwrap().equally_loud);
    // Measured now: the next load has it.
    measure(&take.0);
    rig.load(1, &Request::recording(take.1));
    assert_eq!(rig.player(1).matching.state, "matched");
}

#[test]
fn one_command_switches_it_off_while_it_plays_with_no_click() {
    let (path, take) = tone(0.05, 0.05);
    measure(&path);
    let mut rig = Rig::new();
    rig.load(1, &Request::recording(take));
    rig.bank.set_match(&[1], true).unwrap();
    rig.bank.play(&[1]).unwrap();
    rig.run(20_000);
    let gain = 10f64.powf(rig.player(1).matching.gain_decibels / 20.0);
    assert!(gain > 1.3, "{gain}");
    rig.bank.set_match(&[1], false).unwrap();
    rig.run(20_000);
    let status = rig.player(1).matching;
    assert_eq!((status.on, status.state, status.gain_decibels), (false, "off", 0.0));
    let heard = rig.take(0);
    let heard = sounding(&heard);
    let largest = |frames: &[[f64; 2]]| frames.iter().fold(0.0f64, |largest, frame| largest.max(frame[0].abs()));
    assert!((largest(&heard[1_000..10_000]) - 0.05 * gain).abs() < 1e-4);
    assert!((largest(&heard[heard.len() - 10_000..]) - 0.05).abs() < 1e-6, "exactly the recording again");
    // The steepest step of the tone itself.
    let steepest = 0.05 * gain * std::f64::consts::TAU * 997.0 / 48_000.0;
    assert!(heard.windows(2).all(|pair| (pair[1][0] - pair[0][0]).abs() < steepest * 1.05), "a click");
}

#[test]
fn the_stored_loudness_is_used_only_where_it_is_true() {
    let (path, take) = tone(0.05, 0.05);
    measure(&path);
    let piece = |first: u64, last: u64| Piece::new(Source::new(SourceKind::Asset, take, 48_000), first, last, vec![Some(1), Some(2)]);
    let clip = |pieces: Vec<Piece>| Request {
        what: What::Clip { clip: Box::new(Clip { uuid: Uuid::from_u128(3), name: None, sample_rate: 48_000, timecode_origin_samples: None, pieces, other: Default::default() }), nested: Vec::new() },
        ..Request::recording(take)
    };
    let mut rig = Rig::new();
    rig.bank.set_match(&[1], true).unwrap();
    rig.load(1, &Request::recording(take));
    let plain = rig.player(1).matching.gain_decibels;
    // A clip of one piece: the gain of the clip counts.
    rig.load(1, &clip(vec![Piece { gain_decibels: Some(-3.0), ..piece(0, 100_000) }]));
    assert!((rig.player(1).matching.gain_decibels - plain - 3.0).abs() < 1e-9);
    rig.load(1, &clip(vec![piece(0, 10_000), piece(0, 10_000)]));
    let status = rig.player(1).matching;
    assert!(status.state == "not measured" && status.reason.unwrap().contains("more than one piece"));
    rig.load(1, &Request { tracks: Some(vec![2]), ..Request::recording(take) });
    assert!(rig.player(1).matching.reason.unwrap().contains("these are others"));
}
