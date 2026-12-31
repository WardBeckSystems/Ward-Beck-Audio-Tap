// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! CAMERA FOLLOW with the MXL (Media eXchange Layer) VISION MIXER as its switcher, from end to end
//! (WardBeckSystems/WBSps.ca-Site-building-tools#197): speech gates in, the real VISION MIXER plugin out. FlowXer is a
//! stand-in on 127.0.0.1 that answers every request and counts the cuts. Nothing leaves this computer.
//!
//! Why a file of its own: the plugin registry and the director are one per process, and tests/camera_follow.rs uses
//! them with the ATEM. One test function for the same reason.

use serde_json::{json, Value};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// Who talks: the first two microphones.
static TALKING: Mutex<[bool; 2]> = Mutex::new([false; 2]);
/// The cuts that reached the stand-in FlowXer.
static CUTS: AtomicUsize = AtomicUsize::new(0);

/// Answers for the A566.
struct Sources;

impl Plugin for Sources {
    fn name(&self) -> &'static str {
        "test-sources"
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        if path != "/api/a566" {
            return None;
        }
        let mut reply = wbs_a566::status();
        for (place, talks) in TALKING.lock().unwrap().iter().enumerate() {
            reply["channels"][place]["dialog"] = json!(talks);
            reply["channels"][place]["mute"] = json!(false);
        }
        Some(Ok(json_reply(&reply)))
    }
}

/// Starts the stand-in FlowXer and gives its base address.
fn flowxer() -> String {
    let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
    let port = server.server_addr().to_ip().unwrap().port();
    std::thread::spawn(move || {
        for request in server.incoming_requests() {
            if request.url().ends_with("/mixer/cut") {
                CUTS.fetch_add(1, Ordering::SeqCst);
            }
            let reply = if request.url().ends_with("/keyers") { "[]" } else { "{}" };
            let _ = request.respond(tiny_http::Response::from_string(reply));
        }
    });
    format!("http://127.0.0.1:{port}/api/v1")
}

fn post(route: &str, body: Value) -> Result<(), String> {
    wbs_plugin::route_post(route, &body.to_string()).expect("the plugin is there").map(|_| ())
}

fn get(route: &str) -> Value {
    match wbs_plugin::route_get(route, "") {
        Some(Ok(wbs_plugin::Reply::Json(200, body))) => serde_json::from_slice(&body).unwrap(),
        _ => panic!("no answer from {route}"),
    }
}

fn wait_for(what: &str, seconds: u64, reached: impl Fn(&Value) -> bool) {
    let start = Instant::now();
    while start.elapsed() < Duration::from_secs(seconds) {
        if reached(&get("/api/camera-follow")) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("{what} is not reached: {}", get("/api/camera-follow"));
}

#[test]
fn the_vision_mixer_follows_the_talker_and_a_manual_cut_wins() {
    wbs_plugin::register(&Sources);
    wbs_x_vmix::plug();
    wbs_x_camera_follow::plug();
    wbs_plugin::start_all();
    let follow = |body: Value| post("/api/camera-follow", body);
    let mixer = |body: Value| post("/api/vmix", body);

    follow(json!({"mixer": "vision-mixer", "mix_effect": 1, "wide": 9, "minimum_shot_seconds": 1.0, "hold_seconds": 1.0})).unwrap();
    follow(json!({"microphone": 1, "input": 1})).unwrap();
    follow(json!({"microphone": 2, "input": 2})).unwrap();

    // the link is off: the mixer is not seen, and AUTO stays off
    mixer(json!({"link": {"enabled": false}})).unwrap();
    std::thread::sleep(Duration::from_millis(400));
    assert_eq!(get("/api/camera-follow")["error"], "THE VISION MIXER LINK IS OFF");
    assert!(follow(json!({"auto": true})).is_err());

    mixer(json!({"link": {"base": flowxer(), "enabled": true}})).unwrap();
    mixer(json!({"pgm": 9, "me": 1})).unwrap();
    wait_for("the mixer", 10, |state| state["connected"] == true && state["program"] == 9);
    assert_eq!(get("/api/camera-follow")["switcher"], "VISION MIXER ME 1");

    // AUTO on: the shot follows the talker, and never faster than the minimum shot time
    follow(json!({"auto": true})).unwrap();
    *TALKING.lock().unwrap() = [true, false];
    wait_for("the host", 5, |state| state["program"] == 1);
    let first = Instant::now();
    *TALKING.lock().unwrap() = [false, true];
    wait_for("the guest", 5, |state| state["program"] == 2);
    assert!(first.elapsed() >= Duration::from_millis(900), "the minimum shot time holds: {:?}", first.elapsed());
    assert_eq!(get("/api/vmix")["mix_effects"][0]["pgm"], 2);
    assert!(CUTS.load(Ordering::SeqCst) >= 2, "the cuts reach FlowXer");

    // a cut at the mixer's own keys: AUTO off, and the shot stays
    mixer(json!({"pgm": 6, "me": 1})).unwrap();
    wait_for("the end of AUTO", 3, |state| state["auto"] == false && state["stopped"] == "MANUAL CUT");
    *TALKING.lock().unwrap() = [true, false];
    std::thread::sleep(Duration::from_millis(2500));
    assert_eq!(get("/api/vmix")["mix_effects"][0]["pgm"], 6);
    let log = get("/api/camera-follow/log");
    assert!(log["entries"].as_array().unwrap().iter().any(|entry| entry["event"] == "shot" && entry["input"] == 6 && entry["by"] == "operator"), "{log}");

    // X737 AUDIO FOLLOW takes the mixer: this director does not see it, and AUTO cannot go on
    mixer(json!({"auto_follow": true})).unwrap();
    wait_for("the other director", 3, |state| state["connected"] == false);
    assert!(get("/api/camera-follow")["error"].as_str().unwrap().starts_with("X737 AUDIO FOLLOW HAS THE MIXER"));
    assert!(follow(json!({"auto": true})).is_err());
    mixer(json!({"auto_follow": false})).unwrap();
    wait_for("the mixer again", 3, |state| state["connected"] == true);
}
