// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Every VISION MIXER key against a running FlowXer (XTM.WBSps.ca#195): each POST must be taken by the mixer, and the
//! mixer's own GET /console must then say the same.
//!
//! Why: the mock in the other tests answers {"ok": true} to anything, so only a real FlowXer can show a wrong path,
//! input id or field name. This test runs only when `FLOWXER_TEST_URL` names one (`http://127.0.0.1:9620/api/v1`);
//! without it, it passes and does nothing. It drives the mixer, so never point it at a mixer that is on air.
//!
//! FlowXer's own control plane runs without a GPU (Graphics Processing Unit) over its tests/fake_engine.py:
//! set `FLOWXER_ENGINE_BIN` to it, `FLOWXER_LIVE_INPUTS=19`, `FLOWXER_CLIP_PLAYERS=4`, `FLOWXER_KEYERS_PER_ME=4`,
//! `FLOWXER_DSKS_PER_ME=2`, then POST /api/v1/mixer/start.

use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// Reads GET `path` of the FlowXer under test.
fn read(base: &str, path: &str) -> Value {
    let text = ureq::get(&format!("{base}{path}")).call().expect(path).into_string().expect(path);
    serde_json::from_str(&text).expect(path)
}

/// Sends a request to FlowXer directly, as its own GUI (Graphical User Interface) would.
fn outside(base: &str, method: &str, path: &str, body: Value) {
    ureq::request(method, &format!("{base}{path}")).set("Content-Type", "application/json").send_string(&body.to_string()).expect(path);
}

/// The M/E panel of GET /console.
fn panel(base: &str) -> Value {
    read(base, "/console")["panels"][0].clone()
}

/// One keyer of GET /keyers.
fn keyer(base: &str, identifier: &str) -> Value {
    read(base, "/keyers").as_array().and_then(|all| all.iter().find(|one| one["id"] == identifier).cloned()).unwrap_or_else(|| panic!("no keyer {identifier}"))
}

/// Posts one key to the Tap's VISION MIXER and requires that the mixer took every request it made.
fn key(body: Value) -> Value {
    let reply = wbs_x_vmix_post(&body);
    assert_eq!(reply["error"], "", "{body}");
    reply
}

/// The Tap's POST /api/vmix, through the plugin's own route.
fn wbs_x_vmix_post(body: &Value) -> Value {
    match wbs_plugin::route_post("/api/vmix", &body.to_string()) {
        Some(Ok(wbs_plugin::Reply::Json(_, bytes))) => serde_json::from_slice(&bytes).expect("reply"),
        _ => panic!("POST /api/vmix refused: {body}"),
    }
}

#[test]
fn every_key_reaches_a_running_flowxer() {
    let Ok(base) = std::env::var("FLOWXER_TEST_URL") else { return };
    wbs_x_vmix::plug();
    wbs_x_vmix_post(&json!({"link": {"base": base, "enabled": true}}));
    // the readback runs as in the Tap: it brings FlowXer's buses and the end its T-bar rests at
    wbs_x_vmix::start();
    std::thread::sleep(Duration::from_secs(1));

    // PGM / PST BUSES: a live source and a clip player, by the Tap's default input identifiers.
    key(json!({"pgm": 3}));
    assert_eq!(panel(&base)["program_input_id"], "cam-3");
    key(json!({"pvw": 25}));
    assert_eq!(panel(&base)["preview_input_id"], "clip-1");
    key(json!({"pvw": 5}));

    // M/E TRANSITION: MIX / WIPE, every wipe pattern of the ring, REV, FLIP, RATE, CUT, AUTO, T-bar.
    for (pattern, name) in wbs_x_vmix::PATTERNS {
        key(json!({"trans": "wipe", "pattern": pattern}));
        assert_eq!(panel(&base)["transition"]["wipe"]["pattern"], pattern, "{name}");
    }
    key(json!({"reverse": true, "flip_flop": true, "rate": 30}));
    let transition = panel(&base)["transition"].clone();
    assert_eq!((&transition["type"], &transition["rate_frames"]), (&json!("wipe"), &json!(30)));
    assert_eq!((&transition["wipe"]["reverse"], &transition["wipe"]["alternate"]), (&json!(true), &json!(true)));
    key(json!({"trans": "sting"}));
    assert_eq!(panel(&base)["transition"]["type"], "stinger");
    key(json!({"trans": "mix"}));
    key(json!({"cut": true}));
    assert_eq!(panel(&base)["program_input_id"], "cam-5");
    key(json!({"pvw": 7}));
    key(json!({"auto": true}));
    assert_eq!(panel(&base)["program_input_id"], "cam-7");
    key(json!({"lever": 0.5}));
    assert_eq!(read(&base, "/console")["tbar"]["me-1"]["lever"], 0.5);
    // that AUTO left the T-bar at the bottom, so the move to the top completes the transition
    key(json!({"lever": 0.0}));
    assert_eq!(panel(&base)["program_input_id"], "cam-5");
    // whole throws of the T-bar: the buses swap on FlowXer too, and back again from the other end
    let tally = wbs_x_vmix_get();
    let (program, preview) = (tally["pgm"].clone(), tally["pvw"].clone());
    let from_top = tally["trans"]["from_top"] == true;
    for step in [0.3, 0.7, 1.0] {
        key(json!({"lever": if from_top { step } else { 1.0 - step }}));
    }
    assert_eq!(panel(&base)["program_input_id"], format!("cam-{preview}"));
    assert_eq!(panel(&base)["preview_input_id"], format!("cam-{program}"));
    for step in [0.3, 0.7, 1.0] {
        key(json!({"lever": if from_top { 1.0 - step } else { step }}));
    }
    assert_eq!(panel(&base)["program_input_id"], format!("cam-{program}"));
    // the Tap and FlowXer agree after a readback
    std::thread::sleep(Duration::from_millis(600));
    let state = wbs_x_vmix_get();
    assert_eq!(panel(&base)["program_input_id"], format!("cam-{}", state["pgm"]));
    assert_eq!(panel(&base)["tbar_end"] == "top", state["trans"]["from_top"] == true);

    // KEYERS: fill, mode, CLIP, GAIN, ON, AUTO, TIE.
    for number in 1..=4 {
        key(json!({"key": number, "fill": number + 8, "mode": "luma", "clip": 0.25, "gain": 0.75, "on": true}));
        let state = keyer(&base, &format!("me-1-key-{number}"));
        assert_eq!((&state["source_id"], &state["mode"], &state["enabled"]), (&json!(format!("cam-{}", number + 8)), &json!("luma"), &json!(true)));
        assert_eq!((state["clip"].as_f64(), state["gain"].as_f64()), (Some(0.25), Some(0.75)));
        key(json!({"key": number, "auto": true}));
        assert_eq!(keyer(&base, &format!("me-1-key-{number}"))["enabled"], false);
    }
    key(json!({"key": 2, "tie": true}));
    assert_eq!(panel(&base)["transition"]["ties"], json!(["me-1-key-2"]));
    key(json!({"bkgd": false}));
    let program = panel(&base)["program_input_id"].clone();
    key(json!({"cut": true}));
    assert_eq!((keyer(&base, "me-1-key-2")["enabled"].clone(), panel(&base)["program_input_id"].clone()), (json!(true), program));
    key(json!({"cut": true}));
    key(json!({"bkgd": true}));
    key(json!({"key": 2, "tie": false}));

    // DSK (Downstream Keyer): RATE, CUT, AUTO, TIE.
    for number in 1..=2 {
        let identifier = format!("dsk-{number}");
        key(json!({"dsk": number, "rate": 50, "fill": 2}));
        assert_eq!(keyer(&base, &identifier)["rate_ms"], 1000);
        key(json!({"dsk": number, "cut": true}));
        assert_eq!(keyer(&base, &identifier)["enabled"], true);
        key(json!({"dsk": number, "auto": true}));
        assert_eq!(keyer(&base, &identifier)["enabled"], false);
        // a tied DSK goes on with a CUT and off with an AUTO; with NEXT BKGD off it moves alone
        key(json!({"dsk": number, "tie": true}));
        key(json!({"cut": true}));
        assert_eq!(keyer(&base, &identifier)["enabled"], true);
        key(json!({"auto": true}));
        assert_eq!(keyer(&base, &identifier)["enabled"], false);
        key(json!({"bkgd": false}));
        let program = panel(&base)["program_input_id"].clone();
        key(json!({"cut": true}));
        assert_eq!((keyer(&base, &identifier)["enabled"].clone(), panel(&base)["program_input_id"].clone()), (json!(true), program));
        key(json!({"cut": true}));
        key(json!({"bkgd": true}));
        key(json!({"dsk": number, "tie": false}));
    }

    // ME PRESETS and SCENES: stored as FlowXer snapshots, recalled.
    key(json!({"pgm": 4}));
    key(json!({"store": true, "preset": 2}));
    key(json!({"scene": 3, "scene_store": true}));
    key(json!({"pgm": 9}));
    key(json!({"preset": 2}));
    assert_eq!(panel(&base)["program_input_id"], "cam-4");
    key(json!({"pgm": 9}));
    key(json!({"scene_recall": true}));
    assert_eq!(panel(&base)["program_input_id"], "cam-4");

    // STILLS / CLIPS: LOOP, PLAY, PAUSE, CUE, STOP on each of the four players.
    for number in 1..=4 {
        key(json!({"player": number, "loop": true}));
        assert_eq!(read(&base, &format!("/inputs/clip-{number}"))["loop"], true);
        for action in ["play", "pause", "cue", "stop"] {
            key(json!({"player": number, "do": action}));
        }
    }

    // Read back: what someone does on FlowXer's own GUI shows on the Tap's keys.
    outside(&base, "POST", "/mixer/take", json!({"input_id": "cam-11", "panel_id": "me-1"}));
    outside(&base, "POST", "/mixer/preview", json!({"input_id": "clip-3", "panel_id": "me-1"}));
    outside(&base, "PATCH", "/keyers/me-1-key-3", json!({"enabled": true}));
    outside(&base, "PATCH", "/keyers/dsk-2", json!({"enabled": true}));
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let state = wbs_x_vmix_get();
        let seen = (&state["pgm"], &state["pvw"], &state["keyers"][2]["on"], &state["dsks"][1]["on"]);
        if seen == (&json!(11), &json!(27), &json!(true), &json!(true)) {
            break;
        }
        assert!(Instant::now() < end, "read back: {seen:?}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

/// The Tap's GET /api/vmix, through the plugin's own route.
fn wbs_x_vmix_get() -> Value {
    match wbs_plugin::route_get("/api/vmix", "") {
        Some(Ok(wbs_plugin::Reply::Json(_, bytes))) => serde_json::from_slice(&bytes).expect("reply"),
        _ => panic!("no VISION MIXER"),
    }
}
