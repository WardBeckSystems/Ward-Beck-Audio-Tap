// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The program is killed at each step of a move, and at any time. After each kill one whole copy is known, and the next start
//! finishes the move.
//!
//! The killed program is this test program once more, with the one test below that does the move.

use super::*;
use std::process::{Command, Stdio};
use std::time::Duration;

const FOLDER: &str = "STORAGE_TIERS_TEST_FOLDER";
const STEP: &str = "STORAGE_TIERS_TEST_STEP";
/// The most bytes that a file of the program may have.
const LIMIT: &str = "STORAGE_TIERS_TEST_LIMIT";

/// Does the next move in the folder that the environment names, and kills itself at the step that it names. Alone it does nothing.
#[test]
#[cfg(unix)]
fn the_killed_program() {
    let Some(folder) = std::env::var_os(FOLDER) else { return };
    let step: u64 = std::env::var(STEP).unwrap().parse().unwrap();
    if let Some(limit) = std::env::var(LIMIT).ok().and_then(|limit| limit.parse().ok()) {
        let limit = libc::rlimit { rlim_cur: limit, rlim_max: limit };
        // SAFETY: both calls are for this process alone. Without the signal the write gives an error.
        unsafe { assert!(libc::signal(libc::SIGXFSZ, libc::SIG_IGN) != libc::SIG_ERR && libc::setrlimit(libc::RLIMIT_FSIZE, &limit) == 0) };
    }
    let count = std::cell::Cell::new(0);
    Bench::at(folder.to_str().unwrap()).run_with(&free, &shelf_of, &|_| {
        if count.get() == step {
            // SAFETY: a signal to this process, which ends it at once.
            unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
        }
        count.set(count.get() + 1);
    });
}

#[cfg(unix)]
fn start(bench: &Bench, step: u64) -> std::process::Child {
    let program = std::env::current_exe().unwrap();
    Command::new(program).args(["--exact", "tests::interruptions::the_killed_program"]).env(FOLDER, &bench.folder).env(STEP, step.to_string()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap()
}

/// Checks that the catalogue knows a place with all the files, byte for byte.
fn check_one_whole_copy(bench: &Bench, bytes: &[u8], others: &[(String, Vec<u8>)]) {
    let is_whole = |place: &PathBuf| std::fs::read(place).is_ok_and(|found| found == bytes) && others.iter().all(|(name, content)| std::fs::read(place.with_file_name(name)).is_ok_and(|found| found == *content));
    let places = bench.places(REAL_ASSET);
    assert!(places.iter().any(is_whole), "no whole copy at {places:?}: {:?}", bench.store().storage_moves(1));
}

/// Goes on after the kill until nothing waits, and checks the end.
fn check_goes_on(bench: &Bench, cold: &StorageTier, bytes: &[u8], others: &[(String, Vec<u8>)]) {
    while bench.run().is_some() {}
    check_one_whole_copy(bench, bytes, others);
    let last = bench.store().storage_moves(1).unwrap().remove(0);
    assert_eq!((last.state, last.old_copy.as_deref()), (MoveState::Done, Some("taken away")), "{last:?}");
    assert_eq!(bench.places(REAL_ASSET), [cold.folder.join(REAL_ASSET).join("take.wav")]);
    assert_eq!((names_in(&cold.folder), names_in(&bench.folder.join("recordings"))), (vec![".wbs-storage-tier.json".into(), REAL_ASSET.into()], vec![]));
    assert_eq!(names_in(&cold.folder.join(REAL_ASSET)), FILES);
}

fn prepared(bytes: &[u8]) -> (Bench, StorageTier, Vec<(String, Vec<u8>)>) {
    let bench = Bench::new();
    let cold = bench.tier("cold", Speed::Cold);
    bench.store().set_takes_old_away(true).unwrap();
    let old = bench.record("take.wav", REAL_ASSET, bytes);
    let others = FILES.iter().filter(|name| **name != "take.wav").map(|name| (name.to_string(), std::fs::read(old.with_file_name(name)).unwrap())).collect();
    bench.store().queue_storage_move(REAL_ASSET, "cold", Purpose::Request).unwrap();
    (bench, cold, others)
}

#[test]
#[cfg(unix)]
fn a_kill_at_each_step_loses_nothing() {
    use std::os::unix::process::ExitStatusExt;
    let mut states = Vec::new();
    for step in 0..200 {
        let (bench, cold, others) = prepared(REAL);
        let status = start(&bench, step).wait().unwrap();
        check_one_whole_copy(&bench, REAL, &others);
        if status.success() {
            assert!(step > 30, "only {step} steps");
            for state in [MoveState::Copying, MoveState::Copied, MoveState::Removing] {
                assert!(states.contains(&state), "never killed while {state:?}");
            }
            return;
        }
        assert_eq!(status.signal(), Some(libc::SIGKILL));
        states.push(bench.store().storage_moves(1).unwrap()[0].state);
        check_goes_on(&bench, &cold, REAL, &others);
    }
    panic!("it never ended");
}

#[test]
#[cfg(unix)]
fn a_kill_at_any_time_loses_nothing() {
    let bytes = recording(REAL_ASSET, &long_audio());
    for round in 0..24u64 {
        let (bench, cold, others) = prepared(&bytes);
        let mut child = start(&bench, u64::MAX);
        std::thread::sleep(Duration::from_millis(5 + round * 17));
        let _ = child.kill();
        child.wait().unwrap();
        check_one_whole_copy(&bench, &bytes, &others);
        check_goes_on(&bench, &cold, &bytes, &others);
    }
}

/// Bytes that do not repeat soon, as the audio of a longer recording.
fn long_audio() -> Vec<u8> {
    (0..3_000_000u32).map(|place| (place.wrapping_mul(2_654_435_761) >> 24) as u8).collect()
}

#[test]
#[cfg(unix)]
fn a_write_that_the_system_refuses_loses_nothing() {
    let bytes = recording(REAL_ASSET, &long_audio());
    let (bench, cold, others) = prepared(&bytes);
    let status = Command::new(std::env::current_exe().unwrap()).args(["--exact", "tests::interruptions::the_killed_program"]).env(FOLDER, &bench.folder).env(STEP, u64::MAX.to_string()).env(LIMIT, "2000000").stdout(Stdio::null()).stderr(Stdio::null()).status().unwrap();
    assert!(status.success());
    let last = bench.store().storage_moves(1).unwrap().remove(0);
    assert!(last.state == MoveState::Failed && last.message.as_deref().unwrap().contains("cannot be written after"), "{last:?}");
    check_one_whole_copy(&bench, &bytes, &others);
    assert_eq!(names_in(&cold.folder), [".wbs-storage-tier.json"]);
    bench.store().retry_storage_move(&last.identifier).unwrap();
    check_goes_on(&bench, &cold, &bytes, &others);
}

/// On a real disk that is full. Run it with STORAGE_TIERS_TEST_SMALL_DISK=<a folder on an empty disk of 1 or 2 megabytes>.
#[test]
#[cfg(unix)]
#[ignore = "needs a small disk"]
fn a_real_full_disk_takes_nothing() {
    let small = PathBuf::from(std::env::var_os("STORAGE_TIERS_TEST_SMALL_DISK").expect("the folder of a small disk"));
    let bench = Bench::new();
    let bytes = recording(REAL_ASSET, &long_audio());
    let old = bench.record("take.wav", REAL_ASSET, &bytes);
    let tier = StorageTier { identifier: make_mark(&small).unwrap(), name: "small".into(), speed: Speed::Cold, folder: small.clone(), always_there: false, most_full_percent: None };
    bench.store().set_storage_tier(&tier).unwrap();
    let moved = bench.go(REAL_ASSET, "small", Purpose::Request);
    assert!(failure(&moved, MoveState::Failed).contains("it is full"));
    // Something else fills it after the look at the room.
    let ballast = |_: Step| {
        let _ = std::fs::write(small.join("ballast"), vec![1u8; 4_000_000]);
    };
    let half = recording(OTHER_ASSET, &long_audio()[..300_000]);
    bench.record("half.wav", OTHER_ASSET, &half);
    bench.store().queue_storage_move(OTHER_ASSET, "small", Purpose::Request).unwrap();
    assert!(failure(&bench.run_with(&free, &shelf_of, &ballast).unwrap(), MoveState::Failed).contains("tier small"));
    check_whole(&old, &bytes);
    assert!(!small.join(OTHER_ASSET).exists());
}
