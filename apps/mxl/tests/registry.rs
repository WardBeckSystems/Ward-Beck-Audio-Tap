// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The generators through the parameter registry, from `plug` to the routes: what the control protocols, LOGIC and the
//! MIDI (Musical Instrument Digital Interface) profiles do (WardBeckSystems/WBSps.ca-Site-building-tools#132).
//!
//! Why a separate program: `plug` sets the one home, registry and engine of a process. The other tests make their own
//! engines. Nothing is transmitted, and the rings and the settings are in the private folder of this test program.

use serde_json::{json, Map, Value};
use wbs_plugin::params;

fn read(path: &str) -> Value {
    params::refresh(None);
    params::value(path)
}

fn set(path: &str, value: Value) {
    params::set(path, &value).unwrap_or_else(|error| panic!("{path}: {error}"));
}

fn object(value: Value) -> Map<String, Value> {
    value.as_object().expect("an object").clone()
}

#[test]
fn the_generators_are_set_and_read_through_the_registry() {
    let private = std::env::temp_dir();
    assert!(std::path::Path::new(&wbs_common::shared_memory_base()).starts_with(&private), "never the rings of a running Tap");
    assert!(wbs_log::log_path().starts_with(&private), "never the settings of a running Tap");
    wbs_common::profile::set_unsaved(wbs_common::profile::Profile::Full); // the default profile transmits nothing
    wbs_common::profile::set_test_mode_unsaved(true);

    wbs_mxl_app::plug();
    assert!(wbs_plugin::plugins().iter().any(|plugin| plugin.name() == "mxl"), "the plugin is registered");
    params::refresh(None);
    let declared = params::all();
    let muted: Vec<&str> = declared.iter().filter(|entry| entry.value.is_null()).map(|entry| entry.param.path.as_str()).collect();
    assert!(!declared.is_empty() && muted.is_empty(), "each parameter has a value to read: {muted:?}");

    // The Shepard generators: the settings, the store beside the log, and the refusals.
    set("mxl/shepard/up/level", json!(-30));
    set("mxl/shepard/up/octave_time", json!(7.5));
    assert_eq!((read("mxl/shepard/up/level"), read("mxl/shepard/up/octave_time"), read("mxl/shepard/down/level")), (json!(-30.0), json!(7.5), json!(-12.0)));
    let saved: Value = serde_json::from_str(&std::fs::read_to_string(wbs_log::log_path().with_file_name("shepard.json")).expect("saved")).expect("JSON");
    assert_eq!((&saved["up"]["level_db"], &saved["down"]["level_db"]), (&json!(-30.0), &json!(-12.0)));
    set("mxl/shepard/down/active", json!(true));
    assert_eq!(wbs_mxl_app::shepard::status()["down"]["running"], true);
    set("mxl/shepard/down/active", json!(false));
    let status = wbs_mxl_app::shepard::status();
    assert_eq!((&status["down"]["running"], &status["down"]["active"]), (&json!(false), &json!(false)));
    set("mxl/shepard/up/active", json!(false));
    assert!(wbs_mxl_app::shepard::post(&object(json!({"dir": "sideways", "active": true}))).is_err());
    assert!(wbs_mxl_app::shepard::post(&object(json!({"dir": "up", "level_db": "loud"}))).is_err());
    assert_eq!(read("mxl/shepard/up/level"), -30.0, "a refused post changes nothing");

    // The arpeggio: its switch and one track of its song.
    set("mxl/arpeggio/active", json!(true));
    assert_eq!((read("mxl/arpeggio/active"), &wbs_mxl_app::arpeggio::status()["running"]), (json!(true), &json!(true)));
    set("mxl/arpeggio/active", json!(false));
    assert_eq!((read("mxl/arpeggio/active"), &wbs_mxl_app::arpeggio::status()["running"]), (json!(false), &json!(false)));
    let before = read("mxl/arpeggio/track/1/wave");
    set("mxl/arpeggio/track/3/wave", json!("kick"));
    set("mxl/arpeggio/track/3/level", json!(-21));
    assert_eq!((read("mxl/arpeggio/track/3/wave"), read("mxl/arpeggio/track/3/level"), read("mxl/arpeggio/track/1/wave")), (json!("kick"), json!(-21.0), before));

    // The Bit Spitters: one pair of one flow.
    set("mxl/bitspitter/8/pair/3/source", json!("pink"));
    set("mxl/bitspitter/8/pair/3/level", json!(-40));
    set("mxl/bitspitter/8/pair/3/tone", json!(440));
    assert_eq!((read("mxl/bitspitter/8/pair/3/source"), read("mxl/bitspitter/8/pair/3/level"), read("mxl/bitspitter/8/pair/3/tone")), (json!("pink"), json!(-40.0), json!(440.0)));
    assert_ne!(read("mxl/bitspitter/8/pair/2/source"), "pink", "the other pairs stay");
    assert_ne!(read("mxl/bitspitter/16/pair/3/source"), "pink", "the other flows stay");
    assert_eq!(read("mxl/bitspitter/8/active"), false, "a setting starts nothing");
    assert!(params::set("mxl/bitspitter/8/pair/3/fault", &json!("fire")).is_err());

    // The oscillator and the low tone.
    set("mxl/ot157/level", json!(-24));
    assert_eq!(read("mxl/ot157/level"), -24.0);
    set("mxl/low_tone/frequency", json!("100"));
    assert_eq!((read("mxl/low_tone/frequency"), wbs_mxl_app::low_tone_hertz()), (json!("100"), 100));
    assert!(params::set("mxl/low_tone/frequency", &json!("200")).is_err());

    // TEST MODE off refuses a start.
    wbs_common::profile::set_test_mode_unsaved(false);
    assert!(params::set("mxl/shepard/up/active", &json!(true)).is_err());
    assert!(params::set("mxl/arpeggio/active", &json!(true)).is_err());
}
