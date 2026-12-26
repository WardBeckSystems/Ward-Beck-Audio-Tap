// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the mixer's engine: the buses, the transitions, the keyers, the auxiliaries, the presets, the macros and
//! the readback of the console.

use super::*;

fn body(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}
fn flowxer_request(method: &'static str, path: &str, body: Value) -> Request {
    Request { method, to: To::Flowxer(path.into()), body }
}

/// Programme takes a cut on FlowXer, PST selects the preview: the README's /mixer/take and /mixer/preview.
#[test]
fn buses_select() {
    let mut mixer = Vmix::default();
    assert_eq!(mixer.apply(&body(json!({"pgm": 3}))).unwrap(), [flowxer_request("POST", "/mixer/take", json!({"input_id": "cam-3", "panel_id": "me-1", "transition": "cut"}))]);
    assert_eq!(mixer.apply(&body(json!({"pvw": 26}))).unwrap(), [flowxer_request("POST", "/mixer/preview", json!({"input_id": "clip-2", "panel_id": "me-1"}))]);
    assert_eq!((mixer.program_source, mixer.preview_source), (3, 26));
    assert!(mixer.apply(&body(json!({"pgm": 68}))).is_err());
    assert_eq!(mixer.program_source, 3, "an error changes nothing");
}

/// CUT and AUTO swap programme and PST; AUTO sends the rate in frames.
#[test]
fn cut_and_auto_swap() {
    let mut mixer = Vmix::default();
    assert_eq!(mixer.apply(&body(json!({"cut": true}))).unwrap(), [flowxer_request("POST", "/mixer/cut", json!({"panel_id": "me-1"}))]);
    assert_eq!((mixer.program_source, mixer.preview_source), (2, 1));
    mixer.apply(&body(json!({"rate": 30}))).unwrap();
    let requests = mixer.apply(&body(json!({"auto": true}))).unwrap();
    assert_eq!(requests, [flowxer_request("POST", "/mixer/auto", json!({"panel_id": "me-1", "frames": 30}))]);
    assert_eq!((mixer.program_source, mixer.preview_source), (1, 2));
}

/// The transition keys PATCH the whole transition: type, rate, wipe, ties and background.
#[test]
fn transition_patch_is_whole() {
    let mut mixer = Vmix::default();
    let requests = mixer.apply(&body(json!({"trans": "wipe", "pattern": 23, "reverse": true}))).unwrap();
    assert_eq!(requests, [flowxer_request("PATCH", "/panels/me-1/transition", json!({
        "type": "wipe", "rate_frames": 25, "wipe": {"pattern": 23, "reverse": true, "alternate": false},
        "ties": [], "background": true}))]);
    let requests = mixer.apply(&body(json!({"key": 2, "tie": true}))).unwrap();
    assert_eq!(requests[0].body["ties"], json!(["me-1-key-2"]));
    let requests = mixer.apply(&body(json!({"trans": "sting"}))).unwrap();
    assert_eq!(requests[0].body["type"], "stinger");
    assert!(mixer.apply(&body(json!({"pattern": 9}))).is_err(), "9 is not a SMPTE code on the ring");
}

/// The T-bar sends the handle (`lever`); at its far end the buses swap and the next move starts there.
#[test]
fn tbar_completes_at_the_end() {
    let mut mixer = Vmix::default();
    assert_eq!(mixer.apply(&body(json!({"lever": 0.5}))).unwrap(), [flowxer_request("POST", "/mixer/position", json!({"panel_id": "me-1", "lever": 0.5, "from": "top"}))]);
    assert_eq!(mixer.program(), vec![1, 2], "both on air part way");
    mixer.apply(&body(json!({"lever": 1.0}))).unwrap();
    assert_eq!((mixer.program_source, mixer.preview_source, mixer.trans.from_top), (2, 1, false));
    let requests = mixer.apply(&body(json!({"lever": 0.0}))).unwrap();
    assert_eq!(requests[0].body["from"], "bottom");
    assert_eq!((mixer.program_source, mixer.preview_source, mixer.trans.from_top), (1, 2, true));
    // AUTO turns the lever as FlowXer does
    mixer.apply(&body(json!({"auto": true}))).unwrap();
    assert_eq!((mixer.trans.from_top, mixer.trans.lever), (false, 1.0));
}

/// FlowXer ties upstream keyers only: a tied DSK (Downstream Keyer) stays out of `ties` and is run beside the transition.
#[test]
fn tied_downstream_keyer_runs_with_the_transition() {
    let mut mixer = Vmix::default();
    let requests = mixer.apply(&body(json!({"dsk": 1, "tie": true}))).unwrap();
    assert_eq!(requests[0].body["ties"], json!([]));
    let requests = mixer.apply(&body(json!({"cut": true}))).unwrap();
    assert_eq!(requests, [flowxer_request("POST", "/mixer/cut", json!({"panel_id": "me-1"})), flowxer_request("PATCH", "/keyers/dsk-1", json!({"enabled": true}))]);
    let requests = mixer.apply(&body(json!({"auto": true}))).unwrap();
    assert_eq!(requests[1], flowxer_request("POST", "/keyers/dsk-1/auto", json!({"duration_ms": 500})));
    assert!(!mixer.dsks[0].on);
    mixer.apply(&body(json!({"bkgd": false}))).unwrap();
    let requests = mixer.apply(&body(json!({"cut": true}))).unwrap();
    assert_eq!(requests, [flowxer_request("PATCH", "/keyers/dsk-1", json!({"enabled": true}))], "no background and no tied keyer: the DSK only");
}

/// A keyer PATCHes only what changed; its fill is the FlowXer input id; CLIP / GAIN clamp to 0 … 1.
#[test]
fn keyer_patch() {
    let mut mixer = Vmix::default();
    let requests = mixer.apply(&body(json!({"key": 1, "on": true, "fill": 20, "clip": 1.4}))).unwrap();
    assert_eq!(requests, [flowxer_request("PATCH", "/keyers/me-1-key-1", json!({"enabled": true, "clip": 1.0, "source_id": "cam-20"}))]);
    assert_eq!(mixer.program(), vec![1, 20]);
    let requests = mixer.apply(&body(json!({"key": 4, "mode": "luma", "gain": 0.25}))).unwrap();
    assert_eq!(requests, [flowxer_request("PATCH", "/keyers/me-1-key-4", json!({"mode": "luma", "gain": 0.25}))]);
}

/// DSK CUT toggles it, AUTO runs it at its own rate in milliseconds; DSK 1 on ME 1 is `dsk-1`.
#[test]
fn dsk_cut_auto() {
    let mut mixer = Vmix::default();
    assert_eq!(mixer.apply(&body(json!({"dsk": 1, "cut": true}))).unwrap(), [flowxer_request("PATCH", "/keyers/dsk-1", json!({"enabled": true}))]);
    assert!(mixer.dsks[0].on);
    mixer.apply(&body(json!({"dsk": 2, "rate": 50}))).unwrap();
    let requests = mixer.apply(&body(json!({"dsk": 2, "auto": true}))).unwrap();
    assert_eq!(requests, [flowxer_request("POST", "/keyers/dsk-2/auto", json!({"duration_ms": 1000}))]);
    assert_eq!((mixer.program_source, mixer.preview_source), (1, 2), "a DSK never moves the buses");
}

/// An auxiliary pick is an IS-05 PATCH to its receiver when both ends are known; else it is kept only.
#[test]
fn auxiliary_routes_over_is05() {
    let mut mixer = Vmix::default();
    assert!(mixer.apply(&body(json!({"aux": 1, "source": 4}))).unwrap().is_empty());
    let receiver_url = "http://10.0.0.9:3252/x-nmos/connection/v1.1/single/receivers/abc/staged";
    mixer.apply(&body(json!({"aux": 1, "receiver": receiver_url}))).unwrap();
    mixer.apply(&body(json!({"source": 4, "sender": "s-4"}))).unwrap();
    let requests = mixer.apply(&body(json!({"aux": 1, "source": 4}))).unwrap();
    assert_eq!(requests, [Request { method: "PATCH", to: To::Url(receiver_url.into()), body: json!({"sender_id": "s-4", "master_enable": true, "activation": {"mode": "activate_immediate"}}) }]);
    let requests = mixer.apply(&body(json!({"aux": 1, "source": 0}))).unwrap();
    assert_eq!(requests[0].body, json!({"sender_id": null, "master_enable": false, "activation": {"mode": "activate_immediate"}}));
    assert!(mixer.apply(&body(json!({"aux": 2, "receiver": "ftp://x"}))).is_err());
}

/// STORE + a preset key stores a FlowXer snapshot; the key alone recalls it and the look comes back.
#[test]
fn presets_store_and_recall() {
    let mut mixer = Vmix::default();
    mixer.apply(&body(json!({"pgm": 5, "key": 3, "on": true}))).unwrap();
    let requests = mixer.apply(&body(json!({"store": true, "preset": 2}))).unwrap();
    assert_eq!(requests, [flowxer_request("POST", "/snapshots", json!({"panel_id": "me-1", "number": 2, "name": "ME PRESET 2", "options": {"program": true, "audio": false}}))]);
    assert!(!mixer.store, "STORE is one shot");
    mixer.apply(&body(json!({"pgm": 7, "key": 3, "on": false}))).unwrap();
    let requests = mixer.apply(&body(json!({"preset": 2}))).unwrap();
    assert_eq!(requests, [flowxer_request("POST", "/snapshots/2/recall", json!({"program": true, "audio": false}))]);
    assert_eq!(mixer.program_source, 5);
    assert!(mixer.keyers[2].on);
}

/// Scenes are whole-switcher snapshots 21-28.
#[test]
fn scenes_are_snapshots() {
    let mut mixer = Vmix::default();
    let requests = mixer.apply(&body(json!({"scene": 3, "scene_recall": true}))).unwrap();
    assert_eq!(requests, [flowxer_request("POST", "/snapshots/23/recall", json!({"program": true, "audio": false}))]);
    let requests = mixer.apply(&body(json!({"scene_store": true}))).unwrap();
    assert_eq!(requests[0].body["panel_id"], "all");
    assert_eq!(requests[0].body["number"], 23);
}

/// The players: PLAY / STOP / CUE / LOOP on the input of STILL 1-2, CLIP 1-2.
#[test]
fn players() {
    let mut mixer = Vmix::default();
    assert_eq!(mixer.apply(&body(json!({"player": 3, "do": "cue"}))).unwrap(), [flowxer_request("POST", "/players/clip-3/cue", json!({"frame": 0}))]);
    assert_eq!(mixer.apply(&body(json!({"player": 3, "do": "play"}))).unwrap(), [flowxer_request("POST", "/players/clip-3/play", json!({}))]);
    assert!(mixer.players[2].playing);
    assert_eq!(mixer.apply(&body(json!({"player": 4, "loop": true}))).unwrap(), [flowxer_request("PATCH", "/inputs/clip-4", json!({"loop": true}))]);
    assert!(mixer.apply(&body(json!({"player": 4, "do": "rewind"}))).is_err());
}

/// The picture for the VIDEO FOLLOW: the bar shares programme and preset, a followed key counts, another does not.
#[test]
fn shares_of_the_picture() {
    let mut mixer = Vmix::default();
    mixer.apply(&body(json!({"key": 1, "on": true, "fill": 7}))).unwrap();
    mixer.apply(&body(json!({"dsk": 1, "fill": 9, "cut": true}))).unwrap();
    mixer.apply(&body(json!({"video_follow": {"dsk": 1, "follow": false}}))).unwrap();
    mixer.apply(&body(json!({"lever": 0.25}))).unwrap();
    let shares = mixer.shares();
    assert_eq!((shares.len(), shares[0], shares[1], shares[6], shares[8]), (64, 0.75, 0.25, 1.0, 0.0));
}

/// The readback follows FlowXer: programme, preset, the T-bar and the keyers.
#[test]
fn readback_follows_console() {
    let mut mixer = Vmix::default();
    let console = json!({"panels": [{"id": "me-1", "program_input_id": "cam-9", "preview_input_id": "clip-3", "tbar": {"lever": 1.0, "end": "bottom"}}],
                   "keyers": [{"id": "dsk-2", "enabled": true}, {"id": "me-1-key-1", "enabled": true}]});
    assert!(mixer.readback(&console));
    assert_eq!((mixer.program_source, mixer.preview_source), (9, 27));
    assert!(!mixer.trans.from_top && mixer.dsks[1].on && mixer.keyers[0].on);
    assert!(!mixer.readback(&console), "the same console changes nothing");
    assert!(!mixer.readback(&json!({"panels": []})), "fields not there change nothing");
}
