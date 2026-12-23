// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The AUDIO FOLLOW end to end (XTM.WBSps.ca#225, #226): fake detector states drive each GPI (General Purpose
//! Interface) input, the cuts reach a mock FlowXer mixer over HTTP (HyperText Transfer Protocol), and a PTZ (Pan-Tilt-Zoom) preset reaches the VISCA (Video
//! System Control Architecture) simulator of apps/x-ptz through the PTZ plugin's own route.
//!
//! Why its own test binary: the VISION MIXER keeps one state per process; here nothing else changes it.

use serde_json::{json, Map, Value};
use std::sync::mpsc;
use std::time::{Duration, Instant};
use wbs_x_vmix::follow::{Action, Take, GPIS};
use wbs_x_vmix::follow_thread::{drive, Reading};

/// A body as the routes read it.
fn body(value: Value) -> Map<String, Value> {
    value.as_object().cloned().unwrap_or_default()
}

/// Starts a mock FlowXer that answers {"ok": true} and passes on each request's path and body.
fn mock_mixer() -> (String, mpsc::Receiver<(String, Value)>) {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port();
    let (sender, receiver) = mpsc::channel();
    std::thread::spawn(move || {
        for mut request in server.incoming_requests() {
            let mut text = String::new();
            let _ = request.as_reader().read_to_string(&mut text);
            let _ = sender.send((request.url().to_string(), serde_json::from_str(&text).unwrap_or(Value::Null)));
            let _ = request.respond(tiny_http::Response::from_string(r#"{"ok": true}"#));
        }
    });
    (format!("http://127.0.0.1:{port}/api/v1"), receiver)
}

/// The requests the mock got so far, as (path, body).
fn received(receiver: &mpsc::Receiver<(String, Value)>) -> Vec<(String, Value)> {
    receiver.try_iter().collect()
}

/// Announcer `number` talking (0: all quiet).
fn talking(number: usize) -> Reading {
    let mut reading = Reading { talking: [false; GPIS], levels: [None; GPIS] };
    if number > 0 {
        reading.talking[number - 1] = true;
        reading.levels[number - 1] = Some(-20.0);
    }
    reading
}

/// Drives the follow from `from` to `to` seconds in 50 milliseconds ticks; gives every action.
fn run(reading: &Reading, from: f64, to: f64) -> Vec<Action> {
    let mut actions = Vec::new();
    let mut now = from;
    while now <= to + 1e-9 {
        actions.extend(drive(reading, now));
        now += 0.05;
    }
    actions
}

/// Waits up to `milliseconds` for `check`. Why: the PTZ engine and the simulator run on their own threads.
fn until(milliseconds: u64, mut check: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + Duration::from_millis(milliseconds);
    while Instant::now() < end {
        if check() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    check()
}

/// Reads GET /api/ptz through the PTZ plugin.
fn ptz_status() -> Value {
    match wbs_plugin::route_get("/api/ptz", "watch=1") {
        Some(Ok(wbs_plugin::Reply::Json(_, bytes))) => serde_json::from_slice(&bytes).unwrap(),
        _ => panic!("no PTZ plugin"),
    }
}

#[test]
fn announcers_cut_their_cameras_on_the_mixer_and_a_ptz_preset_reaches_the_simulator() {
    // the mixer: the mock FlowXer
    let (base, mixer) = mock_mixer();
    wbs_x_vmix::post(&body(json!({"link": {"base": base, "enabled": true}}))).unwrap();
    wbs_x_vmix::post(&body(json!({"pgm": 20, "pvw": 21}))).unwrap();
    received(&mixer);

    // #225: AUTO-FOLLOW off, announcers 1 and 2 in turn light GPI 1 and 2 in turn (face and IS-07), nothing cuts
    let quiet = run(&talking(1), 0.0, 3.0);
    assert!(quiet.is_empty(), "{quiet:?}");
    assert_eq!(wbs_tally::value("vmix/gpi/1/on"), Some(json!(true)));
    assert_eq!(wbs_x_vmix::status()["follow"]["gpis"][0]["on"], true);
    run(&talking(2), 3.05, 6.0);
    assert_eq!(wbs_tally::value("vmix/gpi/1/on"), Some(json!(false)));
    assert_eq!(wbs_tally::value("vmix/gpi/2/on"), Some(json!(true)));
    assert!(received(&mixer).is_empty(), "AUTO-FOLLOW off: the lamps only");
    assert_eq!(wbs_x_vmix::status()["pgm"], 20);
    run(&talking(0), 6.05, 8.0);

    // #226: AUTO-FOLLOW on: announcer 1 → camera 1 after the HOLD-OFF, by CUT on the mixer
    wbs_x_vmix::post(&body(json!({"auto_follow": true}))).unwrap();
    let actions = run(&talking(1), 8.05, 9.0);
    assert_eq!(actions, vec![Action::Preview(1)], "on air only after the HOLD-OFF");
    let actions = run(&talking(1), 9.05, 10.5);
    assert_eq!(actions, vec![Action::Take(1, Take::Cut)]);
    let got = received(&mixer);
    let paths: Vec<&str> = got.iter().map(|(path, _)| path.as_str()).collect();
    assert_eq!(paths, ["/api/v1/mixer/preview", "/api/v1/mixer/cut"]);
    assert_eq!(got[0].1["input_id"], "cam-1");
    assert_eq!(wbs_x_vmix::status()["pgm"], 1);
    assert_eq!(wbs_tally::value("vmix/src/1/program"), Some(json!(true)), "the camera's tally follows (TALLY reads it)");
    assert_eq!(wbs_tally::value("vmix/gpi/1/program"), Some(json!(true)));
    // turret 1's own lamp is red, turret 2's is not; a cut from the keys takes it off
    assert_eq!(wbs_tally::value("vmix/program/wbs-coms-mic1"), Some(json!(true)));
    assert_eq!(wbs_tally::value("vmix/program/wbs-coms-mic2"), Some(json!(false)));
    wbs_x_vmix::post(&body(json!({"pgm": 20}))).unwrap();
    assert_eq!(wbs_tally::value("vmix/program/wbs-coms-mic1"), Some(json!(false)));
    wbs_x_vmix::post(&body(json!({"pgm": 1}))).unwrap();
    received(&mixer);

    // announcer 2 → camera 2
    run(&talking(2), 10.55, 13.0);
    assert_eq!(wbs_x_vmix::status()["pgm"], 2);
    // SET B and AUTO: announcer 1 now goes to its B camera (9)
    wbs_x_vmix::post(&body(json!({"follow_set": "B", "follow_take": "auto"}))).unwrap();
    received(&mixer);
    run(&talking(1), 13.05, 16.0);
    let paths: Vec<String> = received(&mixer).into_iter().map(|(path, _)| path).collect();
    assert!(paths.contains(&"/api/v1/mixer/auto".to_string()), "{paths:?}");
    assert_eq!(wbs_x_vmix::status()["pgm"], 9);
    run(&talking(0), 16.05, 18.0);

    // the PTZ: camera 1 on the VISCA simulator with preset 3; FLY 5 s, so it is still moving at the take
    wbs_ptz::plug();
    let simulator = wbs_ptz::sim::Sim::start("127.0.0.1:0", false).unwrap();
    let added = wbs_plugin::route_post("/api/ptz", &json!({"add": {"name": "ANNOUNCER 1", "address": simulator.address().to_string()}}).to_string());
    assert!(matches!(added, Some(Ok(_))), "the camera is added");
    assert!(until(3000, || ptz_status()["cameras"]["1"]["online"] == true), "the simulator answers");
    assert!(matches!(wbs_plugin::route_post("/api/ptz/1/preset", r#"{"store": 3}"#), Some(Ok(_))));
    assert!(until(3000, || ptz_status()["cameras"]["1"]["presets"][2] == true), "preset 3 stored");
    wbs_plugin::route_post("/api/ptz", r#"{"fly_s": 5}"#);
    wbs_x_vmix::post(&body(json!({"follow_set": "A", "follow_take": "cut", "gpi": 1, "preset": 3}))).unwrap();
    wbs_x_vmix::post(&body(json!({"pgm": 20}))).unwrap();
    let before = simulator.state().received.len();
    let mut actions = run(&talking(1), 18.05, 19.0);
    assert_eq!(actions[0], Action::RecallPreset { source: 1, preset: 3 });
    assert!(until(2000, || simulator.state().received.len() > before), "the recall reached the simulator");
    assert!(until(2000, || ptz_status()["cameras"]["1"]["flying"] == true || !ptz_status()["cameras"]["1"]["going_to"].is_null()), "camera 1 flies to preset 3");
    actions.extend(run(&talking(1), 19.05, 20.0));
    // camera 1 still on its way: SET B's camera 9 stood in
    assert!(actions.contains(&Action::Take(9, Take::Cut)), "{actions:?}");
    assert_eq!(wbs_x_vmix::status()["pgm"], 9);
}
