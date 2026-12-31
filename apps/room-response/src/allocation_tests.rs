// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The proof that a warm pass of the room response allocates nothing, frees nothing and opens no file: with no take, and
//! in a take that records its input (WardBeckSystems/WBSps.ca-Site-building-tools#64).
//!
//! Not in the proof: the pass that starts a take (it opens the input and makes the sweep) and the pass that ends one (it
//! computes the response). They come once for each measurement, when a person asks for it.

use super::recording_tests::{alone, start, Room, STEP_FRAMES};
use super::{Worker, TAKE_PASS};
use crate::{lock, Stage, State, SWEEP_FLOW};
use wbs_pass_proof::{watch, Counting, Found, Noise, Recording, TestClock};

#[global_allocator]
static ALLOCATOR: Counting = Counting;

/// Checks `passes` passes, each by itself. The microphone writes between them, not counted.
fn check(room: &mut Room, passes: usize, when: &str) {
    for pass in 0..passes {
        TestClock::advance(TAKE_PASS);
        room.microphone.write(STEP_FRAMES);
        let found = watch(|| {
            room.worker.pass_at(TestClock::now());
        });
        assert_eq!(found, Found::NOTHING, "{when}, pass {pass}");
    }
}

#[test]
fn a_warm_pass_allocates_nothing_and_opens_no_file() {
    let _alone = alone();
    TestClock::start_again();
    *lock() = State::default();
    let mut room = Room { worker: Worker::new(TestClock::now()), microphone: Noise::new("test-microphone-proof", 1, 0.1), recording: Recording::new(SWEEP_FLOW) };
    room.recording.follow();
    room.run(20, true);
    check(&mut room, 100, "with no take");

    start(1);
    lock().input = "test-microphone-proof".into();
    // the take opens its input, hears it run and records its first blocks
    room.run(20, true);
    assert!(room.worker.take.as_ref().is_some_and(|take| take.cursor.is_some() && !take.recorded.is_empty()), "the take records");
    check(&mut room, 150, "in a take");
    assert_eq!(lock().stage, Stage::Running, "{}", lock().error);
    assert!(lock().progress > 0.0);

    lock().stage = Stage::Idle;
    room.run(2, true);
    check(&mut room, 50, "after the take was stopped");
}
