// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The markers as values of the data type `parts` of the asset catalogue, there and back.

use serde_json::{json, Value};
use wbs_cue_markers::{is_cue_marker, CueMarkers, SetterKind};

const FIRST_VERSION: &str = include_str!("records/version-1.json");

#[test]
fn the_markers_go_to_parts_and_come_back_without_the_name_of_a_person() {
    let record = CueMarkers::read(FIRST_VERSION).unwrap();
    let parts = record.to_parts().unwrap();
    assert_eq!(parts.iter().map(|part| part["name"].as_str().unwrap()).collect::<Vec<_>>(), ["audio_start", "intro_end", "segue_start", "audio_end"]);
    assert_eq!(parts[2]["position"], json!({"sample": 9_600_480, "sample_rate": 48_000}));
    assert_eq!(parts[2]["definition"], "set by tool: level finder; accepted by a person");
    assert!(parts.iter().all(is_cue_marker) && !parts.iter().any(|part| part.to_string().contains("Host")), "{parts:?}");

    let chapter = json!({"position": {"sample": 5, "sample_rate": 44_100}, "name": "segue_start", "type": {"label": "chapter"}});
    let back = CueMarkers::from_parts(record.asset, parts.iter().chain([&chapter])).unwrap().unwrap();
    assert_eq!(back.sample_rate, 48_000);
    let samples = |record: &CueMarkers| record.markers.set().map(|(name, marker)| (name, marker.sample, marker.set_by.kind, marker.is_accepted())).collect::<Vec<_>>();
    assert_eq!(samples(&back), samples(&record), "the places, what set them and whether a person accepted them stay");
    assert_eq!((back.markers.audio_start.as_ref().unwrap().set_by.kind, back.markers.audio_start.as_ref().unwrap().set_by.name.as_str()), (SetterKind::Person, "a person"));
    assert_eq!(back.to_parts().unwrap(), parts, "a second time gives the same values");
}

#[test]
fn parts_that_are_no_markers_give_none_and_wrong_ones_are_refused() {
    let record = CueMarkers::read(FIRST_VERSION).unwrap();
    let parts = record.to_parts().unwrap();
    let chapter = json!({"position": {"sample": 5, "sample_rate": 44_100}, "name": "one", "type": {"label": "chapter"}});
    assert_eq!(CueMarkers::from_parts(record.asset, [&chapter]).unwrap(), None);
    let changed = |change: &dyn Fn(&mut Value)| {
        let mut part = parts[2].clone();
        change(&mut part);
        CueMarkers::from_parts(record.asset, parts.iter().take(2).chain([&part])).map_err(|refusal| refusal.to_string())
    };
    assert!(changed(&|_| {}).is_ok());
    assert!(changed(&|part| part["position"]["sample_rate"] = json!(44_100)).unwrap_err().contains("another sample rate"));
    assert!(changed(&|part| part["name"] = json!("audio_start")).unwrap_err().contains("twice"));
    assert!(changed(&|part| part["definition"] = json!("somebody")).unwrap_err().contains("who or what"));
    assert!(changed(&|part| part["position"]["sample"] = json!(100)).unwrap_err().contains("is after"), "the order of the markers is checked");
    assert!(changed(&|part| { part.as_object_mut().unwrap().remove("name"); }).unwrap_err().contains("no name"));
}
