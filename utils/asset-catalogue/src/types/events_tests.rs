// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the events and actions (WardBeckSystems/WBSps.ca-Site-building-tools#190).

use super::*;
use crate::tests::{check_schema, found, operator, privileged, Folder, EXPORT, TAKE};
use serde_json::{json, Value};

/// A cue at a position, a tally that lasts with its timecode, an event with dates and no position, and two actions.
fn all() -> [Value; 5] {
    [
        json!({"kind": "event", "type": {"label": "cue"}, "names": [{"language": "en", "text": "Cue 12"}], "position": {"sample": 480_000, "sample_rate": 48_000}}),
        json!({
            "kind": "event", "type": {"label": "tally", "link": "https://ward-beck.ca/tally"}, "note": "camera 2",
            "position": {"sample": 960_000, "sample_rate": 48_000, "duration_samples": 96_000, "timecode": {"value": "10:00:20;00", "edit_rate": 30, "factor_numerator": 1000, "factor_denominator": 1001, "drop_frame": true}},
        }),
        json!({
            "kind": "event", "names": [{"language": "en", "text": "Winter festival"}, {"language": "fr-CA", "text": "Festival d’hiver"}], "descriptions": [{"language": "en", "text": "Three days"}],
            "identifier": "urn:festival:7", "start_date": "2026-12-28", "end_date": "2026-12-30",
        }),
        json!({"kind": "action", "type": {"label": "opens the microphone"}, "position": {"sample": 0, "sample_rate": 48_000}}),
        json!({
            "kind": "action", "type": {"label": "starts to sing"}, "position": {"sample": 4_800, "sample_rate": 48_000, "timecode": {"value": "10:00:00:02"}},
            "agent": {"who": "person", "names": [{"text": "A. Person"}], "link": "https://ward-beck.ca/people/1", "agreed": true},
        }),
    ]
}

fn events(asset: &Value) -> Vec<Value> {
    asset["entries"]["events"].as_array().unwrap().iter().map(|entry| entry["value"].clone()).collect()
}

/// The "done when" of the issue: in the catalogue and in the document.
#[test]
fn a_cue_event_sits_at_its_sample_position() {
    let folder = Folder::new("events");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let [cue, ..] = all();
    let asset = store.add(TAKE, "events", &cue, &operator()).unwrap();
    assert_eq!(asset["entries"]["events"][0]["value"]["position"], json!({"sample": 480_000, "sample_rate": 48_000}));
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    let expected = "<ebucore:part><ebucore:event typeLabel=\"cue\"><ebucore:name xml:lang=\"en\">Cue 12</ebucore:name></ebucore:event><ebucore:partStartTime><ebucore:editUnitNumber editRate=\"48000\">480000</ebucore:editUnitNumber></ebucore:partStartTime></ebucore:part>";
    assert!(document.contains(expected), "{document}");
}

#[test]
fn every_event_and_action_goes_through_a_document() {
    let folder = Folder::new("events-document");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    store.register_asset(EXPORT).unwrap();
    for event in all() {
        store.add(TAKE, "events", &event, &privileged("operator")).unwrap();
    }
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    let (imported, asset) = store.import_ebucore(EXPORT, &document, &privileged("import")).unwrap();
    // A document does not say that a person agreed to be named, so the person is private again.
    let mut expected = all();
    expected[4]["agent"].as_object_mut().unwrap().remove("agreed");
    assert_eq!(events(&asset), expected);
    assert!(imported.not_read.is_empty(), "{imported:?}");
    // The same document into its own asset adds nothing.
    let (own, _) = store.import_ebucore(TAKE, &document, &privileged("import")).unwrap();
    assert_eq!((own.added, own.known > 0, own.not_read), (0, true, vec![]));
    for (words, count) in [("cue 12", 2), ("hiver", 2), ("tally", 2), ("camera", 2), ("person", 2)] {
        assert_eq!(found(&store, words).len(), count, "{words}");
    }
}

#[test]
fn an_action_leaves_without_a_person_who_did_not_agree() {
    let folder = Folder::new("events-person");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let [.., mut action] = all();
    action["agent"].as_object_mut().unwrap().remove("agreed");
    let asset = store.add(TAKE, "events", &action, &privileged("operator")).unwrap();
    let entry = &asset["entries"]["events"][0];
    assert_eq!(entry["value"], action, "it is kept and shown here");
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    // Neither the name nor the link, which says who it is just as well.
    assert!(document.contains("starts to sing") && document.contains("<ebucore:relatedAgent/>") && !document.contains("Person") && !document.contains("people/1"), "{document}");
    // The document without the person is no second action.
    assert_eq!(store.import_ebucore(TAKE, &document, &privileged("import")).unwrap().0.added, 0);
    action["agent"]["agreed"] = json!(true);
    store.change(TAKE, entry["entry_id"].as_i64().unwrap(), &action, &privileged("operator")).unwrap();
    assert!(store.ebucore(TAKE).unwrap().contains("<ebucore:name>A. Person</ebucore:name>"));
}

#[test]
fn what_a_document_has_more_is_told() {
    let folder = Folder::new("events-import");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let time = r#"<timestamp><editUnitNumber editRate="48000">1</editUnitNumber></timestamp>"#;
    let document = format!(
        r#"<ebuCoreMain xmlns="urn:ebu:metadata-schema:ebucore"><coreMetadata>
        <event typeLabel="cue"><location><name>Hall</name></location></event>
        <event/>
        <action typeLabel="runs"><relatedAgent><contactDetails><birthDate>2000-01-01</birthDate></contactDetails></relatedAgent>{time}</action>
        <action typeLabel="stops"><relatedAgent/><timestamp><timecode>10:00:00:00</timecode></timestamp></action>
        </coreMetadata></ebuCoreMain>"#
    );
    let (imported, asset) = store.import_ebucore(TAKE, &document, &operator()).unwrap();
    assert_eq!(events(&asset), [json!({"kind": "event", "type": {"label": "cue"}}), json!({"kind": "action", "type": {"label": "runs"}, "position": {"sample": 1, "sample_rate": 48_000}})]);
    for reason in ["event: not kept: location", "an event needs a type", "relatedAgent needs a name or a link", "only the timecode 10:00:00:00"] {
        assert_eq!(imported.not_read.iter().filter(|told| told.contains(reason)).count(), 1, "{reason}: {imported:?}");
    }
}

#[test]
fn a_wrong_event_is_refused_with_its_reason() {
    let position = json!({"sample": 0, "sample_rate": 48_000});
    let label = json!({"label": "cue"});
    for (event, reason) in [
        (json!({"kind": "event"}), "needs a type"),
        (json!({"kind": "event", "type": label, "agent": {"who": "person", "names": [{"text": "A. Person"}]}}), "only an action"),
        (json!({"kind": "event", "type": label, "start_date": "2026-02-30"}), "is not a date"),
        (json!({"kind": "event", "type": label, "start_date": "2026-12-30", "end_date": "2026-12-01"}), "ends before"),
        (json!({"kind": "event", "type": label, "identifier": "7"}), "is not a link"),
        (json!({"kind": "event", "type": label, "position": {"sample": 0}}), "missing field"),
        (json!({"kind": "event", "type": label, "position": {"sample": -1, "sample_rate": 48_000}}), "0 or more"),
        (json!({"kind": "action", "type": label}), "a type and a position"),
        (json!({"kind": "action", "position": position}), "a type and a position"),
        (json!({"kind": "action", "type": label, "position": position, "note": "loud"}), "has only"),
        (json!({"kind": "action", "type": label, "position": position, "agent": {"who": "person"}}), "a name or a link"),
        (json!({"kind": "action", "type": label, "position": position, "agent": {"who": "organisation", "names": [{"text": "B"}], "agreed": true}}), "only for a person"),
        (json!({"kind": "emotion", "type": label}), "unknown variant"),
    ] {
        let result = (crate::DataType::of::<Event>().check)(&event);
        assert!(matches!(&result, Err(crate::Error::Refused(told)) if told.contains(reason)), "{event}: {result:?}");
    }
}
