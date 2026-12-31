// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The changeover end to end with no page and no host: two MXL (Media eXchange Layer) flows of test tone, the worker's passes, the output
//! flow and the tallies; and the video follow to a stand-in router.

use serde_json::{json, Value};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use wbs_changeover::picture::Prober;
use wbs_changeover::worker::Worker;
use wbs_changeover::OUTPUT_FLOW;
use wbs_mxl::{engine, MxlFlow};
use wbs_plugin::services::PictureProbe;

fn post(value: Value) {
    wbs_changeover::post(value.as_object().unwrap()).unwrap();
}

fn flow(id: &str) -> Arc<MxlFlow> {
    let directory = std::env::temp_dir().join(format!("wbs-changeover-{}", std::process::id()));
    let flow = Arc::new(MxlFlow::new(&directory.to_string_lossy(), "test", id, id, 48_000, 2, 480_000, 256, "rack"));
    flow.set_clock_locked(false);
    flow.birth();
    wbs_mxl::register_flow(flow.clone());
    flow
}

/// A stand-in VIDEO ROUTER that keeps what is posted to it.
struct Router;
static ROUTED: Mutex<Vec<Value>> = Mutex::new(Vec::new());

impl wbs_plugin::Plugin for Router {
    fn name(&self) -> &'static str {
        "vrouter"
    }
    fn post(&self, path: &str, body: &str) -> Option<wbs_plugin::RouteResult> {
        (path == "/api/vrouter").then(|| {
            ROUTED.lock().unwrap().push(serde_json::from_str(body).unwrap());
            Ok(wbs_plugin::json_reply(&json!({})))
        })
    }
}

/// Runs `milliseconds` in passes of 10 milliseconds: each writer that is on gives 480 frames of a 1 kilohertz tone.
fn run(worker: &mut Worker, at: &mut Instant, milliseconds: u64, writers: &[&MxlFlow]) {
    let tone: Vec<f64> = (0..480).map(|sample| 0.2 * (std::f64::consts::TAU * sample as f64 / 48.0).sin()).collect();
    for _ in 0..milliseconds / 10 {
        for writer in writers {
            wbs_mxl::write_planar(writer, &[tone.clone(), tone.clone()]);
        }
        *at += Duration::from_millis(10);
        worker.pass_at(*at);
        worker.look(*at); // the opener thread of the test
    }
}

fn tally(path: &str) -> Value {
    wbs_tally::value(&format!("changeover/{path}")).unwrap_or(Value::Null)
}

#[test]
fn a_lost_primary_is_changed_over_with_no_page() {
    // The rings of a test are in a folder of its own (wbs_log::test_folder), not in one that two programs share.
    std::env::remove_var("WBS_SHM_BASE");
    static ROUTER: Router = Router;
    wbs_plugin::register(&ROUTER);
    let (primary, secondary) = (flow("changeover-primary"), flow("changeover-secondary"));
    post(json!({"source": "primary", "audio": "changeover-primary", "video": "video-one"}));
    post(json!({"source": "secondary", "audio": "changeover-secondary", "video": "video-two"}));
    post(json!({"video_destination": "monitor", "return": "automatic", "return_hold_s": 1}));
    post(json!({"mode": "automatic"}));
    let mut follower = wbs_changeover::follow::Follower::default();
    let mut at = Instant::now();
    let mut worker = Worker::new(at);
    run(&mut worker, &mut at, 100, &[&primary, &secondary]);
    // The test's time runs faster than the clock: the output must not slip to the clock.
    let output = engine().flow(OUTPUT_FLOW).expect("the output flow");
    output.set_clock_locked(false);
    output.birth();
    run(&mut worker, &mut at, 1900, &[&primary, &secondary]);
    assert_eq!((tally("primary"), tally("secondary"), tally("alarm")), (json!(true), json!(false), json!(false)), "{}", wbs_changeover::status());

    // PRIMARY stops writing: LOST after 250 milliseconds of stall and 0.5 s of hold.
    run(&mut worker, &mut at, 1500, &[&secondary]);
    follower.step(at);
    assert_eq!((tally("secondary"), tally("primary/lost"), tally("alarm")), (json!(true), json!(true), json!(true)));
    let head = output.write_head();
    let last = output.read_planar((head + output.buffer_length - 480) % output.buffer_length, 480);
    assert!(last[0].iter().any(|sample| sample.abs() > 0.1), "SECONDARY's tone is on the output");
    assert_eq!(ROUTED.lock().unwrap().last().unwrap()["take"]["source"], "video-two");

    // PRIMARY is back: after the clear time and the return hold it is taken again.
    run(&mut worker, &mut at, 4000, &[&primary, &secondary]);
    follower.step(at);
    assert_eq!((tally("primary"), tally("primary/lost")), (json!(true), json!(false)), "{}", wbs_changeover::status());
    assert_eq!(ROUTED.lock().unwrap().last().unwrap()["take"]["source"], "video-one");

    // PRIMARY's picture goes black while its audio stays good: BLACK after its hold, SECONDARY is taken.
    let mut prober = Prober::new(at);
    let mut number = 0;
    let mut look = |prober: &mut Prober, worker: &mut Worker, at: &mut Instant, milliseconds: u64, black: &str| {
        for _ in 0..milliseconds / 100 {
            run(worker, at, 100, &[&primary, &secondary]);
            number += 1;
            prober.step(*at, true, &|id| Ok(PictureProbe { head: number, luma_percent: Some(if id == black { 0.0 } else { 40.0 }), fingerprint: number }));
        }
    };
    look(&mut prober, &mut worker, &mut at, 3000, "video-one");
    follower.step(at);
    assert_eq!((tally("secondary"), tally("primary/black"), tally("secondary/black")), (json!(true), json!(true), json!(false)), "{}", wbs_changeover::status());
    assert_eq!(ROUTED.lock().unwrap().last().unwrap()["take"]["source"], "video-two");
    look(&mut prober, &mut worker, &mut at, 4000, "");
    follower.step(at);
    assert_eq!((tally("primary"), tally("primary/black")), (json!(true), json!(false)), "{}", wbs_changeover::status());
    wbs_mxl::unregister_flow(OUTPUT_FLOW);
    output.close();
}
