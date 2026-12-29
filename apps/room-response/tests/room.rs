// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A whole measurement through real flows, with no host: the sweep flow is read by a pretend room that writes the
//! microphone flow (XTM.WBSps.ca#346). The rings are in a folder of their own, apart from any Tap on this computer.

use serde_json::{json, Value};
use std::sync::Arc;
use std::time::{Duration, Instant};

const RATE: usize = 48_000;

/// The pretend room: what the sweep flow says, half as loud, goes to the flow `microphone`.
fn room(directory: std::path::PathBuf) {
    std::thread::spawn(move || {
        let microphone = Arc::new(wbs_mxl::MxlFlow::new(&directory.join("shm").to_string_lossy(), &wbs_mxl::engine().domain_id(), "microphone", "microphone", RATE as u32, 1, RATE * wbs_rackio::RING_S, 256, "rack"));
        wbs_mxl::register_flow(microphone.clone());
        let mut source: Option<(wbs_rackio::Reader, usize)> = None;
        // silence first, so that the input is there when the measurement starts
        wbs_mxl::write_planar(&microphone, &[vec![0.0; 480]]);
        loop {
            if source.is_none() {
                source = wbs_rackio::Reader::open("wbs-room-sweep").and_then(|reader| reader.head().map(|head| (reader, head)));
                if source.is_none() {
                    wbs_mxl::write_planar(&microphone, &[vec![0.0; 240]]);
                }
            }
            if let Some((reader, cursor)) = &mut source {
                let length = reader.len();
                let count = reader.head().map_or(0, |head| (head + length - *cursor) % length).min(wbs_rackio::MAX_BLOCK);
                if count > 0 {
                    let heard: Vec<f64> = reader.read(*cursor, count)[0].iter().map(|&sample| 0.5 * f64::from(sample)).collect();
                    *cursor = (*cursor + count) % length;
                    wbs_mxl::write_planar(&microphone, &[heard]);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    });
}

fn wait_for(what: &str, done: impl Fn(&Value) -> bool) -> Value {
    let began = Instant::now();
    loop {
        let status = wbs_room_response::status();
        if done(&status) {
            return status;
        }
        assert!(began.elapsed() < Duration::from_secs(60) && status["state"] != "failed", "no {what}: {} {}", status["state"], status["error"]);
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn post(value: Value) {
    wbs_room_response::post(value.as_object().unwrap()).unwrap_or_else(|error| panic!("{value}: {error}"));
}

#[test]
fn a_measurement_goes_from_the_start_key_to_the_slices() {
    let folder = std::env::temp_dir().join(format!("wbs-room-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    std::env::set_var("WBS_LOG_FILE", folder.join("tap.log"));
    std::env::set_var("WBS_SHM_BASE", folder.join("shm"));
    wbs_room_response::plug();
    wbs_room_response::start();
    room(folder.clone());
    post(json!({"input": "microphone", "seconds": 2, "level_decibels": -24}));
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(wbs_room_response::status()["state"], "idle", "choosing starts nothing");
    post(json!({"start": true}));
    let status = wait_for("result", |status| status["state"] == "done");
    let result = &status["result"];
    println!("delay {} first {} later {} bass {}", result["delay_seconds"], result["full"][0], result["full"][30], result["bass"][0]);
    assert_eq!((result["full"].as_array().unwrap().len(), result["full"][0].as_array().unwrap().len()), (64, 120));
    // a flat path: the direct sound is strong across the band, and gone 300 milliseconds later
    let (first, later) = (result["full"][0][60].as_u64().unwrap(), result["full"][30][60].as_u64().unwrap());
    assert!(first > 220 && later + 80 < first, "{first} then {later}");
    println!("delay {} seconds", result["delay_seconds"]);
    let _ = std::fs::remove_dir_all(folder);
}
