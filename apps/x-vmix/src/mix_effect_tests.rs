// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the four mix effects, the 64 inputs, re-entry and the DVE (Digital Video Effects) boxes.

use super::*;

fn body(value: Value) -> Map<String, Value> {
    value.as_object().unwrap().clone()
}

fn sent(mixer: &mut Vmix, value: Value) -> Vec<(String, Value)> {
    mixer.apply(&body(value)).unwrap().into_iter().map(|request| match request.to {
        To::Flowxer(path) => (format!("{} {path}", request.method), request.body),
        To::Url(address) => (address, request.body),
    }).collect()
}

#[test]
fn a_body_with_me_works_there_and_the_panel_stays() {
    let mut mixer = Vmix::default();
    let requests = sent(&mut mixer, json!({"me": 3, "pvw": 40, "key": 2, "on": true, "cut": true}));
    assert_eq!(requests[0], ("POST /mixer/preview".into(), json!({"input_id": "cam-36", "panel_id": "me-3"})));
    assert_eq!(requests[1], ("PATCH /keyers/me-3-key-2".into(), json!({"enabled": true})));
    assert_eq!((mixer.mix_effect, mixer.panel.as_str(), mixer.program_source), (0, "me-1", 1), "the panel is still on M/E 1");
    assert_eq!((mixer.bank(2).program_source, mixer.bank(2).preview_source, mixer.bank(2).keyers[1].on), (40, 1, true));
    sent(&mut mixer, json!({"delegate": 3}));
    assert_eq!((mixer.panel.as_str(), mixer.program_source), ("me-3", 40));
    assert!(mixer.apply(&body(json!({"me": 5, "cut": true}))).is_err());
}

#[test]
fn all_four_mix_effects_have_their_own_keys_and_presets() {
    let mut mixer = Vmix::default();
    let mut key_layers = std::collections::HashSet::new();
    for number in 1..=4 {
        for keyer in 1..=4 {
            for (path, _) in sent(&mut mixer, json!({"me": number, "key": keyer, "on": true})) {
                key_layers.insert(path);
            }
        }
        let stored = sent(&mut mixer, json!({"me": number, "store": true, "preset": 2}));
        assert_eq!(stored[0].1["number"], [2, 32, 42, 52][number - 1], "a snapshot number of its own");
    }
    assert_eq!(key_layers.len(), 16, "16 key layers");
}

#[test]
fn every_input_of_the_surface_can_be_taken() {
    let mut mixer = Vmix::default();
    for number in 1..=INPUTS {
        let requests = sent(&mut mixer, json!({"pgm": number}));
        assert_eq!(requests[0].1["input_id"], default_identifier(number));
        assert_eq!(mixer.program(), [number]);
    }
    assert_eq!((default_identifier(28), default_identifier(29), default_identifier(64), default_identifier(65)), ("clip-4".into(), "cam-25".into(), "cam-60".into(), "me-2".into()));
}

#[test]
fn re_entry_goes_only_upwards_and_the_tally_and_follow_walk_through_it() {
    let mut mixer = Vmix::default();
    // M/E 4 shows camera 9 in a key over camera 8; M/E 2 shows M/E 4; M/E 1 shows M/E 2.
    sent(&mut mixer, json!({"me": 4, "pgm": 8}));
    sent(&mut mixer, json!({"me": 4, "key": 1, "on": true, "fill": 9}));
    sent(&mut mixer, json!({"me": 2, "pgm": 67}));
    let requests = sent(&mut mixer, json!({"pgm": 65}));
    assert_eq!(requests[0].1["input_id"], "me-2");
    assert_eq!(mixer.program(), [8, 9, 65, 67]);
    let shares = mixer.shares();
    assert_eq!((shares[7], shares[8], shares[0]), (1.0, 1.0, 0.0));
    // a key of a nested M/E that is not followed stays out
    sent(&mut mixer, json!({"video_follow": {"me": 4, "key": 1, "follow": false}}));
    assert_eq!((mixer.shares()[7], mixer.shares()[8]), (1.0, 0.0));
    for wrong in [json!({"me": 2, "pgm": 65}), json!({"me": 3, "pvw": 66}), json!({"me": 4, "key": 1, "fill": 67})] {
        assert!(mixer.apply(&body(wrong.clone())).is_err(), "{wrong}");
    }
}

#[test]
fn the_followed_mix_effects_are_a_setting() {
    let mut mixer = Vmix::default();
    sent(&mut mixer, json!({"me": 3, "pgm": 12}));
    assert_eq!(mixer.shares()[11], 0.0);
    sent(&mut mixer, json!({"video_follow": {"me": 3, "follow": true}}));
    assert_eq!(mixer.shares()[11], 1.0);
    let table = mixer.video_follow.clone();
    assert_eq!(Table::from_json(&table.json()), table);
    let older = Table::from_json(&json!({"keys": [false, true, true, true], "dsks": [true, false]}));
    assert_eq!((older.keyers[3][0], older.downstream_keyers[2][1], older.mix_effects), (false, false, [true, false, false, false]));
}

#[test]
fn a_box_is_patched_into_the_keyer_and_eight_can_run() {
    let mut mixer = Vmix::default();
    let mut boxes = 0;
    for number in [1, 2] {
        for keyer in 1..=4 {
            let requests = sent(&mut mixer, json!({"me": number, "key": keyer, "box": {"on": true, "x": 0.25, "size": 9}}));
            assert_eq!(requests, [(format!("PATCH /keyers/me-{number}-key-{keyer}"), json!({"dme": {"enabled": true, "x": 0.25, "size": 2.0}}))]);
            boxes += 1;
        }
    }
    assert_eq!(boxes, 8);
    let requests = sent(&mut mixer, json!({"key": 1, "box_preset": "corner-tl", "fly": true}));
    assert_eq!(requests, [("PATCH /keyers/me-1-key-1".into(), json!({"fly": true})), ("POST /keyers/me-1-key-1/preset".into(), json!({"name": "corner-tl"}))]);
    assert!(mixer.apply(&body(json!({"key": 1, "box_preset": "spiral"}))).is_err());
}

#[test]
fn the_readback_takes_all_four_mix_effects() {
    let mut mixer = Vmix::default();
    let console = json!({"panels": [{"id": "me-2", "program_input_id": "cam-30"}, {"id": "me-4", "preview_input_id": "clip-1"}],
        "keyers": [{"id": "me-3-key-2", "enabled": true, "dme": {"enabled": true, "x": 0.1, "y": 0.9, "size": 0.3}}]});
    assert!(mixer.readback(&console));
    assert_eq!((mixer.bank(1).program_source, mixer.bank(3).preview_source, mixer.program_source), (34, 25, 1));
    let keyer = mixer.bank(2).keyers[1].clone();
    assert!(keyer.on && keyer.box_on && keyer.box_size == 0.3);
    assert!(!mixer.readback(&console));
}
