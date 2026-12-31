// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A whole measurement through real flows, with no host: the sweep flow is read by a pretend room that writes the
//! microphone flow (issue 346 of the XTM (Ward-Beck XTM console)). The rings are in the memory of this process, apart
//! from any Tap on this computer, and no sound device is used.

use serde_json::{json, Value};
use std::sync::atomic::{AtomicU32, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

const RATE: usize = 48_000;
/// What the pretend room does: `HALF` answers half as loud, `LOUD` clips the microphone, `GONE` writes nothing more,
/// `SKIPS` counts a gap in the microphone's ring at each block, as a writer does that was late.
static ROOM: AtomicU8 = AtomicU8::new(HALF);
const HALF: u8 = 0;
const LOUD: u8 = 1;
const GONE: u8 = 2;
const SKIPS: u8 = 3;
/// The loudest sample of the sweep flow since the last look, as the bits of an f32. Why: "it stopped" is read here.
static LOUDEST: AtomicU32 = AtomicU32::new(0);

/// How often the room has read the sweep flow up to its head. Why: a room that is held up still has old sound to
/// read, and "it is silent" would be a lie.
static CAUGHT_UP: AtomicU32 = AtomicU32::new(0);

/// Fails when the sweep still sounds: what is written from a moment after now on is silence.
fn assert_silent(why: &str) {
    let caught_up = || {
        let (from, began) = (CAUGHT_UP.load(Ordering::Relaxed), Instant::now());
        while CAUGHT_UP.load(Ordering::Relaxed).wrapping_sub(from) < 3 {
            assert!(began.elapsed() < Duration::from_secs(20), "the room reads nothing");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    std::thread::sleep(Duration::from_millis(200));
    caught_up();
    loudest();
    std::thread::sleep(Duration::from_millis(300));
    caught_up();
    assert_eq!(loudest(), 0.0, "{why}");
}

fn loudest() -> f32 {
    f32::from_bits(LOUDEST.swap(0, Ordering::Relaxed))
}

/// The pretend room: what the sweep flow says goes to the flow `microphone`.
fn room(directory: std::path::PathBuf) {
    std::thread::spawn(move || {
        let microphone = Arc::new(wbs_mxl::MxlFlow::new(&directory.join("no-folder/shm").to_string_lossy(), &wbs_mxl::engine().domain_id(), "microphone", "microphone", RATE as u32, 1, RATE * wbs_rackio::RING_SECONDS, 256, "rack"));
        wbs_mxl::register_flow(microphone.clone());
        let mut source: Option<(wbs_rackio::Reader, usize)> = None;
        loop {
            if source.is_none() {
                source = wbs_rackio::Reader::open("wbs-room-sweep").and_then(|reader| reader.head().map(|head| (reader, head)));
            }
            if let Some((reader, cursor)) = &mut source {
                let length = reader.ring_length();
                let waiting = reader.head().map_or(0, |head| (head + length - *cursor) % length);
                let count = waiting.min(wbs_rackio::MAXIMUM_BLOCK);
                if count > 0 {
                    let sweep = reader.read(*cursor, count).remove(0);
                    *cursor = (*cursor + count) % length;
                    let peak = sweep.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs()));
                    LOUDEST.fetch_max(peak.to_bits(), Ordering::Relaxed);
                    let gain = if ROOM.load(Ordering::Relaxed) == LOUD { 1000.0 } else { 0.5 };
                    if ROOM.load(Ordering::Relaxed) == SKIPS {
                        microphone.count_underrun();
                    }
                    if ROOM.load(Ordering::Relaxed) != GONE {
                        wbs_mxl::write_planar(&microphone, &[sweep.iter().map(|&sample| (gain * f64::from(sample)).clamp(-1.0, 1.0)).collect()]);
                    }
                }
                if count == waiting {
                    CAUGHT_UP.fetch_add(1, Ordering::Relaxed);
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    });
}

/// Waits until the run is over, done or failed.
fn wait_for_the_end() -> Value {
    let began = Instant::now();
    loop {
        let status = wbs_room_response::status();
        if status["state"] == "done" || status["state"] == "failed" {
            return status;
        }
        assert!(began.elapsed() < Duration::from_secs(60), "no end: {} {}", status["state"], status["error"]);
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// Tells if a run ended because this computer was too busy and held a thread of the test up. Why: that refusal is right,
/// and the run is made again.
fn held_up(status: &Value) -> bool {
    status["error"].as_str().is_some_and(|error| error.contains("not in one piece") || error.contains("the input stopped"))
}

/// Gives the first run of `run` that was not held up.
fn again_when_held_up(run: impl Fn() -> Value) -> Value {
    (0..30).map(|_| run()).find(|status| !held_up(status)).expect("this computer is too busy for a sweep")
}

fn post(value: Value) {
    wbs_room_response::post(value.as_object().unwrap()).unwrap_or_else(|error| panic!("{value}: {error}"));
}

/// Starts a sweep, breaks the room when the sweep is heard, and gives the state at the end. Fails when the sweep goes on
/// sounding.
fn broken_run(room_does: u8, seconds: u32) -> Value {
    ROOM.store(HALF, Ordering::Relaxed);
    loudest();
    post(json!({"start": true, "seconds": seconds}));
    let began = Instant::now();
    while loudest() < 0.01 && wbs_room_response::status()["state"] == "running" {
        assert!(began.elapsed() < Duration::from_secs(20), "the sweep never sounded");
        std::thread::sleep(Duration::from_millis(20));
    }
    ROOM.store(room_does, Ordering::Relaxed);
    let status = wait_for_the_end();
    assert_silent(&format!("the sweep goes on after: {}", status["error"]));
    status
}

#[test]
fn a_measurement_goes_from_the_start_key_to_the_slices_and_any_error_stops_the_sweep() {
    let folder = std::env::temp_dir().join(format!("wbs-room-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    std::env::set_var("WBS_LOG_FILE", folder.join("tap.log"));
    // a file stands where the folder of the rings would be, so each flow keeps its ring in private memory (birth.rs). Why:
    // rings on a disk stop the sweep whenever the disk is busy, for longer than a measurement allows.
    std::fs::write(folder.join("no-folder"), "").unwrap();
    std::env::set_var("WBS_SHM_BASE", folder.join("no-folder/shm"));
    wbs_room_response::plug();
    wbs_room_response::start();
    room(folder.clone());
    std::thread::sleep(Duration::from_millis(500));
    assert!(wbs_mxl::registered_flows().iter().any(|flow| flow.flow_id == "wbs-room-sweep"), "the operator can route the sweep before a microphone is chosen");
    assert_eq!(wbs_room_response::status()["input"], "", "no default microphone");
    post(json!({"input": "microphone", "seconds": 2, "level_decibels": -24}));
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!((wbs_room_response::status()["state"].clone(), loudest()), (json!("idle"), 0.0), "choosing starts nothing");
    let status = again_when_held_up(|| {
        loudest();
        post(json!({"start": true}));
        wait_for_the_end()
    });
    assert_eq!((status["state"].clone(), status["error"].clone()), (json!("done"), json!("")));
    let peak = loudest();
    assert!((0.05..=0.0632).contains(&peak), "the peak is at the level asked for: {peak}");
    let result = &status["result"];
    assert_eq!((result["full"].as_array().unwrap().len(), result["full"][0].as_array().unwrap().len()), (64, 120));
    // a flat path: the direct sound is strong across the band, and gone 300 milliseconds later
    let (first, later) = (result["full"][0][60].as_u64().unwrap(), result["full"][30][60].as_u64().unwrap());
    assert!(first > 220 && later + 80 < first, "{first} then {later}");
    println!("delay {} seconds", result["delay_seconds"]);

    // stop is at once
    again_when_held_up(|| {
        loudest();
        post(json!({"start": true, "seconds": 10}));
        std::thread::sleep(Duration::from_millis(1500));
        wbs_room_response::status()
    });
    assert!(loudest() > 0.0);
    post(json!({"stop": true}));
    assert_silent("the sweep goes on after the stop");

    // each error is the right one, but for a run that this computer held up
    for (room_does, seconds, words) in [(GONE, 10, "the input stopped"), (LOUD, 10, "the input clips"), (SKIPS, 2, "the input had a gap")] {
        let found = (0..30).any(|_| broken_run(room_does, seconds)["error"].as_str().unwrap().contains(words));
        assert!(found, "never: {words}");
    }
    // the last good measurement is still there, under the number of its own run
    assert_eq!(wbs_room_response::status()["result"]["run"], result["run"]);

    post(json!({"input": "no-such-flow"}));
    post(json!({"start": true}));
    let status = wait_for_the_end();
    assert!(status["error"].as_str().unwrap().contains("not there"), "{}", status["error"]);
    assert_silent("a sweep with no input");
    let _ = std::fs::remove_dir_all(folder);
}
