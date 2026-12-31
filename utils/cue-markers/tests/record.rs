// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The record of the markers: its written form, its edges, the change of rate, and hostile text.

use serde_json::{json, Value};
use wbs_cue_markers::{CueMarkers, Marker, Markers, Refusal, SetterKind, MOST_SAMPLES, MOST_TEXT};

/// A record of version 1 as it was first written. This file never changes: each later version must read it.
const FIRST_VERSION: &str = include_str!("records/version-1.json");
const NAMES: [&str; 12] =
    ["audio_start", "intro_start", "intro_end", "hook_start", "hook_end", "outro_start", "segue_start", "segue_end", "fade_up_end", "fade_down_start", "end_of_message", "audio_end"];

fn read_with(change: impl FnOnce(&mut Value)) -> Result<CueMarkers, String> {
    let mut record: Value = serde_json::from_str(FIRST_VERSION).unwrap();
    change(&mut record);
    CueMarkers::read(&record.to_string()).map_err(|refusal| refusal.to_string())
}

fn placed(places: &[(&str, u64)]) -> Result<CueMarkers, String> {
    read_with(|record| {
        record["markers"] = json!({});
        for (name, sample) in places {
            record["markers"][name] = json!({"sample": sample, "set_by": {"kind": "person", "name": "Host"}});
        }
    })
}

#[test]
fn a_record_of_version_1_is_read_and_written_the_same() {
    let read = CueMarkers::read(FIRST_VERSION).unwrap();
    assert_eq!(read.markers.segue_start.as_ref().unwrap().sample, 9_600_480);
    assert_eq!(read.markers.outro_start, None, "what nobody set is absent");
    assert_eq!(read.write().unwrap(), FIRST_VERSION);
}

#[test]
fn a_proposal_is_not_accepted_until_a_person_says_so() {
    let markers = CueMarkers::read(FIRST_VERSION).unwrap().markers;
    let accepted: Vec<_> = markers.set().filter(|(_, marker)| marker.is_accepted()).map(|(name, _)| name).collect();
    assert_eq!(accepted, ["audio_start", "segue_start"]);
}

#[test]
fn each_of_the_twelve_markers_is_optional_and_can_stand_alone() {
    assert_eq!(placed(&[]).unwrap().markers, Markers::default());
    for name in NAMES {
        for sample in [0, MOST_SAMPLES] {
            let record = placed(&[(name, sample)]).unwrap();
            assert_eq!(record.markers.set().map(|(name, marker)| (name, marker.sample)).collect::<Vec<_>>(), [(name, sample)]);
            assert_eq!(CueMarkers::read(&record.write().unwrap()).unwrap(), record);
        }
        assert!(placed(&[(name, MOST_SAMPLES + 1)]).unwrap_err().contains("largest position"));
    }
    assert!(placed(&NAMES.map(|name| (name, 7))).is_ok(), "all at the same sample");
}

#[test]
fn markers_that_belong_together_are_in_order() {
    for (first, second) in [
        ("audio_start", "intro_start"),
        ("intro_start", "intro_end"),
        ("audio_start", "intro_end"),
        ("hook_start", "hook_end"),
        ("audio_start", "segue_start"),
        ("segue_start", "segue_end"),
        ("segue_end", "audio_end"),
        ("segue_start", "audio_end"),
        ("audio_start", "audio_end"),
        ("audio_start", "fade_up_end"),
        ("fade_down_start", "audio_end"),
    ] {
        assert!(placed(&[(first, 9), (second, 9)]).is_ok());
        let refused = placed(&[(first, 10), (second, 9)]).unwrap_err();
        assert!(refused.contains(first) && refused.contains(second), "{refused}");
    }
    // The hook and the outro do not have to follow each other.
    assert!(placed(&[("hook_start", 500), ("hook_end", 600), ("outro_start", 100), ("end_of_message", 50)]).is_ok());
}

#[test]
fn the_markers_are_checked_against_the_real_recording() {
    let record = CueMarkers::read(FIRST_VERSION).unwrap();
    assert!(record.check_against(48_000, 9_900_001).is_ok());
    assert!(record.check_against(48_000, 9_900_000).unwrap_err().to_string().contains("audio_end is at sample 9900000"));
    assert!(record.check_against(44_100, 9_900_001).unwrap_err().to_string().contains("44100"));
    assert!(CueMarkers::new(record.asset, 48_000).check_against(48_000, 0).is_ok(), "no marker and no sound");
}

#[test]
fn a_change_of_rate_keeps_the_order_and_stays_inside_the_sound() {
    for (from, to) in [(44_100u32, 48_000u32), (48_000, 44_100), (96_000, 48_000), (192_000, 8_000), (48_000, 48_000), (1, u32::MAX)] {
        for sample_count in [1u64, 2, 3, 999, 44_100, 1_000_001] {
            let markers = placed(&[("audio_start", (sample_count - 1) / 2), ("audio_end", sample_count - 1)]).unwrap().markers;
            let converted = markers.at_rate(from, to).unwrap();
            let end = converted.audio_end.unwrap().sample;
            let converted_count = (u128::from(sample_count) * u128::from(to)).div_ceil(u128::from(from));
            assert!(u128::from(end) < converted_count, "{from} to {to}, {sample_count} samples");
            assert!(converted.audio_start.unwrap().sample <= end);
        }
    }
    let exact = placed(&[("segue_start", 441_000)]).unwrap().markers.at_rate(44_100, 48_000).unwrap();
    assert_eq!(exact.segue_start.unwrap().sample, 480_000);
    let largest = placed(&[("audio_end", MOST_SAMPLES)]).unwrap().markers;
    assert!(largest.at_rate(1, u32::MAX).is_err());
    assert_eq!(largest.at_rate(48_000, 48_000).unwrap(), largest);
    assert!(largest.at_rate(0, 48_000).is_err() && largest.at_rate(48_000, 0).is_err());
}

#[test]
fn a_change_of_rate_leaves_out_what_it_cannot_convert() {
    let record = read_with(|record| {
        record["markers"]["chorus_start"] = json!({"sample": 5});
        record["markers"]["audio_start"]["found_at_sample"] = json!(5);
    });
    let converted = record.unwrap().markers.at_rate(48_000, 96_000).unwrap();
    assert!(converted.other.is_empty() && converted.audio_start.unwrap().other.is_empty());
}

#[test]
fn a_newer_version_is_refused_with_that_reason_and_an_older_one_that_never_was_too() {
    for version in [2, 40] {
        let text = format!(r#"{{"schema": "wbs-cue-markers/{version}", "markers": "in another form"}}"#);
        assert_eq!(CueMarkers::read(&text).unwrap_err(), Refusal::NewerRecord { version, known: 1 });
    }
    for schema in [json!("wbs-cue-markers/0"), json!("wbs-cue-markers"), json!("wbs-cue-markers/"), json!("wbs-cue-markers/+1"), json!("wbs-cue-markers/99999999999"), json!("wbs-virtual-clip/1"), json!(1), Value::Null] {
        assert!(read_with(|record| record["schema"] = schema.clone()).unwrap_err().contains("not a record"), "{schema}");
    }
}

#[test]
fn unknown_fields_and_unknown_markers_are_kept_at_each_level() {
    let add = |record: &mut Value, names: [&str; 2]| {
        for name in names {
            let value = json!({"second": [1, {"beta": 0.1}], "largest": u64::MAX, "nothing": null});
            record[name] = value.clone();
            record["markers"][name] = value.clone();
            record["markers"]["audio_start"][name] = value.clone();
            record["markers"]["audio_start"]["set_by"][name] = value;
        }
    };
    let record = read_with(|record| add(record, ["zebra", "apple"])).unwrap();
    let text = record.write().unwrap();
    assert_eq!(text, read_with(|record| add(record, ["apple", "zebra"])).unwrap().write().unwrap(), "one order");
    assert_eq!(CueMarkers::read(&text).unwrap(), record);
    assert_eq!(text.matches("\"zebra\"").count(), 4);
    assert_eq!(text.matches("18446744073709551615").count(), 8);
}

#[test]
fn wrong_values_are_refused() {
    type Change = fn(&mut Value);
    let changes: [(Change, &str); 10] = [
        (|record| record["asset"] = json!("00000000-0000-0000-0000-000000000000"), "name a recording"),
        (|record| record["asset"] = json!("../../etc/passwd"), "not a record"),
        (|record| record["sample_rate"] = json!(0), "sample rate"),
        (|record| record["markers"] = Value::Null, "not a record"),
        (|record| record["markers"]["audio_start"]["sample"] = json!(-1), "not a record"),
        (|record| record["markers"]["audio_start"]["sample"] = json!(1.5), "not a record"),
        (|record| record["markers"]["audio_start"]["set_by"]["name"] = json!("  "), "who or what set it"),
        (|record| record["markers"]["audio_start"]["set_by"]["kind"] = json!("oracle"), "oracle"),
        (|record| record["markers"]["audio_start"]["accepted_by"] = json!(""), "who accepted it"),
        (|record| { record["markers"]["audio_start"].as_object_mut().unwrap().remove("set_by"); }, "set_by"),
    ];
    for (number, (change, reason)) in changes.into_iter().enumerate() {
        let refused = read_with(change).unwrap_err();
        assert!(refused.contains(reason), "change {number}: {refused}");
    }
}

#[test]
fn hostile_text_is_refused_and_never_stops_the_program() {
    let with_field = |field: &str| FIRST_VERSION.replacen('{', &format!("{{{field},"), 1);
    for text in [
        String::new(), "null".into(), "[]".into(), "{}".into(), "\u{0}".into(),
        "[".repeat(MOST_TEXT),
        with_field(&format!(r#""deep": {}{}"#, "[".repeat(10_000), "]".repeat(10_000))),
        with_field(r#""schema": "wbs-cue-markers/1""#),
        with_field(r#""sample_rate": 44100"#),
        " ".repeat(MOST_TEXT + 1),
    ] {
        assert!(CueMarkers::read(&text).unwrap_err().to_string().len() < 2000, "a short reason");
    }
    let long = "é".repeat(MOST_TEXT / 4);
    assert!(read_with(|record| record["markers"]["audio_start"]["set_by"]["kind"] = json!(long)).unwrap_err().len() < 2000);
    assert!(read_with(|record| record["schema"] = json!(long)).unwrap_err().len() < 2000);
    // The record cut short at each byte, and with each byte changed: refused or read, never a panic.
    for at in 0..FIRST_VERSION.len() {
        assert!(CueMarkers::read(&FIRST_VERSION[..at]).is_err() || at + 1 == FIRST_VERSION.len());
        for byte in *b"0-9\"}],e" {
            let mut bytes = FIRST_VERSION.as_bytes().to_vec();
            bytes[at] = byte;
            if let Ok(record) = CueMarkers::read(&String::from_utf8(bytes).unwrap()) {
                record.write().unwrap();
            }
        }
    }
}

#[test]
fn what_is_built_in_code_is_checked_before_it_is_written() {
    let mut record = CueMarkers::read(FIRST_VERSION).unwrap();
    record.other.insert("sample_rate".into(), json!(1));
    assert!(record.write().unwrap_err().to_string().contains("known one"));
    record.other.clear();
    record.markers.other.insert("hook_start".into(), json!({"sample": 1, "set_by": {"kind": "tool", "name": "a"}}));
    assert!(record.write().unwrap_err().to_string().contains("known one"));
    record.markers.other.clear();
    record.markers.hook_start = Some(Marker::new(5, SetterKind::Tool, "a".repeat(MOST_TEXT).as_str()));
    assert!(matches!(record.write(), Err(Refusal::TooMany(_))));
}
