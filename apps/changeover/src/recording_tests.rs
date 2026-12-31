// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The blocks of the changeover in a run that is the same each time, with noise in its sources: each sample, its place
//! and the state, compared with `tests/golden/recorded-blocks.json` (WardBeckSystems/WBSps.ca-Site-building-tools#64).
//!
//! The test gives the clock (wbs-pass-proof `TestClock`). A meant change of the sound: `WBS_GOLDEN_BLESS=1 cargo test -p
//! wbs-changeover recorded`, then commit the file. The whole recording: `WBS_RECORD_FILE=<file>`.

use super::Worker;
use crate::{lock, State, TEST_STATE};
use serde_json::{json, Map, Value};
use std::time::Duration;
use wbs_pass_proof::{Noise, Recording, TestClock};

/// The time between two passes, and its frames at 48 kHz.
const STEP: Duration = Duration::from_millis(5);
const STEP_FRAMES: usize = 240;
/// The width of each source of the test, by its number.
const WIDTHS: [usize; 4] = [2, 2, 6, 1];

/// Gives the name of source `source_index`.
pub(super) fn source_name(source_index: usize) -> String {
    format!("test-changeover-source-{}", source_index + 1)
}

/// The changeover with its sources, driven by the test.
pub(super) struct Studio {
    pub(super) worker: Worker,
    sources: Vec<Noise>,
    /// The sources that write.
    pub(super) runs: [bool; WIDTHS.len()],
    pub(super) recording: Recording,
    pass: usize,
}

impl Studio {
    /// Makes the changeover as new.
    pub(super) fn new() -> Studio {
        let revision = lock().revision;
        *lock() = State { revision: revision + 1, ..State::default() };
        let before = crate::clerk::output().take();
        if let Some(flow) = before {
            wbs_mxl::unregister_flow(&flow.flow_id);
            flow.close();
        }
        TestClock::start_again();
        let mut sources: Vec<Noise> = WIDTHS.iter().enumerate().map(|(source_index, width)| Noise::new(&source_name(source_index), *width, 0.3)).collect();
        sources.iter_mut().for_each(|source| source.write(4 * STEP_FRAMES)); // their places are the clock's
        Studio { worker: Worker::new(TestClock::now()), sources, runs: [true; WIDTHS.len()], recording: Recording::new("wbs-changeover-"), pass: 0 }
    }

    /// Sends one request, and lets the worker take it while the clock stands still.
    pub(super) fn post(&mut self, request: Value) {
        crate::post(request.as_object().expect("an object")).expect("a good request");
        self.settle();
    }

    pub(super) fn settle(&mut self) {
        for _look in 0..4 {
            self.worker.pass_at(TestClock::now());
            self.look();
            self.recording.follow();
        }
        self.worker.pass_at(TestClock::now());
        self.recording.take();
    }

    /// Does one look of the opener thread. Why: the test has no thread, so that each run is the same.
    pub(super) fn look(&mut self) {
        self.worker.look(TestClock::now());
    }

    /// Moves the clock one step on, and writes each source that runs.
    pub(super) fn feed(&mut self) {
        TestClock::advance(STEP);
        self.pass += 1;
        for (source_index, source) in self.sources.iter_mut().enumerate() {
            // Each source rests one pass in seven, another one each time, and gives its frames on the next.
            let place = (self.pass + source_index) % 7;
            if self.runs[source_index] && place != 0 {
                source.write(if place == 1 { 2 * STEP_FRAMES } else { STEP_FRAMES });
            }
        }
    }

    /// Does `passes` recorded passes.
    pub(super) fn run(&mut self, passes: usize) {
        for _pass in 0..passes {
            self.feed();
            self.worker.pass_at(TestClock::now());
            self.look();
            self.recording.take();
        }
    }

    /// Makes source `source_index` again, with `channels` channels, as its writer does.
    pub(super) fn make_again(&mut self, source_index: usize, channels: usize) {
        let before = std::mem::replace(&mut self.sources[source_index], Noise::new(&source_name(source_index), channels, 0.2));
        before.flow.close();
        self.sources[source_index].write(4 * STEP_FRAMES);
    }

    /// Gives the digest of the output until now, and GET /api/changeover as text, without the list of the flows.
    fn result(&self) -> Value {
        let mut status = crate::status();
        status["flows"] = Value::Null;
        json!({"flows": self.recording.digests(), "status": status.to_string()})
    }
}

#[test]
fn the_recorded_blocks_are_the_same() {
    let _alone = TEST_STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut results = Map::new();
    let mut studio = Studio::new();
    // PRIMARY comes last, so it is the clock.
    studio.post(json!({"source": "secondary", "audio": source_name(1)}));
    studio.post(json!({"source": "primary", "audio": source_name(0)}));
    studio.run(100);
    results.insert("primary".into(), studio.result());

    // Each transition, and a change of mind in the middle of one.
    studio.post(json!({"take": "secondary", "transition": "cut"}));
    studio.run(40);
    studio.post(json!({"take": "primary", "transition": "fade", "transition_s": 0.2}));
    studio.run(20);
    studio.post(json!({"take": "secondary"}));
    studio.run(60);
    studio.post(json!({"take": "primary", "transition": "crossfade", "transition_s": 0.3}));
    studio.run(90);
    results.insert("takes".into(), studio.result());

    // A mono SECONDARY feeds each channel; a wider PRIMARY makes the output wider.
    studio.post(json!({"source": "secondary", "audio": source_name(3)}));
    studio.post(json!({"take": "secondary"}));
    studio.run(100);
    studio.post(json!({"source": "primary", "audio": source_name(2)}));
    studio.post(json!({"take": "primary"}));
    studio.run(100);
    results.insert("six channels".into(), studio.result());

    // PRIMARY, which is the clock, stops: it goes down with no click, SECONDARY is taken by itself, and PRIMARY comes back by itself.
    studio.post(json!({"mode": "automatic", "return": "automatic", "return_hold_s": 1}));
    studio.runs[2] = false;
    studio.run(200);
    results.insert("primary lost".into(), studio.result());
    studio.runs[2] = true;
    studio.run(500);
    results.insert("primary back".into(), studio.result());

    // Both sources taken off: silence at the pace of the clock.
    studio.post(json!({"source": "primary", "audio": "not-there"}));
    studio.run(200);
    studio.post(json!({"source": "primary", "audio": ""}));
    studio.post(json!({"source": "secondary", "audio": ""}));
    studio.run(50);
    results.insert("no source".into(), studio.result());

    studio.recording.write_file();
    let golden = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/recorded-blocks.json");
    Recording::check(&golden, &Value::Object(results));
}
