// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The blocks that the receiver writes from datagrams that are the same each time, compared with
//! `tests/golden/recorded-blocks.json` (XTM.WBSps.ca#301).
//!
//! The test gives the clock (wbs-pass-proof `TestClock`) and sends the datagrams over the loopback.
//!
//! A meant change of the sound: `WBS_GOLDEN_BLESS=1 cargo test -p wbs-transport-stream-receiver recorded`, then commit
//! the file.

use super::{Doing, Worker, PAUSE, REST};
use crate::engine::tests::datagrams;
use serde_json::{json, Map, Value};
use std::net::UdpSocket;
use std::time::Duration;
use wbs_pass_proof::{Recording, TestClock};
use wbs_rackio::block_loop::BlockWorker;

/// The time of one datagram of seven packets at 8 megabit a second.
const STEP: Duration = Duration::from_micros(1316);
/// The datagrams until both flows run: the first block comes after about 400 milliseconds.
const NOT_COUNTED: usize = 350;

/// Gives an address of the loopback that nothing uses now.
fn free_address() -> String {
    UdpSocket::bind("127.0.0.1:0").and_then(|socket| socket.local_addr()).expect("a free port").to_string()
}

#[test]
fn the_recorded_blocks_are_the_same() {
    let _alone = super::alone();
    wbs_common::profile::set_unsaved(wbs_common::profile::Profile::Listen);
    TestClock::start_again();
    let mut worker = Worker::new(TestClock::now, TestClock::media_now);
    assert_eq!((worker.pass(), matches!(worker.doing, Doing::Off)), (REST, true), "off until an address is given");

    let (address, sender) = (free_address(), UdpSocket::bind("127.0.0.1:0").expect("a socket"));
    crate::post(&json!({"address": address, "enabled": true, "real_time_protocol": false, "buffer_milliseconds": 10, "offset_milliseconds": 200})).expect("the settings");
    let mut recording = Recording::new("wbs-transport-stream-");
    let mut results = Map::new();
    let mut heard = 0;
    for (number, datagram) in datagrams().into_iter().enumerate() {
        TestClock::advance(STEP);
        sender.send_to(&datagram, &address).expect("sent");
        heard += usize::from(worker.pass() == Duration::ZERO);
        // A new flow has its place from the clock of the computer until its next block: that block is not counted.
        if number < NOT_COUNTED {
            recording.skip();
        } else {
            recording.take();
        }
    }
    results.insert("a stream".into(), json!({"flows": recording.digests(), "passes with a datagram": heard, "status": told()}));
    for _quiet in 0..400 {
        TestClock::advance(STEP);
        assert_eq!(worker.pass(), PAUSE);
        recording.take();
    }
    results.insert("the stream ended".into(), json!({"flows": recording.digests(), "status": told()}));
    crate::post(&json!({"enabled": false})).expect("the settings");
    assert_eq!((worker.pass(), is_flow_registered()), (REST, false), "off: the flows are gone");
    let golden = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/recorded-blocks.json");
    Recording::check(&golden, &Value::Object(results));
}

/// Tells if a flow of the receiver is registered.
fn is_flow_registered() -> bool {
    wbs_mxl::registered_flows().iter().any(|flow| flow.flow_id.starts_with("wbs-transport-stream-"))
}

/// Gives what GET tells of the stream, as text.
fn told() -> String {
    let status = crate::status();
    ["online", "locked", "streams", "counters"].map(|part| status[part].to_string()).join(" ")
}

/// A socket that is refused is tried again after 20 rests, and at once after a change of the settings.
#[test]
fn a_refused_socket_is_tried_again() {
    let _alone = super::alone();
    let mut worker = Worker::new(TestClock::now, TestClock::media_now);
    worker.generation = Some(super::with(|state| state.generation));
    worker.doing = Doing::Refused(2);
    assert_eq!([worker.pass(), worker.pass()], [REST, REST]);
    assert!(matches!(worker.doing, Doing::Refused(0)));
    worker.pass();
    assert!(!matches!(worker.doing, Doing::Refused(0)), "it began again");
}
