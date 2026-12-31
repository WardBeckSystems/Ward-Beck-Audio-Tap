// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The blocks of the telephone's audio thread in a run that is the same each time: what goes on the receive flow and
//! what goes to the caller, compared with `tests/golden/recorded-blocks.json` (XTM.WBSps.ca#301).
//!
//! The test gives the clock (wbs-pass-proof `TestClock`), the caller and the send source. No line rings anywhere.
//!
//! A meant change of the sound: `WBS_GOLDEN_BLESS=1 cargo test -p wbs-phone recorded`, then commit the file.

use super::{queues, receive_flow, Worker, FLOW_RATE};
use crate::{lock, Call, State};
use serde_json::{json, Map, Value};
use std::time::Duration;
use wbs_pass_proof::{Noise, Recording, TestClock};

/// The time between two passes, and its frames at 48 kHz.
const STEP: Duration = Duration::from_millis(5);
const STEP_FRAMES: usize = FLOW_RATE / 200;
/// The passes in one packet of a call: 20 milliseconds.
const PACKET_PASSES: usize = 4;

/// The worker with a caller and a send source, driven by the test.
struct Room {
    worker: Worker,
    source: Noise,
    recording: Recording,
    pass: usize,
    /// The samples that went to the caller: their number and their digest (Fowler-Noll-Vo, 64 bits).
    sent: (usize, u64),
}

impl Room {
    /// Does `passes` recorded passes. The caller speaks a tone, one packet each 20 milliseconds.
    fn run(&mut self, passes: usize) {
        for _pass in 0..passes {
            TestClock::advance(STEP);
            self.source.write(STEP_FRAMES);
            if self.pass.is_multiple_of(PACKET_PASSES) {
                let mut line = queues(0);
                let length = line.call_rate / 50;
                let from = self.pass / PACKET_PASSES * length;
                let step = 400.0 * std::f32::consts::TAU / line.call_rate as f32;
                line.from_caller.push((from..from + length).map(|position| 0.3 * (position as f32 * step).sin()));
                let mut packet = vec![0.0; length];
                line.to_caller.pop(&mut packet);
                self.sent.0 += length;
                self.sent.1 = packet.iter().flat_map(|sample| sample.to_le_bytes()).fold(self.sent.1, |digest, byte| (digest ^ u64::from(byte)).wrapping_mul(0x100_0000_01b3));
            }
            self.pass += 1;
            self.worker.pass_at(TestClock::now());
            self.recording.take();
        }
    }

    fn result(&self) -> Value {
        json!({"flows": self.recording.digests(), "to the caller": format!("{} samples {:016x}", self.sent.0, self.sent.1), "left out": lock().lines[0].left_out})
    }
}

#[test]
fn the_recorded_blocks_are_the_same() {
    let _alone = crate::alone();
    TestClock::start_again();
    *lock() = State::default();
    {
        let mut state = lock();
        let line = &mut state.lines[0];
        line.settings.exchange = "exchange.invalid".into();
        line.settings.send = vec!["test-program".into(), receive_flow(0)];
        (line.call, line.on_air) = (Call::Connected, true);
    }
    let mut room = Room { worker: Worker::new(TestClock::now()), source: Noise::new("test-program", 2, 0.2), recording: Recording::new("wbs-telephone-"), pass: 0, sent: (0, 0xcbf2_9ce4_8422_2325) };
    // The clock stands still: the pass makes the flow and writes nothing.
    room.worker.pass_at(TestClock::now());
    room.recording.follow();
    let mut results = Map::new();
    room.run(200);
    results.insert("on air".into(), room.result());

    lock().lines[0].on_air = false;
    room.run(60);
    results.insert("off air".into(), room.result());

    (lock().lines[0].on_air, lock().lines[0].held) = (true, true);
    room.run(60);
    lock().lines[0].held = false;
    room.run(60);
    results.insert("held and back".into(), room.result());

    queues(0).set_rate(8_000);
    room.run(100);
    results.insert("a call of 8 kilohertz".into(), room.result());

    lock().lines[0].settings.exchange.clear();
    assert!(!room.worker.pass_at(TestClock::now()), "no line has an account");
    let golden = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/recorded-blocks.json");
    Recording::check(&golden, &Value::Object(results));
}
