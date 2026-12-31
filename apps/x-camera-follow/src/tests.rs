// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The settings and the page that holds AUTO. The rules are tested in director_tests.rs; the whole path against a
//! stand-in switcher in apps/x-control-protocols/tests/camera_follow.rs.

use super::*;

fn changed(settings: &Settings, body: Value) -> Result<Settings, String> {
    settings.changed(body.as_object().unwrap())
}

/// A state in which AUTO can go on.
fn ready() -> State {
    let reading = Reading { name: "HOST".into(), connected: true, level: -20.0, talking: false, open: true };
    let mut state = State { readings: Some(std::array::from_fn(|_| reading.clone())), seen: Some(Seen::default()), ..State::default() };
    state.settings.microphones[0].input = 1;
    state
}

#[test]
fn settings_are_checked_saved_and_restored() {
    let settings = changed(&Settings::default(), json!({"device": 2, "wide": 9, "slate": 3010, "minimum_shot_seconds": 4.5, "two_talkers_wide": false})).unwrap();
    let settings = changed(&settings, json!({"microphone": 3, "input": 7, "fader": 12})).unwrap();
    assert_eq!((settings.microphones[2].input, settings.microphones[2].fader), (7, 12));
    let settings = changed(&settings, json!({"mixer": "vision-mixer", "mix_effect": 2})).unwrap();
    assert_eq!((settings.mixer, settings.has_switcher()), (Mixer::VisionMixer, true));
    assert!(!Settings::default().has_switcher());
    assert_eq!(Settings::restored(&settings.json()), settings);
    for wrong in [json!({"minimum_shot_seconds": 0}), json!({"microphone": 9, "input": 1}), json!({"device": 1.5}), json!({"wide": "x"}), json!({"nothing": 1}), json!({"mixer": "other"}), json!({"microphone": 1, "fader": 129})] {
        assert!(changed(&settings, wrong.clone()).is_err(), "{wrong}");
    }
    let damaged = json!({"hold_seconds": "x", "wide": 4, "microphones": [{"microphone": 1, "input": 2}, {"microphone": 99}]});
    let restored = Settings::restored(&damaged);
    assert_eq!((restored.hold_seconds, restored.wide, restored.microphones[0].input), (2.0, 4, 2));
}

#[test]
fn auto_is_never_saved_and_never_restored() {
    let mut state = ready();
    state.switch_auto(true, None).unwrap();
    assert!(state.settings.json().get("auto").is_none());
    let mut saved = state.settings.json();
    saved["auto"] = json!(true);
    let again = State { settings: Settings::restored(&saved), ..State::default() };
    assert_eq!(again.json()["auto"], false);
}

#[test]
fn auto_needs_a_map_a_switcher_and_microphones() {
    let mut state = ready();
    state.settings.microphones[0].input = 0;
    assert!(state.switch_auto(true, None).is_err());
    let mut state = ready();
    state.seen = None;
    assert!(state.switch_auto(true, None).is_err());
    let mut state = ready();
    state.readings = None;
    assert!(state.switch_auto(true, None).is_err());
    assert_eq!(state.json()["microphones"][0]["level_decibels"], Value::Null, "what is not known is null");
}

#[test]
fn only_the_page_that_switched_auto_on_can_be_lost() {
    let mut state = ready();
    state.switch_auto(true, Some("first")).unwrap();
    state.hear_controller("second", true);
    assert!(state.director.is_on());
    state.hear_controller("first", false);
    assert!(state.director.is_on());
    state.hear_controller("first", true);
    assert!(!state.director.is_on());
    assert_eq!(state.json()["stopped"], "CONTROLLER LOST");
    let log = state.log.json();
    let words: Vec<&str> = log["entries"].as_array().unwrap().iter().filter_map(|entry| entry["event"].as_str()).collect();
    assert_eq!(words, ["auto_on", "auto_off"]);
}
