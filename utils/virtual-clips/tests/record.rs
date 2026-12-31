// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The written form: stable, older and newer versions, unknown fields, and hostile text.

mod common;
use common::*;
use serde_json::{json, Value};
use wbs_virtual_clips::{Clip, Piece, Reason, Shape, MOST_PIECES, MOST_SAMPLES, MOST_TEXT};

/// A record of version 1 as it was first written. This file never changes: each later version must read it.
const FIRST_VERSION: &str = include_str!("records/version-1.json");

fn parts(text: &str) -> Value {
    serde_json::from_str(text).unwrap()
}

/// Reads the first record with one change.
fn read_with(change: impl FnOnce(&mut Value)) -> Result<Clip, String> {
    let mut record = parts(FIRST_VERSION);
    change(&mut record);
    Clip::read(&record.to_string()).map_err(|refusal| refusal.to_string())
}

#[test]
fn a_record_of_version_1_is_read_and_written_the_same() {
    let made = Clip::read(FIRST_VERSION).unwrap();
    assert_eq!((made.name.as_deref(), made.pieces.len(), made.timecode_origin_samples), (Some("Opening"), 2, Some(172_800_000)));
    assert_eq!(made.pieces[0].gain_decibels, Some(-3.0206));
    assert_eq!(made.pieces[1].crossfade_before.as_ref().unwrap().shape, Shape::EqualPower);
    assert_eq!(made.sample_count().unwrap(), 48_000 + 48_000 - 960);
    assert_eq!(made.write().unwrap(), FIRST_VERSION);
}

#[test]
fn what_is_not_given_is_absent_and_not_invented() {
    let text = clip(9, vec![piece(1, 0, 9)]).write().unwrap();
    let written = parts(&text);
    assert_eq!(written.as_object().unwrap().keys().collect::<Vec<_>>(), ["schema", "uuid", "sample_rate", "pieces"]);
    assert_eq!(written["pieces"][0].as_object().unwrap().keys().collect::<Vec<_>>(), ["source", "first_sample", "last_sample", "tracks"]);
}

#[test]
fn a_newer_version_is_refused_with_that_reason() {
    for version in [2, 40] {
        // Whatever else is new in it.
        let text = format!(r#"{{"schema": "wbs-virtual-clip/{version}", "pieces": "in another form"}}"#);
        assert_eq!(Clip::read(&text).unwrap_err().reason, Reason::NewerRecord(version));
    }
    for schema in [json!("wbs-virtual-clip/0"), json!("wbs-virtual-clip/"), json!("wbs-virtual-clip/+1"), json!("wbs-virtual-clip/99999999999"), json!("wbs-sprockets-derived/1"), json!(1), Value::Null] {
        assert!(read_with(|record| record["schema"] = schema.clone()).unwrap_err().contains("not a record"), "{schema}");
    }
}

#[test]
fn unknown_fields_are_kept_at_each_level_in_a_stable_order() {
    let add = |record: &mut Value, names: [&str; 2]| {
        for name in names {
            let value = if name == "zebra" { json!({"second": [1, {"beta": 1, "alpha": 0.1}], "first": null}) } else { json!(18_446_744_073_709_551_615u64) };
            record[name] = value.clone();
            record["pieces"][0][name] = value.clone();
            record["pieces"][0]["source"][name] = value.clone();
            record["pieces"][0]["fade_in"][name] = value;
        }
    };
    let made = read_with(|record| add(record, ["zebra", "apple"])).unwrap();
    let text = made.write().unwrap();
    assert_eq!(text, read_with(|record| add(record, ["apple", "zebra"])).unwrap().write().unwrap());
    assert_eq!(Clip::read(&text).unwrap(), made);
    let written = parts(&text);
    for level in [&written, &written["pieces"][0], &written["pieces"][0]["source"], &written["pieces"][0]["fade_in"]] {
        let names: Vec<_> = level.as_object().unwrap().keys().map(String::as_str).collect();
        assert_eq!(names[names.len() - 2..], ["apple", "zebra"]);
        assert_eq!(level["zebra"]["second"][1]["alpha"], json!(0.1));
        assert_eq!(level["apple"], json!(u64::MAX));
    }
}

#[test]
fn each_gain_keeps_its_digits() {
    let mut made = clip(9, vec![piece(1, 0, 9)]);
    for step in 0..20_000 {
        made.pieces[0].gain_decibels = Some(-120.0 + f64::from(step) * 160.0 / 20_011.0);
        assert_eq!(Clip::read(&made.write().unwrap()).unwrap(), made);
    }
}

#[test]
fn values_that_no_source_can_make_right_are_refused() {
    type Change = fn(&mut Value);
    let changes: [(Change, &str); 25] = [
        (|record| record["uuid"] = json!("../../etc/passwd"), "not a record"),
        (|record| record["uuid"] = json!("00000000-0000-0000-0000-000000000000"), "identifier"),
        (|record| record["sample_rate"] = json!(0), "sample rate"),
        (|record| record["sample_rate"] = json!(48_000.5), "not a record"),
        (|record| record["timecode_origin_samples"] = json!(86_400u64 * 48_000), "a day"),
        (|record| record["pieces"] = json!([]), "pieces"),
        (|record| record["pieces"][0]["first_sample"] = json!(-1), "not a record"),
        (|record| record["pieces"][0]["first_sample"] = json!(144_000), "after last_sample"),
        (|record| record["pieces"][0]["last_sample"] = json!(u64::MAX), "at most"),
        (|record| { record["pieces"][0]["first_sample"] = json!(0); record["pieces"][0]["last_sample"] = json!(MOST_SAMPLES - 1) }, "at most"),
        (|record| record["pieces"][0]["gap_before_samples"] = json!(u64::MAX), "at most"),
        (|record| record["pieces"][0]["tracks"] = json!([]), "tracks"),
        (|record| record["pieces"][0]["tracks"] = json!([1]), "tracks"),
        (|record| record["pieces"][0]["tracks"] = json!([0, 1]), "the first track is 1"),
        (|record| record["pieces"][0]["gain_decibels"] = json!(40.1), "gain_decibels"),
        (|record| record["pieces"][0]["gain_decibels"] = json!("loud"), "not a record"),
        (|record| record["pieces"][0]["fade_in"] = json!({"samples": 48_000, "shape": "linear"}), "longer than the piece"),
        (|record| record["pieces"][0]["fade_in"] = json!({"samples": u64::MAX, "shape": "linear"}), "longer than the piece"),
        (|record| record["pieces"][0]["fade_in"]["shape"] = json!("elastic"), "elastic"),
        (|record| record["pieces"][0]["fade_out"] = json!({"samples": 1, "shape": "linear"}), "fade_out"),
        (|record| record["pieces"][0]["crossfade_before"] = json!({"samples": 1, "shape": "linear"}), "crossfade"),
        (|record| record["pieces"][1]["gap_before_samples"] = json!(1), "gap_before_samples"),
        (|record| record["pieces"][0]["source"]["kind"] = json!("file"), "file"),
        (|record| record["pieces"][0]["source"]["audio_sha256"] = json!("é".repeat(32)), "hexadecimal"),
        (|record| record["pieces"][1]["source"]["audio_sha256"] = json!("a".repeat(64)), "no audio"),
    ];
    for (number, (change, reason)) in changes.into_iter().enumerate() {
        let refused = read_with(change).unwrap_err();
        assert!(refused.contains(reason), "change {number}: {refused}");
    }
    let mut made = clip(9, vec![piece(1, 0, 9)]);
    for gain in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        made.pieces[0].gain_decibels = Some(gain);
        assert!(made.write().is_err());
    }
}

#[test]
fn hostile_text_is_refused_and_never_stops_the_program() {
    let with_field = |field: &str| FIRST_VERSION.replacen('{', &format!("{{{field},"), 1);
    for text in [
        String::new(), "null".into(), "[]".into(), "{}".into(), "\u{0}".into(),
        "[".repeat(1_000_000),
        with_field(&format!(r#""deep": {}{}"#, "[".repeat(100_000), "]".repeat(100_000))),
        with_field(r#""huge": 1e999"#),
        with_field(r#""schema": "wbs-virtual-clip/1""#),
        with_field(r#""uuid": "0195d3a0-0000-7000-8000-000000000009""#),
        " ".repeat(MOST_TEXT + 1),
    ] {
        let refused = Clip::read(&text).unwrap_err().to_string();
        assert!(refused.len() < 2000, "a short reason");
    }
    let long = "x".repeat(1 << 20);
    assert!(read_with(|record| record["pieces"][0]["source"]["kind"] = json!(long)).unwrap_err().len() < 2000);
    assert!(read_with(|record| record["schema"] = json!(long)).unwrap_err().len() < 2000);
    // The record cut short at each byte, and with each byte changed: refused or read, never a panic.
    for at in 0..FIRST_VERSION.len() {
        if let Some(cut) = FIRST_VERSION.get(..at) {
            assert!(Clip::read(cut).is_err() || cut.trim_end() == FIRST_VERSION.trim_end());
        }
        for byte in *b"0-9\"}],e" {
            let mut bytes = FIRST_VERSION.as_bytes().to_vec();
            bytes[at] = byte;
            if let Ok(made) = Clip::read(&String::from_utf8_lossy(&bytes)) {
                made.write().unwrap();
            }
        }
    }
}

#[test]
fn what_is_built_in_code_is_checked_before_it_is_written() {
    let mut made = clip(9, vec![piece(1, 0, 9)]);
    made.other.insert("name".into(), json!("a known field"));
    assert!(made.write().unwrap_err().to_string().contains("known one"));
    made.other = Default::default();
    made.pieces[0].other.insert("first_sample".into(), json!(3));
    assert!(made.write().is_err());
    let made = clip(9, vec![piece(1, 0, 9); MOST_PIECES]);
    assert_eq!(Clip::read(&made.write().unwrap()).unwrap(), made);
    assert!(clip(9, vec![piece(1, 0, 9); MOST_PIECES + 1]).write().is_err());
    let long = clip(9, vec![piece(1, 0, MOST_SAMPLES / 2), Piece { gap_before_samples: Some(MOST_SAMPLES), ..piece(1, 0, 0) }]);
    assert!(long.write().is_err());
}
