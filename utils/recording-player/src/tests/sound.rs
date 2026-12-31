// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Start, stop, seek and loop, to the sample.

use super::*;

fn part(identifier: Uuid, first: u64, last: u64) -> Request {
    Request { first_sample: Some(first), last_sample: Some(last), ..Request::recording(identifier) }
}

#[test]
fn a_part_is_heard_from_its_first_sample_to_its_last() {
    let (_, identifier) = record(2, 30_000);
    let mut rig = Rig::new();
    for (first, last) in [(0, 29_999), (12_345, 23_456), (777, 777), (29_000, 29_999)] {
        rig.load(1, &part(identifier, first, last));
        assert_eq!((rig.player(1).state, rig.player(1).position), ("stopped", Some(first)));
        rig.forget();
        rig.bank.play(&[1]).unwrap();
        rig.run(40_000);
        assert_same(sounding(&rig.take(0)), &stereo(first..=last));
        let player = rig.player(1);
        assert_eq!((player.state, player.position, player.late_samples), ("ended", Some(last + 1), 0));
        assert_eq!(player.samples_of_day, Some(48_000 * 3600));
        rig.bank.play(&[1]).unwrap();
        rig.run(40_000);
        assert_same(sounding(&rig.take(0)), &stereo(first..=last));
    }
}

#[test]
fn the_start_is_at_the_sample_that_was_told_to_the_audio_thread() {
    let (_, identifier) = record(2, 20_000);
    let mut rig = Rig::new();
    rig.load(1, &Request::recording(identifier));
    // The first block starts 10 milliseconds before the clock of the first pass, which is here.
    let origin = NOW.get();
    rig.pass(480);
    let ordered = NOW.get();
    rig.bank.play(&[1]).unwrap();
    rig.run(10_000);
    let silence = rig.take(0).iter().take_while(|frame| **frame == [0.0; 2]).count() as u64;
    assert_eq!(origin + silence, ordered + 48 * 60, "60 milliseconds after the order");
}

#[test]
fn one_track_goes_to_both_sides_and_tracks_can_be_named() {
    let (_, one) = record(1, 5_000);
    let (_, many) = record(5, 5_000);
    let mut rig = Rig::new();
    rig.load(1, &Request::recording(one));
    rig.load(2, &Request { tracks: Some(vec![5, 2]), ..Request::recording(many) });
    rig.load(3, &Request { tracks: Some(vec![3]), ..Request::recording(many) });
    rig.bank.play(&[1, 2, 3]).unwrap();
    rig.run(12_000);
    let expected = |left: usize, right: usize| (0..5_000).map(|position| [sample(left, position), sample(right, position)]).collect::<Vec<_>>();
    assert_same(sounding(&rig.take(0)), &expected(0, 0));
    assert_same(sounding(&rig.take(1)), &expected(4, 1));
    assert_same(sounding(&rig.take(2)), &expected(2, 2));
}

#[test]
fn a_stop_keeps_the_place_and_play_goes_on_from_there() {
    let (_, identifier) = record(2, 100_000);
    let mut rig = Rig::new();
    rig.load(1, &Request::recording(identifier));
    rig.bank.play(&[1]).unwrap();
    rig.run(20_000);
    rig.bank.stop(&[1]).unwrap();
    rig.run(5_000);
    let stopped = rig.player(1);
    let position = stopped.position.unwrap();
    assert_eq!(stopped.state, "stopped");
    let heard = rig.take(0);
    let heard = sounding(&heard);
    assert_same(&heard[..position as usize], &stereo(0..position));
    assert!(heard.len() as u64 <= position + 240, "the fade is 5 milliseconds");
    assert!(heard.last().unwrap()[0].abs() < 0.01, "and ends in silence");
    rig.bank.play(&[1]).unwrap();
    rig.run(10_000);
    let heard = rig.take(0);
    let heard = sounding(&heard);
    assert_same(heard, &stereo(position..position + heard.len() as u64));
    assert_eq!(rig.player(1).late_samples, 0);
}

#[test]
fn a_seek_is_exact_at_rest_and_while_it_plays() {
    let (_, identifier) = record(2, 300_000);
    let mut rig = Rig::new();
    rig.load(1, &Request::recording(identifier));
    rig.bank.seek(&[(1, 1_234)]).unwrap();
    assert_eq!((rig.player(1).state, rig.player(1).position), ("stopped", Some(1_234)));
    rig.run(1_000);
    assert!(sounding(&rig.take(0)).is_empty(), "a seek at rest starts nothing");
    rig.bank.play(&[1]).unwrap();
    for position in [250_001, 3, 100_000, 299_000] {
        rig.run(10_000);
        rig.bank.seek(&[(1, position)]).unwrap();
        // The fade of the old place.
        rig.pass(300);
        rig.forget();
        rig.pass(3_000);
        assert!(sounding(&rig.take(0)).is_empty(), "nothing of the old place is heard while the new one is read");
        rig.run(8_000);
        let heard = rig.take(0);
        let heard = sounding(&heard);
        assert!(heard.len() >= 1_000);
        assert_same(heard, &stereo(position..position + heard.len() as u64));
    }
    // At its end it does not play any more, so a seek starts nothing.
    rig.run(1_000);
    assert_eq!(rig.player(1).state, "ended");
    rig.bank.seek(&[(1, 0)]).unwrap();
    rig.run(1_000);
    assert_eq!((rig.player(1).state, rig.player(1).late_samples), ("stopped", 0));
    assert!(reason(rig.bank.seek(&[(1, 300_000)])).contains("not in 0 … 299999"));
}

#[test]
fn a_loop_turns_without_a_gap() {
    let (_, identifier) = record(2, 200_000);
    let mut rig = Rig::new();
    rig.load(1, &Request::recording(identifier));
    // Shorter than a chunk, about as long as one, and longer than the memory.
    for (first, last) in [(500, 1_010), (4_000, 5_023), (1_000, 199_000)] {
        rig.bank.stop(&[1]).unwrap();
        rig.run(1_000);
        rig.bank.set_loop(&[(1, Some((first, last)))]).unwrap();
        rig.bank.seek(&[(1, first - 100)]).unwrap();
        rig.forget();
        rig.bank.play(&[1]).unwrap();
        rig.run((last - first) * 2 + 12_000);
        let heard = rig.take(0);
        let heard = sounding(&heard);
        assert!(heard.len() as u64 > (last - first) * 2);
        assert_same(heard, &stereo((first - 100..first).chain((first..=last).cycle()).take(heard.len())));
        assert_eq!(rig.player(1).looped, Some([first, last]));
    }
    assert_eq!(rig.player(1).late_samples, 0);
}

#[test]
fn a_loop_is_set_and_ended_while_it_plays() {
    let (_, identifier) = record(2, 400_000);
    let mut rig = Rig::new();
    rig.load(1, &Request::recording(identifier));
    rig.bank.play(&[1]).unwrap();
    rig.run(30_000);
    rig.bank.set_loop(&[(1, Some((50_000, 70_000)))]).unwrap();
    rig.run(100_000);
    rig.bank.set_loop(&[(1, None)]).unwrap();
    rig.run(150_000);
    let heard = rig.take(0);
    let heard = sounding(&heard);
    let position = |frame: &[f64; 2]| (((frame[0] * 8_388_608.0) as i64 + (1 << 22)) / 4) as u64;
    let mut turns = 0;
    for (before, after) in heard.iter().zip(&heard[1..]) {
        assert_eq!(*before, stereo([position(before)])[0]);
        if (position(before), position(after)) == (70_000, 50_000) {
            turns += 1;
        } else {
            assert_eq!(position(after), position(before) + 1, "one sample after the other");
        }
    }
    assert!((3..=5).contains(&turns), "{turns}");
    assert!(position(heard.last().unwrap()) > 100_000, "it left the loop");
    // A loop that lies behind it: it goes to its start.
    rig.bank.set_loop(&[(1, Some((10_000, 20_000)))]).unwrap();
    rig.run(30_000);
    assert!((10_000..=20_000).contains(&rig.player(1).position.unwrap()));
    assert_eq!(rig.player(1).late_samples, 0);
    assert!(reason(rig.bank.set_loop(&[(1, Some((10_000, 10_100)))])).contains("480 samples or more"));
    assert!(reason(rig.bank.set_loop(&[(1, Some((10_000, 400_000)))])).contains("not in"));
}

#[test]
fn a_stall_of_the_audio_thread_loses_no_sample_of_the_recording() {
    let (_, identifier) = record(2, 100_000);
    let mut rig = Rig::new();
    rig.load(1, &Request::recording(identifier));
    rig.bank.play(&[1]).unwrap();
    rig.run(10_000);
    NOW.set(NOW.get() + 480_000);
    rig.run(10_000);
    NOW.set(NOW.get() - 48_000);
    rig.heard.next.fill(0);
    rig.run(10_000);
    let heard = rig.take(0);
    let heard = sounding(&heard);
    assert_same(heard, &stereo(0..heard.len() as u64));
    assert_eq!((rig.bank.status().stalls, rig.player(1).late_samples), (2, 0));
}

/// Each block ends at the present, however long the thread was held up: a ring moves a block that ends long before it.
#[test]
fn every_block_ends_at_the_present() {
    let (_, identifier) = record(2, 200_000);
    let mut rig = Rig::new();
    rig.load(1, &Request::recording(identifier));
    rig.bank.play(&[1]).unwrap();
    rig.run(10_000);
    for (held_up, stalls) in [(4_800, 0), (4_801, 1), (9_600, 2), (19_200, 3), (4_000, 3)] {
        NOW.set(NOW.get() + held_up);
        rig.audio.pass(NOW.get(), &mut rig.heard);
        assert!(rig.heard.next.iter().all(|end| *end == NOW.get()), "after {held_up}");
        assert_eq!(rig.bank.status().stalls, stalls, "after {held_up}");
        rig.run(3_000);
    }
    let heard = rig.take(0);
    let heard = sounding(&heard);
    assert_same(heard, &stereo(0..heard.len() as u64));
    assert_eq!(rig.player(1).late_samples, 0);
}

#[test]
fn a_new_load_and_an_unload_end_the_old_sound() {
    let (_, first) = record(2, 100_000);
    let (_, second) = record(2, 100_000);
    let mut rig = Rig::new();
    rig.load(1, &Request::recording(first));
    rig.bank.play(&[1]).unwrap();
    rig.run(10_000);
    rig.load(1, &Request::recording(second));
    assert_eq!(rig.player(1).state, "stopped");
    rig.run(1_000);
    rig.forget();
    rig.run(10_000);
    assert!(sounding(&rig.take(0)).is_empty());
    rig.bank.play(&[1]).unwrap();
    rig.run(5_000);
    rig.bank.unload(1).unwrap();
    rig.run(1_000);
    rig.forget();
    rig.run(5_000);
    assert!(sounding(&rig.take(0)).is_empty());
    assert_eq!((rig.player(1).state, rig.player(1).uuid), ("empty", None));
    assert!(reason(rig.bank.play(&[1])).contains("player 1 is empty"));
}
