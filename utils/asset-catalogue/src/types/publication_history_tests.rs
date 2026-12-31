// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the publication history (WardBeckSystems/WBSps.ca-Site-building-tools#187), and of the rights that a
//! publication names (WardBeckSystems/WBSps.ca-Site-building-tools#185).

use super::*;
use crate::tests::{check_schema, found, operator, write_wave, Folder, EXPORT, TAKE};
use crate::{Edit, Error, Source};
use serde_json::{json, Value};

const RIGHTS_ID: &str = "urn:example:rights:7";

/// A publication with every field. It was after midnight, and is in the schedule of the day before.
fn aired() -> Value {
    json!({
        "event_id": "urn:example:as-run:1", "name": "Winter concert", "date": "2026-12-31", "time": "00:03:10-05:00", "duration": "PT58M30.5S", "schedule_date": "2026-12-30",
        "service": {"name": "Example Radio", "link": "https://example.org/radio", "type": {"label": "radio"}}, "medium": {"name": "FM", "type": {"label": "terrestrial"}},
        "channel": {"name": "Example Two", "link": "https://example.org/radio/two"}, "regions": [{"label": "Canada"}],
        "first_showing": true, "last_showing": false, "live": false, "live_production": true, "free": true, "note": "late & complete",
        "format_id": format!("urn:uuid:{TAKE}#format"), "rights_ids": [RIGHTS_ID, "urn:example:rights:8"], "related_event_ids": ["urn:example:plan:1"],
    })
}

fn system() -> Edit {
    Edit::by_system(Source::of("import"))
}

fn values(asset: &Value, data_type: &str) -> Vec<Value> {
    asset["entries"][data_type].as_array().unwrap().iter().map(|entry| entry["value"].clone()).collect()
}

/// The "done when" of #187, and that of #185.
#[test]
fn an_aired_item_shows_its_channel_time_and_format_and_the_rights_that_allow_it() {
    let folder = Folder::new("history");
    let store = folder.store();
    let path = folder.0.join("take.wav");
    write_wave(&path, TAKE, None, &[1; 300], &[]);
    store.register_file(&path).unwrap();
    store.add(TAKE, "rights", &json!({"rights_id": RIGHTS_ID, "territories": [{"label": "Canada"}], "dates": {"start_date": "2026-12-01"}, "may_leave": true}), &system()).unwrap();
    let asset = store.add(TAKE, "publication_history", &aired(), &system()).unwrap();
    let event = values(&asset, "publication_history").remove(0);
    assert_eq!(event, aired());
    assert_eq!((&event["channel"]["name"], &event["date"], &event["time"]), (&json!("Example Two"), &json!("2026-12-31"), &json!("00:03:10-05:00")));
    // Its format and its rights are those of the asset.
    assert_eq!(event["format_id"], values(&asset, "formats")[0]["format_id"]);
    assert_eq!(event["rights_ids"][0], values(&asset, "rights")[0]["rights_id"]);
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    let read = roxmltree::Document::parse(&document).unwrap();
    let with = |attribute: &str, value: &str| read.descendants().filter(|node| node.attribute(attribute) == Some(value)).count();
    let published = read.descendants().find(|node| node.has_tag_name(("urn:ebu:metadata-schema:ebucore", "publicationEvent"))).unwrap();
    assert_eq!(with("formatId", published.attribute("formatIdRef").unwrap()), 1);
    assert_eq!(with("rightsID", published.attribute("rightsIDRefs").unwrap().split(' ').next().unwrap()), 1);
    for part in ["<ebucore:publicationDate>2026-12-31</ebucore:publicationDate><ebucore:publicationTime>00:03:10-05:00</ebucore:publicationTime>", "<ebucore:scheduleDate>2026-12-30</ebucore:scheduleDate>", ">Example Two</ebucore:publicationChannel>"] {
        assert!(document.contains(part), "{part}\n{document}");
    }
    store.register_asset(EXPORT).unwrap();
    let (imported, copy) = store.import_ebucore(EXPORT, &document, &system()).unwrap();
    assert_eq!(values(&copy, "publication_history"), [aired()]);
    assert!(!imported.not_read.iter().any(|reason| reason.contains("ublication")), "{imported:?}");
    assert_eq!(found(&store, "example two").len(), 2);
}

#[test]
fn the_history_is_not_typed_by_a_person_and_two_publications_are_in_one_history() {
    let folder = Folder::new("history-two");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    assert!(matches!(store.add(TAKE, "publication_history", &aired(), &operator()), Err(Error::Refused(reason)) if reason.contains("technical tier")));
    let mut repeat = aired();
    (repeat["event_id"], repeat["date"], repeat["schedule_date"]) = (json!("urn:example:as-run:2"), json!("2027-01-02"), json!("2027-01-02"));
    for event in [aired(), repeat] {
        store.add(TAKE, "publication_history", &event, &system()).unwrap();
    }
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    assert_eq!((document.matches("<ebucore:publicationHistory>").count(), document.matches("<ebucore:publicationEvent ").count()), (1, 2));
}

#[test]
fn a_wrong_event_is_refused_and_what_a_document_has_more_is_told() {
    let without = |name: &str| {
        let mut event = aired();
        event.as_object_mut().unwrap().remove(name);
        event
    };
    let with = |name: &str, value: Value| {
        let mut event = aired();
        event[name] = value;
        event
    };
    for (event, reason) in [
        (without("event_id"), "needs its identifier"),
        (without("date"), "is not a day"),
        (with("date", json!("2026-12-31Z")), "is not a day"),
        (with("time", json!("25:00:00")), "time is not in the form"),
        (with("duration", json!("58:30")), "duration is not in the form"),
        (with("duration", json!("P1M")), "duration is not in the form"),
        (with("schedule_date", json!("2026-12-29")), "or the one before"),
        (with("schedule_date", json!("2027-01-01")), "or the one before"),
        (with("channel", json!({})), "the channel needs a name, a link or a type"),
        (json!({"event_id": "urn:a:1", "date": "2026-12-31"}), "needs a channel, a service or a medium"),
        (with("rights_ids", json!(["contract"])), "is not a link"),
        (with("station", json!("x")), "unknown field"),
    ] {
        let result = (crate::DataType::of::<Publication>().check)(&event);
        assert!(matches!(&result, Err(Error::Refused(told)) if told.contains(reason)), "{reason}: {result:?}");
    }
    let folder = Folder::new("history-more");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let document = r#"<ebuCoreMain xmlns="urn:ebu:metadata-schema:ebucore"><coreMetadata><publicationHistory><publicationEvent publicationEventId="urn:a:1"><publicationDate>2026-12-31</publicationDate>
        <publicationService linkToLogo="https://example.org/logo"><publicationServiceName>One</publicationServiceName><publicationSource><organisationName>Two</organisationName></publicationSource></publicationService>
        <publicationRegion><country typeLabel="Canada"/><countryRegion typeLabel="Quebec"/></publicationRegion><relatedPublicationEvent publicationEventId="urn:a:0"><publicationDate>2026-12-30</publicationDate></relatedPublicationEvent></publicationEvent></publicationHistory></coreMetadata></ebuCoreMain>"#;
    let (imported, asset) = store.import_ebucore(TAKE, document, &system()).unwrap();
    assert_eq!(values(&asset, "publication_history"), [json!({"event_id": "urn:a:1", "date": "2026-12-31", "service": {"name": "One"}, "regions": [{"label": "Canada"}], "related_event_ids": ["urn:a:0"]})]);
    for told in ["publicationService: not kept: linkToLogo, publicationSource", "publicationRegion: not kept: countryRegion", "relatedPublicationEvent: not kept: publicationDate"] {
        assert!(imported.not_read.contains(&told.to_string()), "{told}: {imported:?}");
    }
}

#[test]
fn a_duration_is_counted_right() {
    for (text, seconds) in [("PT58M30.5S", Some(3510.5)), ("P1DT1H", Some(90_000.0)), ("P2D", Some(172_800.0)), ("PT0S", Some(0.0)), ("P", None), ("PT", None), ("PT1H1H", None), ("PT1S1M", None), ("P1Y", None), ("PT-1S", None), ("PT1.5H", None), ("PTS", None), ("P1H", None), ("1H", None)] {
        assert_eq!(seconds_of_duration(text), seconds, "{text}");
    }
}
