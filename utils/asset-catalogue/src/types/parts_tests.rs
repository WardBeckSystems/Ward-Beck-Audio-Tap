// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the parts (WardBeckSystems/WBSps.ca-Site-building-tools#191).

use super::*;
use crate::tests::{check_schema, found, operator, privileged, Folder, EXPORT, TAKE};
use serde_json::{json, Value};

const CLIP: &str = "019b7212-0000-7000-8000-000000000031";

/// A virtual clip, a chapter with every field, and a marker.
fn all() -> [Value; 3] {
    [
        json!({"position": {"sample": 144_000, "sample_rate": 48_000, "duration_samples": 72_000}, "name": "Cue 12", "type": {"label": "virtual clip"}, "clip": CLIP}),
        json!({
            "position": {"sample": 0, "sample_rate": 96_000, "duration_samples": 9_600_000, "timecode": {"value": "10:00:00:00", "edit_rate": 25}},
            "name": "First half", "definition": "Until the <break>", "type": {"label": "chapter", "link": "https://ward-beck.ca/chapter"},
            "titles": [{"language": "en", "text": "First half"}, {"language": "fr-CA", "text": "Première partie"}], "identifier": "chapter-1", "number": 1, "total_number": 2,
        }),
        json!({"position": {"sample": 4_800, "sample_rate": 48_000}, "type": {"label": "marker"}}),
    ]
}

fn parts(asset: &Value) -> Vec<Value> {
    asset["entries"]["parts"].as_array().unwrap().iter().map(|entry| entry["value"].clone()).collect()
}

/// The "done when" of the issue. The clip itself is of another crate (#160): here is the part that names it.
#[test]
fn a_virtual_clip_exports_as_a_part_with_its_start_and_duration_in_samples() {
    let folder = Folder::new("parts");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let [clip, ..] = all();
    store.add(TAKE, "parts", &clip, &operator()).unwrap();
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    for expected in [
        "<ebucore:part typeLabel=\"virtual clip\" partName=\"Cue 12\">".to_string(),
        format!("<dc:identifier>urn:uuid:{CLIP}</dc:identifier>"),
        "<ebucore:partStartTime><ebucore:editUnitNumber editRate=\"48000\">144000</ebucore:editUnitNumber></ebucore:partStartTime>".into(),
        "<ebucore:partDuration><ebucore:editUnitNumber editRate=\"48000\">72000</ebucore:editUnitNumber></ebucore:partDuration></ebucore:part>".into(),
    ] {
        assert!(document.contains(&expected), "{expected}\n{document}");
    }
}

#[test]
fn every_part_goes_through_a_document() {
    let folder = Folder::new("parts-document");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    store.register_asset(EXPORT).unwrap();
    for part in all() {
        store.add(TAKE, "parts", &part, &privileged("operator")).unwrap();
    }
    // An event at a position is in a part of the document, and is no part of the asset.
    store.add(TAKE, "events", &json!({"kind": "event", "type": {"label": "cue"}, "position": {"sample": 7, "sample_rate": 48_000, "timecode": {"value": "10:00:00:00"}}}), &privileged("operator")).unwrap();
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    let (imported, asset) = store.import_ebucore(EXPORT, &document, &privileged("import")).unwrap();
    assert_eq!((parts(&asset), asset["entries"]["events"].as_array().unwrap().len()), (all().to_vec(), 1));
    assert!(imported.not_read.is_empty(), "{imported:?}");
    assert_eq!(store.import_ebucore(TAKE, &document, &privileged("import")).unwrap().0.added, 0);
    for words in ["premiere partie", "marker", "cue 12", "until", CLIP] {
        assert_eq!(found(&store, words).len(), 2, "{words}");
    }
}

#[test]
fn what_a_document_has_more_is_told() {
    let folder = Folder::new("parts-import");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let start = |count: u32| format!(r#"<partStartTime><editUnitNumber editRate="48000">{count}</editUnitNumber></partStartTime>"#);
    let document = format!(
        r#"<ebuCoreMain xmlns="urn:ebu:metadata-schema:ebucore" xmlns:dc="http://purl.org/dc/elements/1.1/"><coreMetadata>
        <part partName="scene"><description/><identifier typeLabel="house"><dc:identifier>7</dc:identifier></identifier><part partName="inner">{inner}</part>{outer}<partEndTime><editUnitNumber editRate="48000">30</editUnitNumber></partEndTime></part>
        <part partName="audio format"><format/></part>
        <part partName="in seconds"><partStartTime><normalPlayTime>00:00:01</normalPlayTime></partStartTime></part>
        <part partName="two rates">{outer}<partDuration><editUnitNumber editRate="96000">30</editUnitNumber></partDuration></part>
        <part>{outer}</part></coreMetadata></ebuCoreMain>"#,
        inner = start(2),
        outer = start(10)
    );
    let (imported, asset) = store.import_ebucore(TAKE, &document, &operator()).unwrap();
    assert_eq!(parts(&asset), [json!({"position": {"sample": 10, "sample_rate": 48_000, "duration_samples": 20}, "name": "scene"})]);
    for reason in ["part: not kept: description, part", "an identifier that is no UUID", "a part has no start", "the time is not in samples", "at the rate of the start", "needs a name"] {
        assert!(imported.not_read.iter().any(|told| told.contains(reason)), "{reason}: {imported:?}");
    }
}

#[test]
fn a_wrong_part_is_refused_with_its_reason() {
    let position = json!({"sample": 0, "sample_rate": 48_000});
    for (part, reason) in [
        (json!({"name": "Cue"}), "missing field"),
        (json!({"position": position}), "needs a name"),
        (json!({"position": position, "clip": CLIP}), "needs its duration"),
        (json!({"position": position, "clip": "clip 7"}), "is the UUID"),
        (json!({"position": position, "name": "Cue", "identifier": "cue 7"}), "letters, digits"),
        (json!({"position": position, "name": ""}), "is empty"),
        (json!({"position": {"sample": 0, "sample_rate": 25}, "name": "Cue"}), "is not from 8000"),
        (json!({"position": position, "titles": [{"language": "en", "text": "A"}, {"language": "en", "text": "B"}]}), "two texts"),
    ] {
        let result = (crate::DataType::of::<Part>().check)(&part);
        assert!(matches!(&result, Err(crate::Error::Refused(told)) if told.contains(reason)), "{part}: {result:?}");
    }
}
