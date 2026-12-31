// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A move there and back, the dry run, and what is refused.

use super::*;
use wbs_asset_catalogue::types::lifecycle::State;
use wbs_asset_catalogue::Declaration;

fn declared() -> Declaration {
    Declaration { by: "A. Person".into(), why: "it is finished".into() }
}

#[test]
fn a_moved_recording_has_all_its_files_and_the_old_ones_stay() {
    let bench = Bench::new();
    let cold = bench.tier("cold", Speed::Cold);
    let long = long_form(&recording(OTHER_ASSET, &[7; 3000]));
    for (name, asset, bytes) in [("take.wav", REAL_ASSET, REAL), ("long.wav", OTHER_ASSET, &long)] {
        let old = bench.record(name, asset, bytes);
        let moved = bench.go(asset, "cold", Purpose::Request);
        let new = cold.folder.join(asset).join(name);
        assert_eq!((moved.storage_move.state, moved.storage_move.to.as_deref().map(Path::new), moved.removed.len()), (MoveState::Done, Some(new.as_path()), 0), "{moved:?}");
        assert!(moved.storage_move.old_copy.unwrap().contains("switched off"));
        assert_eq!(bench.places(asset), [new.clone(), old.clone()]);
        [&old, &new].iter().for_each(|path| check_whole(path, bytes));
        let (then, now) = (old.metadata().unwrap(), new.metadata().unwrap());
        assert!(now.permissions().readonly() && then.modified().unwrap() == now.modified().unwrap());
        // The file itself says who it is, also at its new place.
        assert_eq!(bench.store().register_file(&new).unwrap()["uuid"], *asset);
        for name in names_in(new.parent().unwrap()) {
            assert_eq!(std::fs::read(new.with_file_name(&name)).unwrap(), std::fs::read(old.with_file_name(&name)).unwrap(), "{name}");
        }
    }
    assert_eq!(names_in(&cold.folder.join(REAL_ASSET)), FILES);
    bench.check_nothing_left(&cold);
}

#[test]
fn a_second_move_finds_the_copy_and_makes_no_other() {
    let bench = Bench::new();
    let cold = bench.tier("cold", Speed::Cold);
    let old = bench.record("take.wav", REAL_ASSET, REAL);
    bench.go(REAL_ASSET, "cold", Purpose::Request);
    bench.go(REAL_ASSET, "cold", Purpose::Request);
    assert_eq!(names_in(&cold.folder), [".wbs-storage-tier.json", REAL_ASSET]);
    // A sidecar that changed is another set: neither goes over the other.
    std::fs::write(old.with_file_name("take.wav.json"), "{}").unwrap();
    let moved = bench.go(REAL_ASSET, "cold", Purpose::Request);
    let second = cold.folder.join(format!("{REAL_ASSET}-2"));
    assert_eq!(moved.storage_move.to.as_deref().map(Path::new), Some(second.join("take.wav").as_path()));
    assert_eq!(std::fs::read_to_string(second.join("take.wav.json")).unwrap(), "{}");
    assert_ne!(std::fs::read_to_string(cold.folder.join(REAL_ASSET).join("take.wav.json")).unwrap(), "{}");
}

/// The EBUCore sidecar (#163) goes with its recording, and the catalogue goes on writing it at the new place.
#[test]
fn the_ebucore_sidecar_goes_along_and_follows_the_edits_there() {
    let bench = Bench::new();
    let cold = bench.tier("cold", Speed::Cold);
    let old = bench.record("take.wav", REAL_ASSET, REAL);
    let store = bench.store();
    store.set_takes_old_away(true).unwrap();
    store.set_profile("archive", &["titles".into()]).unwrap();
    store.set_sidecar_folder(&bench.folder, Some("archive")).unwrap();
    let write = |title: &str| {
        store.add(REAL_ASSET, "titles", &serde_json::json!({"kind": "main", "texts": [{"language": "en", "text": title}]}), &wbs_asset_catalogue::Edit::by_operator()).unwrap();
        while let Some(outcome) = store.run_sidecar().unwrap() {
            assert_eq!(outcome.state, "done", "{outcome:?}");
        }
    };
    write("Before the move");
    assert!(old.with_file_name("take.wav.ebucore.xml").exists());
    let moved = bench.go(REAL_ASSET, "cold", Purpose::Request);
    assert_eq!((moved.removed.len(), names_in(old.parent().unwrap()).len()), (5, 0));
    let beside = cold.folder.join(REAL_ASSET).join("take.wav.ebucore.xml");
    assert!(std::fs::read_to_string(&beside).unwrap().contains("Before the move"));
    write("After the move");
    assert!(std::fs::read_to_string(&beside).unwrap().contains("After the move"));
}

#[test]
fn a_recall_brings_it_back_and_the_slow_copy_stays() {
    let bench = Bench::new();
    let (hot, cold) = (bench.tier("hot", Speed::Hot), bench.tier("cold", Speed::Cold));
    let old = bench.record("take.wav", REAL_ASSET, REAL);
    bench.store().set_takes_old_away(true).unwrap();
    let moved = bench.go(REAL_ASSET, "cold", Purpose::Request);
    assert_eq!((moved.removed.len(), moved.storage_move.old_copy.as_deref()), (4, Some("taken away")));
    assert!(!old.exists() && names_in(old.parent().unwrap()).is_empty());
    let slow = cold.folder.join(REAL_ASSET).join("take.wav");
    assert_eq!(bench.places(REAL_ASSET), [slow.clone()]);
    // The disk is taken off: its mount point is there, and empty.
    let elsewhere = bench.folder.join("on a shelf");
    std::fs::rename(&cold.folder, &elsewhere).unwrap();
    std::fs::create_dir(&cold.folder).unwrap();
    let tiers = bench.store().storage_tiers().unwrap();
    let away = crate::away(&bench.places(REAL_ASSET), &tiers);
    assert_eq!(crate::Away::text(&away).as_deref(), Some("in tier cold, not connected"));
    let moved = bench.go(REAL_ASSET, "hot", Purpose::Recall);
    assert!(failure(&moved, MoveState::Failed).contains("in tier cold, not connected"));
    std::fs::remove_dir(&cold.folder).unwrap();
    std::fs::rename(&elsewhere, &cold.folder).unwrap();
    bench.store().retry_storage_move(&moved.storage_move.identifier).unwrap();
    let moved = bench.run().unwrap();
    let back = hot.folder.join(REAL_ASSET).join("take.wav");
    assert!(moved.storage_move.old_copy.unwrap().contains("a recall leaves"));
    assert_eq!(bench.places(REAL_ASSET), [slow.clone(), back.clone()]);
    [&slow, &back].iter().for_each(|path| check_whole(path, REAL));
    let mut places = bench.places(REAL_ASSET);
    crate::fastest_first(&mut places, &tiers);
    assert_eq!(places, [back, slow]);
}

#[test]
fn the_dry_run_says_what_and_why_and_changes_nothing() {
    let bench = Bench::new();
    let store = bench.store();
    let _cold = bench.tier("cold", Speed::Cold);
    let old = bench.record("take.wav", REAL_ASSET, REAL);
    store.register_asset(OTHER_ASSET).unwrap();
    for asset in [REAL_ASSET, OTHER_ASSET] {
        store.set_state(asset, State::Archived, &declared()).unwrap();
    }
    let plan = |guard: Guard, offset, limit| bench.mover(&store, guard, &shelf_of, &|_| {}).plan(offset, limit).unwrap();
    assert_eq!(plan(&free, 0, 10), crate::Plan::default(), "no rule, nothing moves");
    store.set_storage_tier_rule(State::Archived, Some("cold")).unwrap();
    let found = plan(&free, 0, 10);
    assert_eq!((found.count, found.moves.len(), plan(&free, 1, 10).moves.len(), plan(&free, 0, 1).moves.len()), (2, 2, 1, 1));
    let first = &found.moves[0];
    assert_eq!((&first.from, first.files.len(), first.blocked.as_deref(), first.old_copy_goes, first.bytes), (&Some(old.clone()), 4, None, false, found.bytes));
    assert!(first.why.starts_with("the state is archived since 2") && first.why.ends_with("the rule for it is the tier cold"), "{}", first.why);
    assert!(found.moves[1].blocked.as_deref().unwrap().contains("no other place"), "an asset with no file");
    store.set_takes_old_away(true).unwrap();
    assert!(plan(&free, 0, 1).moves[0].old_copy_goes);
    let held = plan(&|_| Err("it is under a hold".into()), 0, 1);
    assert_eq!((held.moves[0].old_copy_goes, held.moves[0].old_copy.as_str()), (false, "it stays: it is under a hold"));
    assert_eq!((bench.run(), names_in(&bench.folder.join("cold"))), (None, vec![".wbs-storage-tier.json".to_string()]), "a dry run and a rule move nothing");
    store.set_takes_old_away(false).unwrap();
    bench.go(REAL_ASSET, "cold", Purpose::Lifecycle);
    let after = plan(&free, 0, 10);
    assert_eq!((after.count, after.there_already), (1, 1));
    // Switched on later: only the old copy is left to do.
    store.set_takes_old_away(true).unwrap();
    assert!(plan(&free, 0, 10).moves[0].is_there);
    assert_eq!(bench.go(REAL_ASSET, "cold", Purpose::Lifecycle).removed.len(), 4);
    assert!(!old.exists());
}

#[test]
fn what_is_not_finished_or_not_itself_is_not_moved() {
    let bench = Bench::new();
    let cold = bench.tier("cold", Speed::Cold);
    let path = bench.record("take.wav", REAL_ASSET, REAL);
    let put = |bytes: &[u8]| {
        std::fs::remove_file(&path).unwrap();
        std::fs::write(&path, bytes).unwrap();
        bench.go(REAL_ASSET, "cold", Purpose::Request)
    };
    let mut unfinished = REAL.to_vec();
    let place = unfinished.windows(14).position(|part| part == b"<AUDIO_SHA256>").unwrap() + 14;
    unfinished[place..place + 64].fill(b' ');
    assert!(failure(&put(&unfinished), MoveState::Refused).contains("not finished"));
    let mut damaged = REAL.to_vec();
    *damaged.last_mut().unwrap() ^= 1;
    assert!(failure(&put(&damaged), MoveState::Refused).contains("damaged, and is not copied"));
    assert!(failure(&put(&recording(OTHER_ASSET, b"other!")), MoveState::Refused).contains("another asset"));
    assert!(failure(&put(&recording(REAL_ASSET, b"other!")), MoveState::Refused).contains("not that of the catalogue"));
    // The take goes on: its journal has no end.
    bench.write_journal(&path, &[REAL_ASSET], false);
    assert!(failure(&put(REAL), MoveState::Failed).contains("can still be running"));
    bench.write_journal(&path, &[OTHER_ASSET], false);
    assert_eq!(bench.go(REAL_ASSET, "cold", Purpose::Request).storage_move.files.len(), 3, "the journal of another recording is left where it is");
    bench.check_nothing_left(&cold);
}

/// The files that a program has open for writing are not copied.
#[test]
#[cfg(target_os = "linux")]
fn a_file_that_is_being_written_is_not_copied() {
    let bench = Bench::new();
    bench.tier("cold", Speed::Cold);
    let path = bench.record("take.wav", REAL_ASSET, REAL);
    let writer = std::fs::File::options().append(true).open(path.with_file_name("take.wav.json")).unwrap();
    let moved = bench.go(REAL_ASSET, "cold", Purpose::Request);
    assert!(failure(&moved, MoveState::Failed).contains("a program is writing it"));
    drop(writer);
    // A reader is no reason not to copy.
    let _reader = std::fs::File::open(&path).unwrap();
    bench.store().retry_storage_move(&moved.storage_move.identifier).unwrap();
    assert_eq!(bench.run().unwrap().storage_move.state, MoveState::Done);
}

#[test]
fn a_flac_copy_moves_too() {
    let bench = Bench::new();
    let cold = bench.tier("cold", Speed::Cold);
    let comments = [format!("FILE_UID={REAL_ASSET}"), format!("AUDIO_SHA256={}", sha256(b"decoded audio"))];
    let mut content = [0u32.to_le_bytes(), 2u32.to_le_bytes()].concat();
    comments.iter().for_each(|comment| content.extend([&(comment.len() as u32).to_le_bytes()[..], comment.as_bytes()].concat()));
    let mut bytes = b"fLaC\x84".to_vec();
    bytes.extend(&(content.len() as u32).to_be_bytes()[1..]);
    bytes.extend(content);
    bytes.extend(b"frames");
    bench.record("take.flac", REAL_ASSET, &bytes);
    let moved = bench.go(REAL_ASSET, "cold", Purpose::Request);
    assert_eq!(moved.storage_move.state, MoveState::Done, "{moved:?}");
    assert_eq!(std::fs::read(cold.folder.join(REAL_ASSET).join("take.flac")).unwrap(), bytes);
}
