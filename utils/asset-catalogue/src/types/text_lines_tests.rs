// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the timed text (WardBeckSystems/WBSps.ca-Site-building-tools#192).

use super::*;
use crate::tests::{check_schema, found, operator, privileged, Folder, EXPORT, TAKE};
use serde_json::{json, Value};

/// A review note with its author, a caption that lasts, with every field, and a note with nothing but its text and time.
fn all() -> [Value; 3] {
    [
        json!({
            "text": "The alto is too loud <here>", "language": "en", "position": {"sample": 1_440_000, "sample_rate": 48_000}, "type": {"label": "review note"},
            "agent": {"who": "person", "names": [{"text": "A. Person"}], "agreed": true},
        }),
        json!({
            "text": "Bonsoir\nà tous", "language": "fr-CA", "type": {"label": "caption", "link": "https://ward-beck.ca/caption"},
            "position": {"sample": 96_000, "sample_rate": 48_000, "duration_samples": 48_000, "timecode": {"value": "10:00:02:00", "edit_rate": 25}},
            "agent": {"who": "organisation", "names": [{"text": "Ward & Beck"}], "link": "https://ward-beck.ca"}, "link": "https://ward-beck.ca/captions/1", "identifier": "caption 1", "order": "1",
        }),
        json!({"text": "door", "position": {"sample": 0, "sample_rate": 44_100}}),
    ]
}

fn lines(asset: &Value) -> Vec<Value> {
    asset["entries"]["text_lines"].as_array().unwrap().iter().map(|entry| entry["value"].clone()).collect()
}

/// The "done when" of the issue. The author agreed to be named; without that the note leaves with no author (the next test).
#[test]
fn a_note_exports_with_its_time_and_its_author() {
    let folder = Folder::new("text-lines");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let [note, ..] = all();
    store.add(TAKE, "text_lines", &note, &operator()).unwrap();
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    let expected = "<ebucore:text>The alto is too loud &lt;here&gt;</ebucore:text><ebucore:relatedAgent><ebucore:contactDetails><ebucore:name xml:lang=\"\">A. Person</ebucore:name></ebucore:contactDetails></ebucore:relatedAgent><ebucore:timestamp><ebucore:editUnitNumber editRate=\"48000\">1440000</ebucore:editUnitNumber></ebucore:timestamp></ebucore:textLine>";
    assert!(document.contains(expected), "{document}");
}

#[test]
fn a_note_leaves_without_an_author_who_did_not_agree() {
    let folder = Folder::new("text-lines-private");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let [mut note, ..] = all();
    note["agent"].as_object_mut().unwrap().remove("agreed");
    store.add(TAKE, "text_lines", &note, &operator()).unwrap();
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    assert!(!document.contains("Person") && document.contains("alto"), "{document}");
    // Here the author is still found, and the document is no second note.
    assert_eq!(found(&store, "person").len(), 1);
    assert_eq!(store.import_ebucore(TAKE, &document, &operator()).unwrap().0.added, 0);
}

#[test]
fn a_speaker_can_be_only_a_link_and_is_then_a_person() {
    let folder = Folder::new("text-lines-link");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let document = r#"<ebuCoreMain xmlns="urn:ebu:metadata-schema:ebucore"><coreMetadata><textLine><textLink/><text>One</text><relatedAgent entityId="urn:x:7"/>
        <timestamp><editUnitNumber editRate="48000">1</editUnitNumber></timestamp></textLine></coreMetadata></ebuCoreMain>"#;
    let (imported, asset) = store.import_ebucore(TAKE, document, &operator()).unwrap();
    assert_eq!((&lines(&asset)[0]["agent"], imported.not_read), (&json!({"who": "person", "link": "urn:x:7"}), vec![]));
    assert!(!store.ebucore(TAKE).unwrap().contains("urn:x:7"));
}

#[test]
fn every_line_goes_through_a_document() {
    let folder = Folder::new("text-lines-document");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    store.register_asset(EXPORT).unwrap();
    for line in all() {
        store.add(TAKE, "text_lines", &line, &privileged("operator")).unwrap();
    }
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    let (imported, asset) = store.import_ebucore(EXPORT, &document, &privileged("import")).unwrap();
    let mut expected = all();
    expected[0]["agent"].as_object_mut().unwrap().remove("agreed");
    assert_eq!(lines(&asset), expected);
    assert!(imported.not_read.is_empty(), "{imported:?}");
    assert_eq!(store.import_ebucore(TAKE, &document, &privileged("import")).unwrap().0.added, 0);
    assert_eq!((found(&store, "bonsoir").len(), found(&store, "caption").len(), found(&store, "ward").len()), (2, 2, 2));
}

#[test]
fn a_line_with_no_time_or_with_a_box_is_told() {
    let folder = Folder::new("text-lines-import");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let time = r#"<timestamp><editUnitNumber editRate="48000">1</editUnitNumber></timestamp>"#;
    let document = format!(
        r#"<ebuCoreMain xmlns="urn:ebu:metadata-schema:ebucore"><coreMetadata>
        <textLine><textLink/><text>One</text><relatedAgent/>{time}<textLineBoxartefacttyPosition/></textLine>
        <textLine><textLink/><text>Two</text><relatedAgent/></textLine><textLine>{time}</textLine></coreMetadata></ebuCoreMain>"#
    );
    let (imported, asset) = store.import_ebucore(TAKE, &document, &operator()).unwrap();
    assert_eq!(lines(&asset), [json!({"text": "One", "position": {"sample": 1, "sample_rate": 48_000}})]);
    assert_eq!(imported.not_read, ["textLine: not kept: textLineBoxartefacttyPosition", "text_lines: a line with no time", "text_lines: a line with no text"]);
}

#[test]
fn a_wrong_line_is_refused_with_its_reason() {
    let position = json!({"sample": 0, "sample_rate": 48_000});
    for (line, reason) in [
        (json!({"text": "One"}), "missing field"),
        (json!({"text": " ", "position": position}), "is empty"),
        (json!({"text": "One", "position": position, "language": "in English"}), "not a language tag"),
        (json!({"text": "One", "position": position, "agent": {"who": "person", "names": [{"text": "B"}], "link": "B"}}), "is not a link"),
        (json!({"text": "One", "position": position, "agent": {"who": "robot", "names": [{"text": "B"}]}}), "unknown variant"),
        (json!({"text": "One", "position": position, "link": "here"}), "is not a link"),
        (json!({"text": "One", "position": position, "type": {}}), "needs a label or a link"),
        (json!({"text": "One", "position": position, "author": "B"}), "unknown field"),
    ] {
        let result = (crate::DataType::of::<TextLine>().check)(&line);
        assert!(matches!(&result, Err(crate::Error::Refused(told)) if told.contains(reason)), "{line}: {result:?}");
    }
}
