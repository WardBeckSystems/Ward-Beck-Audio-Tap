// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The blocks of the sweep's flow and the samples that a take records, in a run that is the same each time, compared
//! with `tests/golden/recorded-blocks.json` (XTM.WBSps.ca#301).
//!
//! The test gives the clock (wbs-pass-proof `TestClock`) and the microphone (noise).
//!
//! A meant change of the sound: `WBS_GOLDEN_BLESS=1 cargo test -p wbs-room-response recorded`, then commit the file.

use super::{Worker, TAKE_PASS};
use crate::{lock, Stage, State, SWEEP_FLOW};
use serde_json::{json, Map, Value};
use wbs_pass_proof::{Noise, Recording, TestClock};

/// The frames of one pass of a take at 48 kHz.
pub(super) const STEP_FRAMES: usize = 240;

/// Gives one test at a time the one state of the measurement and the one sweep flow.
pub(super) fn alone() -> std::sync::MutexGuard<'static, ()> {
    static ALONE: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ALONE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The worker with its microphone, driven by the test.
pub(super) struct Room {
    pub(super) worker: Worker,
    pub(super) microphone: Noise,
    pub(super) recording: Recording,
}

impl Room {
    /// Does `passes` recorded passes. The microphone gives its samples when it `runs`.
    pub(super) fn run(&mut self, passes: usize, runs: bool) {
        for _pass in 0..passes {
            TestClock::advance(TAKE_PASS);
            if runs {
                self.microphone.write(STEP_FRAMES);
            }
            self.worker.pass_at(TestClock::now());
            self.recording.take();
        }
    }

    /// Gives the digests of the sweep's flow and of the recording of the take (Fowler-Noll-Vo, 64 bits), and the state.
    fn result(&self) -> Value {
        let recorded = self.worker.take.as_ref().map(|take| {
            let digest = take.recorded.iter().flat_map(|sample| sample.to_le_bytes()).fold(0xcbf2_9ce4_8422_2325_u64, |digest, byte| (digest ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3));
            format!("{} samples {digest:016x}", take.recorded.len())
        });
        let state = lock();
        json!({"flows": self.recording.digests(), "recorded": recorded, "progress": state.progress.to_string(), "stage": format!("{:?}", state.stage), "error": state.error})
    }
}

/// Starts the measurement `run`, as a request does.
pub(super) fn start(run: u64) {
    *lock() = State { input: "test-microphone".into(), seconds: 1.0, stage: Stage::Running, run, ..State::default() };
}

#[test]
fn the_recorded_blocks_are_the_same() {
    let _alone = alone();
    // another test of this process may have measured before
    *lock() = State::default();
    TestClock::start_again();
    let mut room = Room { worker: Worker::new(TestClock::now()), microphone: Noise::new("test-microphone", 1, 0.1), recording: Recording::new(SWEEP_FLOW) };
    room.recording.follow();
    let mut results = Map::new();
    room.run(20, true);
    results.insert("no take".into(), room.result());

    start(1);
    room.run(300, true);
    results.insert("a take".into(), room.result());

    lock().stage = Stage::Idle;
    room.run(20, true);
    results.insert("a take that was stopped".into(), room.result());

    // The microphone stops in the middle of a take.
    start(2);
    room.run(100, true);
    room.run(150, false);
    results.insert("a microphone that stopped".into(), room.result());

    let golden = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/recorded-blocks.json");
    Recording::check(&golden, &Value::Object(results));
}
