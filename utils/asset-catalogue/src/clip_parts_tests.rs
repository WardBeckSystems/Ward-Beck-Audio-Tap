// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The test of a virtual clip as parts (WardBeckSystems/WBSps.ca-Site-building-tools#191), with a record that
//! `utils/virtual-clips` wrote.

use crate::tests::{check_schema, operator, Folder, EXPORT, TAKE};
use serde_json::{json, Value};
use wbs_virtual_clips::{Clip, Piece, Source, SourceKind};

const CLIP: &str = "019b7212-0000-7000-8000-000000000099";
const INNER_CLIP: &str = "019b7212-0000-7000-8000-000000000098";
const NOT_HERE: &str = "019b7212-0000-7000-8000-000000000097";

/// Gives the record of a clip as the crate of the clips writes it: the take twice, the export at another sample rate, a recording
/// that the catalogue does not have, and another clip.
fn record() -> Value {
    let piece = |kind: SourceKind, source: &str, rate: u32, first: u64, last: u64| Piece::new(Source::new(kind, source.parse().unwrap(), rate), first, last, vec![Some(1)]);
    let pieces = vec![
        piece(SourceKind::Asset, TAKE, 48_000, 144_000, 215_999),
        piece(SourceKind::Asset, TAKE, 48_000, 480_000, 480_000),
        piece(SourceKind::Asset, EXPORT, 48_000, 0, 47_999),
        piece(SourceKind::Asset, NOT_HERE, 48_000, 0, 9),
        piece(SourceKind::Clip, INNER_CLIP, 48_000, 0, 9),
    ];
    let written = json!({"schema": "wbs-virtual-clip/1", "uuid": CLIP, "name": "Cue 12", "sample_rate": 48_000, "pieces": pieces});
    // Read and written by the crate of the clips: the record is one that it accepts, in its own form.
    serde_json::from_str(&Clip::read(&written.to_string()).unwrap().write().unwrap()).unwrap()
}

/// The "done when" of the issue, from the record of a clip to the document.
#[test]
fn the_record_of_a_virtual_clip_exports_as_parts_with_start_and_duration() {
    let folder = Folder::new("clip-parts");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    store.register_asset(EXPORT).unwrap();
    let answer = store.keep_clip_as_parts(&record(), &operator()).unwrap();
    assert_eq!(answer["clip"], CLIP);
    let kept: Vec<(&str, i64, i64, bool)> = answer["parts"].as_array().unwrap().iter().map(|part| (part["asset"].as_str().unwrap(), part["position"]["sample"].as_i64().unwrap(), part["position"]["duration_samples"].as_i64().unwrap(), part["known"].as_bool().unwrap())).collect();
    assert_eq!(kept, [(TAKE, 144_000, 72_000, false), (TAKE, 480_000, 1, false), (EXPORT, 0, 48_000, false)]);
    assert!(answer["parts"].as_array().unwrap().iter().all(|part| part["entry_id"].is_i64()), "{answer}");
    let not_kept: Vec<&str> = answer["not_kept"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert_eq!(not_kept.len(), 2, "{not_kept:?}");
    assert!(not_kept[0].starts_with("piece 4") && not_kept[0].contains(NOT_HERE) && not_kept[1].starts_with("piece 5") && not_kept[1].contains(INNER_CLIP), "{not_kept:?}");

    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    for expected in [
        "<ebucore:part typeLabel=\"virtual clip\" partName=\"Cue 12\">".to_string(),
        format!("<dc:identifier>urn:uuid:{CLIP}</dc:identifier>"),
        "<ebucore:partStartTime><ebucore:editUnitNumber editRate=\"48000\">144000</ebucore:editUnitNumber></ebucore:partStartTime>".into(),
        "<ebucore:partDuration><ebucore:editUnitNumber editRate=\"48000\">72000</ebucore:editUnitNumber></ebucore:partDuration>".into(),
        "<ebucore:partStartTime><ebucore:editUnitNumber editRate=\"48000\">480000</ebucore:editUnitNumber></ebucore:partStartTime>".into(),
    ] {
        assert!(document.contains(&expected), "{expected} is not in\n{document}");
    }
    // The same record a second time adds nothing.
    let again = store.keep_clip_as_parts(&record(), &operator()).unwrap();
    assert!(again["parts"].as_array().unwrap().iter().all(|part| part["known"] == true), "{again}");
    assert_eq!(store.asset(TAKE).unwrap()["entries"]["parts"].as_array().unwrap().len(), 2);
    // A record that the crate of the clips refuses is refused here, and nothing is kept.
    let mut wrong = record();
    wrong["pieces"][0]["last_sample"] = json!(0);
    assert!(store.keep_clip_as_parts(&wrong, &operator()).is_err());
    assert_eq!(store.asset(EXPORT).unwrap()["entries"]["parts"].as_array().unwrap().len(), 1);
}
