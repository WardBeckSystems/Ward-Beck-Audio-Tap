// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Two players together, and the switch between them (WardBeckSystems/WBSps.ca-Site-building-tools#158).

use super::*;

/// Gives the position in the recording of each frame of a take of two tracks.
fn positions(frames: &[[f64; 2]]) -> Vec<u64> {
    frames.iter().map(|frame| (((frame[0] * 8_388_608.0).round() as i64 + (1 << 22)) / 4) as u64).collect()
}

#[test]
fn players_start_and_move_together_to_the_sample() {
    let (_, first) = record(2, 200_000);
    let (_, second) = record(2, 200_000);
    let mut rig = Rig::new();
    rig.load(1, &Request::recording(first));
    rig.bank.load(2, &Request::recording(second)).unwrap();
    rig.bank.seek(&[(1, 1_000), (2, 4_321)]).unwrap();
    rig.bank.compare(Some([1, 2])).unwrap();
    // Only the first one was read: neither starts.
    while rig.readings[0].step() != Step::Idle {}
    rig.bank.play(&[1, 2]).unwrap();
    rig.pass(10_000);
    assert_eq!((rig.player(1).state, rig.player(2).state), ("cueing", "cueing"));
    assert!(sounding(&rig.take(0)).is_empty());
    rig.forget();
    let together = |rig: &mut Rig, distance: u64| {
        rig.forget();
        rig.run(20_000);
        let (first, second) = (rig.take(0), rig.take(1));
        let start = first.iter().position(|frame| *frame != [0.0; 2]).unwrap();
        assert_eq!(second.iter().position(|frame| *frame != [0.0; 2]), Some(start), "both start at one sample");
        for (first, second) in positions(&first[start..]).iter().zip(positions(&second[start..])) {
            assert_eq!(first + distance, second);
        }
        let compare = rig.bank.status().compare.unwrap();
        assert_eq!((compare.aligned, compare.distance), (true, Some(distance as i64)));
    };
    together(&mut rig, 3_321);
    // Both are moved while they play.
    rig.bank.seek(&[(1, 90_000), (2, 90_000)]).unwrap();
    rig.pass(300);
    together(&mut rig, 0);
    assert_eq!((rig.player(1).late_samples, rig.player(2).late_samples), (0, 0));
    // One alone is moved.
    rig.bank.seek(&[(1, 90_000)]).unwrap();
    rig.run(10_000);
    assert!(!rig.bank.status().compare.unwrap().aligned);
    rig.bank.stop(&[1]).unwrap();
    assert!(reason(rig.bank.play(&[1, 2])).contains("play already"));
}

#[test]
fn players_loop_together() {
    let (_, first) = record(2, 200_000);
    let (_, second) = record(2, 200_000);
    let mut rig = Rig::new();
    rig.load(1, &Request::recording(first));
    rig.load(2, &Request::recording(second));
    rig.bank.play(&[1, 2]).unwrap();
    rig.run(10_000);
    rig.bank.set_loop(&[(1, Some((30_000, 41_000))), (2, Some((30_000, 41_000)))]).unwrap();
    rig.run(80_000);
    let (first, second) = (rig.take(0), rig.take(1));
    assert_same(&first, &second);
    assert!(positions(sounding(&first)).iter().all(|position| *position <= 41_000));
}

/// Both players have the same sound: any gap, doubling or shift in the switch would be another number.
#[test]
fn a_switch_has_no_gap() {
    let (_, identifier) = record(2, 300_000);
    let mut rig = Rig::new();
    rig.load(1, &Request::recording(identifier));
    rig.load(2, &Request::recording(identifier));
    rig.bank.compare(Some([1, 2])).unwrap();
    rig.run(1_000);
    rig.forget();
    rig.bank.play(&[1, 2]).unwrap();
    for chosen in [2, 1, 2, 1] {
        rig.run(9_000);
        rig.bank.choose(chosen).unwrap();
        // In the middle of the change before it.
        rig.run(200);
        rig.bank.choose(3 - chosen).unwrap();
    }
    rig.run(9_000);
    let (alone, compared) = (rig.take(0), rig.take(PLAYERS));
    assert_eq!(alone.len(), compared.len());
    let largest = alone.iter().zip(&compared).map(|(alone, compared)| (alone[0] - compared[0]).abs()).fold(0.0, f64::max);
    assert!(largest < 1e-12, "{largest}");
}

#[test]
fn a_switch_goes_from_one_sound_to_the_other_at_one_place() {
    let take = |level: i32| record_audio(2, &bytes_of(std::iter::repeat_n(level, 200_000))).1;
    let (loud, quiet) = (take(1 << 22), take(1 << 20));
    let mut rig = Rig::new();
    rig.load(1, &Request::recording(loud));
    rig.load(2, &Request::recording(quiet));
    rig.bank.compare(Some([1, 2])).unwrap();
    rig.bank.play(&[1, 2]).unwrap();
    rig.run(20_000);
    rig.forget();
    rig.bank.choose(2).unwrap();
    rig.run(2_000);
    let heard: Vec<f64> = rig.take(PLAYERS).iter().map(|frame| frame[0]).collect();
    assert_eq!((heard[0], heard[480], *heard.last().unwrap()), (0.5, 0.125, 0.125), "10 milliseconds");
    assert!(heard.is_sorted_by(|before, after| before >= after));
    assert_eq!(rig.bank.status().compare.unwrap().chosen, 2);
    assert!(reason(rig.bank.choose(3)).contains("not compared"));
    rig.bank.compare(None).unwrap();
    rig.run(1_000);
    rig.forget();
    rig.run(1_000);
    assert!(sounding(&rig.take(PLAYERS)).is_empty());
}

/// Two exports of one take have the time of day of their own first samples.
#[test]
fn two_files_are_aligned_by_their_timecode() {
    let (_, take) = record(2, 200_000);
    let export = |first: u64| -> Uuid {
        let made = wbs_sprockets::derive(json!({"uuid": take.to_string(), "make": "export", "first_sample": first}).as_object().unwrap()).unwrap();
        made["uuid"].as_str().unwrap().parse().unwrap()
    };
    let mut rig = Rig::new();
    rig.load(1, &Request::recording(export(1_000)));
    rig.load(2, &Request::recording(export(31_234)));
    assert!(reason(rig.bank.align([1, 2])).contains("player 2 starts later than where player 1 is"));
    rig.bank.seek(&[(1, 50_000)]).unwrap();
    rig.bank.align([1, 2]).unwrap();
    assert_eq!(rig.player(2).position, Some(50_000 + 1_000 - 31_234));
    rig.bank.play(&[1, 2]).unwrap();
    rig.run(20_000);
    let (first, second) = (rig.take(0), rig.take(1));
    assert!(sounding(&first).len() > 10_000);
    assert_same(&first, &second);
}
