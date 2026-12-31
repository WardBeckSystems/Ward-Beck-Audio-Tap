// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The proof that a pass of the audio thread allocates nothing, frees nothing and opens no file
//! (WardBeckSystems/WBSps.ca-Site-building-tools#64), in each state and at each command.

use super::*;
use wbs_pass_proof::{watch, Counting, Found};

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Does 60 passes, watched, with the reading steps between them not watched.
fn watched(rig: &mut Rig, what: &str) {
    for pass in 0..60 {
        rig.read();
        NOW.set(NOW.get() + [480, 37, 1_024, 4_800][pass % 4]);
        let (audio, heard) = (&mut rig.audio, &mut rig.heard);
        let found = watch(|| {
            audio.pass(NOW.get(), heard);
        });
        assert_eq!(found, Found::NOTHING, "{what}, pass {pass}");
    }
}

#[test]
fn no_pass_allocates_frees_or_opens() {
    let (path, first) = record(2, 900_000);
    let (_, second) = record(2, 900_000);
    let mut rig = Rig::new();
    rig.heard.keeps = false;
    watched(&mut rig, "empty: the first pass too");
    rig.bank.load(1, &Request::recording(first)).unwrap();
    rig.bank.load(2, &Request::recording(second)).unwrap();
    watched(&mut rig, "loaded");
    rig.bank.compare(Some([1, 2])).unwrap();
    rig.bank.play(&[1, 2]).unwrap();
    watched(&mut rig, "playing");
    rig.bank.choose(2).unwrap();
    watched(&mut rig, "switched");
    for position in [100_000, 5, 300_000] {
        rig.bank.seek(&[(1, position), (2, position)]).unwrap();
        watched(&mut rig, "moved");
    }
    for looped in [Some((300_000, 310_000)), None, Some((200_000, 200_600))] {
        rig.bank.set_loop(&[(1, looped), (2, looped)]).unwrap();
        watched(&mut rig, "looped");
    }
    rig.bank.set_match(&[1, 2], true).unwrap();
    watched(&mut rig, "matched");
    rig.bank.stop(&[2]).unwrap();
    watched(&mut rig, "stopped");
    rig.bank.load(2, &Request::recording(first)).unwrap();
    watched(&mut rig, "loaded again");
    rig.bank.unload(2).unwrap();
    watched(&mut rig, "unloaded");
    rig.bank.set_loop(&[(1, None)]).unwrap();
    watched(&mut rig, "without a loop");
    rig.bank.seek(&[(1, 890_000)]).unwrap();
    watched(&mut rig, "at its end");
    assert_eq!(rig.player(1).state, "ended");
    rig.bank.seek(&[(1, 0)]).unwrap();
    rig.bank.play(&[1]).unwrap();
    watched(&mut rig, "from the start");
    unprotect(&path);
    std::fs::File::options().write(true).open(&path).unwrap().set_len(100).unwrap();
    for _ in 0..3 {
        watched(&mut rig, "with a broken file");
    }
    assert!(rig.player(1).late_samples > 0);
    NOW.set(NOW.get() + 1_000_000);
    watched(&mut rig, "after a stall");
}

/// While another thread holds the mail, a pass goes on without the orders.
#[test]
fn a_pass_does_not_wait_for_the_control() {
    let (_, identifier) = record(2, 100_000);
    let mut rig = Rig::new();
    rig.load(1, &Request::recording(identifier));
    rig.bank.play(&[1]).unwrap();
    rig.run(10_000);
    let bank = rig.bank.clone();
    let mail = bank.held_mail();
    rig.pass(5_000);
    drop(mail);
    let heard = rig.take(0);
    let heard = sounding(&heard);
    assert_same(heard, &stereo(0..heard.len() as u64));
    assert!(heard.len() > 11_000);
}
