// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! When the old copy goes, and every reason for which it stays.

use super::*;
use wbs_asset_catalogue::Declaration;

/// A bench where old copies go, with one recording.
fn bench() -> (Bench, StorageTier, PathBuf) {
    let bench = Bench::new();
    let cold = bench.tier("cold", Speed::Cold);
    bench.store().set_takes_old_away(true).unwrap();
    let old = bench.record("take.wav", REAL_ASSET, REAL);
    (bench, cold, old)
}

/// Checks that the old copy is whole and that the move says why.
fn check_stays(bench: &Bench, old: &Path, moved: &Moved, reason: &str) {
    assert_eq!((moved.storage_move.state, moved.removed.len()), (MoveState::Done, 0), "{moved:?}");
    let told = moved.storage_move.old_copy.as_deref().unwrap();
    assert!(told.contains("it stays") && told.contains(reason), "{told}");
    check_whole(old, REAL);
    assert_eq!(names_in(old.parent().unwrap()), FILES);
    assert_eq!(bench.places(REAL_ASSET).len(), 2);
}

#[test]
fn a_hold_keeps_it_whoever_knows_it() {
    let (bench, _, old) = bench();
    let store = bench.store();
    let ask = |guard: Guard| {
        store.queue_storage_move(REAL_ASSET, "cold", Purpose::Request).unwrap();
        bench.run_with(guard, &shelf_of, &|_| {}).unwrap()
    };
    let gate = |question: &Question| {
        assert_eq!((question.uuid.as_deref(), question.path.as_deref()), (Some(REAL_ASSET), old.to_str()));
        Err("nobody can tell whether it is under a legal hold".to_string())
    };
    check_stays(&bench, &old, &ask(&gate), "nobody can tell");
    let who = Declaration { by: "A. Person".into(), why: "a dispute".into() };
    let hold = store.place_hold(REAL_ASSET, &who).unwrap();
    // The gate said yes, and the hold came after its answer.
    check_stays(&bench, &old, &ask(&free), &hold);
    store.lift_hold(&hold, &who, |_| Ok(())).unwrap();
    assert_eq!(ask(&free).removed.len(), 4);
}

#[test]
#[cfg(target_os = "linux")]
fn a_program_that_reads_it_keeps_it() {
    use std::os::fd::AsRawFd;
    let (bench, _, old) = bench();
    let reader = std::fs::File::open(&old).unwrap();
    check_stays(&bench, &old, &bench.go(REAL_ASSET, "cold", Purpose::Request), "a program has it open");
    // Also one that closed the file and has it in its memory.
    // SAFETY: the file is open and has more bytes than are asked for. Nothing reads the memory.
    let memory = unsafe { libc::mmap(std::ptr::null_mut(), 4096, libc::PROT_READ, libc::MAP_SHARED, reader.as_raw_fd(), 0) };
    assert_ne!(memory, libc::MAP_FAILED);
    drop(reader);
    check_stays(&bench, &old, &bench.go(REAL_ASSET, "cold", Purpose::Request), "a program has it open");
    // SAFETY: the memory from above.
    unsafe { libc::munmap(memory, 4096) };
    assert_eq!(bench.go(REAL_ASSET, "cold", Purpose::Request).removed.len(), 4);
}

/// Changes something at the moment when the catalogue has the new copy.
fn go_and_change(bench: &Bench, change: &dyn Fn()) -> Moved {
    bench.store().queue_storage_move(REAL_ASSET, "cold", Purpose::Request).unwrap();
    bench.run_with(&free, &shelf_of, &|step| if step == Step::Kept { change() }).unwrap()
}

#[test]
fn a_new_copy_that_is_not_whole_any_more_keeps_it() {
    let (bench, cold, old) = bench();
    let new = cold.folder.join(REAL_ASSET).join("take.wav");
    let damage = || {
        let mut bytes = REAL.to_vec();
        *bytes.last_mut().unwrap() ^= 1;
        std::fs::remove_file(&new).unwrap();
        std::fs::write(&new, bytes).unwrap();
    };
    check_stays(&bench, &old, &go_and_change(&bench, &damage), "the new copy is not whole: take.wav changed");
    // A copy that is not whole is never taken for one: the next move makes another set.
    let (bench, cold, old) = self::bench();
    let lose = || std::fs::rename(&cold.folder, bench.folder.join("gone")).unwrap();
    check_stays(&bench, &old, &go_and_change(&bench, &lose), "not connected");
}

#[test]
fn an_old_file_that_changed_or_a_switch_that_is_off_keeps_it() {
    let (bench, _, old) = bench();
    let touch = || std::fs::File::open(&old).unwrap().set_modified(std::time::SystemTime::UNIX_EPOCH).unwrap();
    check_stays(&bench, &old, &go_and_change(&bench, &touch), "it changed after it was copied");
    let switch_off = || bench.store().set_takes_old_away(false).unwrap();
    check_stays(&bench, &old, &go_and_change(&bench, &switch_off), "switched off");
}

#[test]
fn a_journal_that_another_recording_needs_stays() {
    let (bench, cold, old) = bench();
    bench.write_journal(&old, &[REAL_ASSET, OTHER_ASSET], true);
    let moved = bench.go(REAL_ASSET, "cold", Purpose::Request);
    assert_eq!((moved.removed.len(), names_in(old.parent().unwrap())), (3, vec!["take.edl.jsonl".to_string()]));
    assert!(moved.storage_move.old_copy.unwrap().contains("take.edl.jsonl: another recording needs it"));
    assert_eq!(names_in(&cold.folder.join(REAL_ASSET)), FILES);
    assert_eq!(bench.places(REAL_ASSET), [cold.folder.join(REAL_ASSET).join("take.wav")]);
}

#[test]
fn one_file_at_two_places_is_not_taken_away() {
    let (bench, cold, old) = bench();
    let new = cold.folder.join(REAL_ASSET);
    // As one disk that is connected at two places looks from here.
    std::fs::create_dir(&new).unwrap();
    FILES.iter().for_each(|name| std::fs::hard_link(old.with_file_name(name), new.join(name)).unwrap());
    check_stays(&bench, &old, &bench.go(REAL_ASSET, "cold", Purpose::Request), "the same file");
}
