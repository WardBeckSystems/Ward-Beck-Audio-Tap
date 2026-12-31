// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Files that disappear or change, slow disks and late reads: silence that is counted, and never other audio.

use super::*;
use std::sync::atomic::AtomicBool;
use std::time::Duration;

/// Plays 10000 samples of a new take, then does `harm` to its file. The memory then has four seconds.
fn harmed(frame_count: u64, harm: impl FnOnce(&Path)) -> (Rig, Uuid) {
    let (path, identifier) = record(2, frame_count);
    let mut rig = Rig::new();
    rig.load(1, &Request::recording(identifier));
    rig.bank.play(&[1]).unwrap();
    rig.run(10_000);
    unprotect(&path);
    harm(&path);
    (rig, identifier)
}

/// Each frame is the right one for its time, or silence. Gives the number of silent ones.
fn silent_or_right(heard: &[[f64; 2]], first: u64) -> u64 {
    let mut silent = 0;
    for (frame, expected) in heard.iter().zip(stereo(first..first + heard.len() as u64)) {
        silent += u64::from(*frame == [0.0; 2]);
        assert!(*frame == [0.0; 2] || *frame == expected, "{frame:?} is neither silence nor {expected:?}");
    }
    silent
}

#[test]
fn a_file_that_is_removed_plays_on_and_is_told() {
    let (mut rig, identifier) = harmed(400_000, |path| std::fs::remove_file(path).unwrap());
    std::thread::sleep(Duration::from_millis(1_050));
    rig.run(500_000);
    // The open file still has the audio: Windows does not let it be removed at all.
    assert_same(sounding(&rig.take(0)), &stereo(0..400_000));
    let player = rig.player(1);
    assert_eq!((player.state, player.late_samples, player.file_moved), ("ended", 0, true));
    assert!(matches!(rig.bank.load(1, &Request::recording(identifier)), Err(Refused::NotFound(_))));
}

#[test]
fn a_file_whose_audio_goes_away_gives_counted_silence() {
    let (mut rig, _) = harmed(400_000, |path| std::fs::File::options().write(true).open(path).unwrap().set_len(5_000).unwrap());
    rig.run(300_000);
    let player = rig.player(1);
    assert_eq!(player.state, "failed");
    assert!(player.error.unwrap().contains("changed"), "a shorter file is a changed one");
    let heard = rig.take(0);
    let start = heard.iter().position(|frame| *frame != [0.0; 2]).unwrap();
    assert_eq!(silent_or_right(&heard[start..], 0), player.late_samples);
    assert!(player.late_samples > 50_000, "{}", player.late_samples);
}

#[test]
fn a_file_that_changes_is_not_played_on() {
    let (mut rig, identifier) = harmed(400_000, |path| {
        std::thread::sleep(Duration::from_millis(20));
        let mut bytes = std::fs::read(path).unwrap();
        let length = bytes.len();
        bytes[length / 2..].fill(0x55);
        // Written in the same file, with the same length.
        std::io::Write::write_all(&mut std::fs::File::options().write(true).open(path).unwrap(), &bytes).unwrap();
    });
    rig.run(300_000);
    let player = rig.player(1);
    assert_eq!(player.state, "failed");
    assert!(player.error.unwrap().contains("changed while it was loaded"));
    let heard = rig.take(0);
    let start = heard.iter().position(|frame| *frame != [0.0; 2]).unwrap();
    assert!(silent_or_right(&heard[start..], 0) > 50_000);
    // It stays refused at each command, until it is loaded again.
    rig.bank.seek(&[(1, 100)]).unwrap();
    rig.run(20_000);
    assert_eq!(rig.player(1).state, "failed");
    rig.run(20_000);
    rig.forget();
    rig.run(20_000);
    assert!(sounding(&rig.take(0)).is_empty(), "nothing starts by itself");
    assert!(reason(rig.bank.load(1, &Request { check_audio: true, ..Request::recording(identifier) })).contains("checksum"));
}

/// The reading thread does nothing for a time that is longer than its memory.
#[test]
fn late_audio_is_silence_and_then_the_right_place_follows() {
    let (_, identifier) = record(2, 600_000);
    let mut rig = Rig::new();
    rig.load(1, &Request::recording(identifier));
    rig.bank.play(&[1]).unwrap();
    rig.run(10_000);
    rig.pass(250_000);
    rig.run(100_000);
    let heard = rig.take(0);
    let start = heard.iter().position(|frame| *frame != [0.0; 2]).unwrap();
    let silent = silent_or_right(&heard[start..], 0);
    assert_eq!(silent, rig.player(1).late_samples);
    assert!((40_000..80_000).contains(&silent), "{silent}");
    assert_same(&heard[heard.len() - 90_000..], &stereo((heard.len() - start - 90_000) as u64..(heard.len() - start) as u64));
    // A load counts from nothing.
    rig.load(1, &Request::recording(identifier));
    assert_eq!(rig.player(1).late_samples, 0);
}

/// Two players, one of them late: both are still together after it.
#[test]
fn a_late_player_stays_aligned() {
    let (_, first) = record(2, 600_000);
    let (_, second) = record(2, 600_000);
    let mut rig = Rig::new();
    rig.load(1, &Request::recording(first));
    rig.load(2, &Request::recording(second));
    rig.bank.play(&[1, 2]).unwrap();
    rig.run(10_000);
    for _ in 0..50 {
        while rig.readings[0].step() == Step::Read {}
        rig.pass(5_000);
    }
    rig.run(50_000);
    assert_eq!(rig.player(1).late_samples, 0);
    assert!(rig.player(2).late_samples > 40_000);
    rig.forget();
    rig.run(5_000);
    let (first, second) = (rig.take(0), rig.take(1));
    assert_same(&first, &second);
}

fn real_clock() -> u64 {
    static START: OnceLock<std::time::Instant> = OnceLock::new();
    80_000_000_000 + (START.get_or_init(std::time::Instant::now).elapsed().as_micros() * 48 / 1_000) as u64
}

/// The real threads and the real time, with a disk that needs `wait` for each chunk of 21 milliseconds. Gives what was heard
/// from the first sample on, and the status.
fn on_a_disk(wait: Duration, seconds: u64) -> (Vec<[f64; 2]>, PlayerStatus) {
    let (_, identifier) = record(2, 480_000);
    let (bank, mut audio) = Bank::new(settings(real_clock));
    *crate::mail::lock(&bank.before_read) = Some(Arc::new(move |_| std::thread::sleep(wait)));
    bank.start_reading().unwrap();
    let mut heard = Heard { places: vec![Vec::new(); PLAYERS + 1], next: vec![0; PLAYERS + 1], keeps: true };
    bank.load(1, &Request::recording(identifier)).unwrap();
    bank.play(&[1]).unwrap();
    let end = real_clock() + seconds * 48_000;
    while real_clock() < end {
        audio.pass(real_clock(), &mut heard);
        std::thread::sleep(Duration::from_millis(5));
    }
    let status = bank.status();
    bank.close();
    (heard.places.swap_remove(0), status.players[0].clone())
}

#[test]
fn a_disk_that_is_too_slow_gives_right_audio_and_counted_silence() {
    let (heard, player) = on_a_disk(Duration::from_millis(60), 4);
    let start = heard.iter().position(|frame| *frame != [0.0; 2]).unwrap();
    let silent = silent_or_right(&heard[start..], 0);
    assert_eq!(silent, player.late_samples);
    assert!(silent > 20_000 && silent < (heard.len() - start) as u64 * 9 / 10, "{silent} of {}", heard.len() - start);
}

#[test]
fn a_disk_that_is_slow_and_fast_enough_loses_nothing() {
    let (heard, player) = on_a_disk(Duration::from_millis(5), 2);
    let start = heard.iter().position(|frame| *frame != [0.0; 2]).unwrap();
    assert_eq!((silent_or_right(&heard[start..], 0), player.late_samples), (0, 0));
}

/// A disk that hangs in one read holds up only its own player, and no command.
#[test]
fn a_disk_that_hangs_holds_up_nobody_else() {
    let (_, hangs) = record(2, 480_000);
    let (_, plays) = record(2, 480_000);
    let (bank, mut audio) = Bank::new(settings(real_clock));
    let let_go = Arc::new(AtomicBool::new(false));
    let waits = let_go.clone();
    *crate::mail::lock(&bank.before_read) = Some(Arc::new(move |_| while !waits.load(Ordering::Acquire) { std::thread::sleep(Duration::from_millis(1)) }));
    bank.start_reading().unwrap();
    bank.load(1, &Request::recording(hangs)).unwrap();
    *crate::mail::lock(&bank.before_read) = None;
    bank.load(2, &Request::recording(plays)).unwrap();
    bank.play(&[1]).unwrap();
    bank.play(&[2]).unwrap();
    let mut heard = Heard { places: vec![Vec::new(); PLAYERS + 1], next: vec![0; PLAYERS + 1], keeps: true };
    let end = real_clock() + 24_000;
    while real_clock() < end {
        audio.pass(real_clock(), &mut heard);
        std::thread::sleep(Duration::from_millis(5));
    }
    let players = bank.status().players;
    assert_eq!((players[0].state, players[1].state, players[1].late_samples), ("cueing", "playing", 0));
    assert!(sounding(&heard.places[0]).is_empty());
    assert!(sounding(&heard.places[1]).len() > 10_000);
    let_go.store(true, Ordering::Release);
    bank.close();
}
