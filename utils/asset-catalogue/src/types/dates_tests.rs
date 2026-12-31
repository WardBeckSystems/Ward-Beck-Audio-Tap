// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the dates (WardBeckSystems/WBSps.ca-Site-building-tools#176).

use super::*;
use crate::tests::{check_schema, found, operator, values_of, Folder, EXPORT, TAKE};

fn issued(date: &str, time: &str, broadcast_day: Option<&str>) -> Value {
    let mut value = json!({"kind": "issued", "dates": {"date": date, "time": time}});
    if let Some(day) = broadcast_day {
        value["broadcast_day"] = json!(day);
    }
    value
}

/// Gives (asset, date, time) of each item of a broadcast day.
fn items(store: &Store, day: &str) -> Vec<(String, String, String)> {
    let text = |value: &Value| value.as_str().unwrap_or("-").to_string();
    store.broadcast_day(day).unwrap().as_array().unwrap().iter().map(|item| (text(&item["uuid"]), text(&item["date"]), text(&item["time"]))).collect()
}

/// The "done when" of the issue.
#[test]
fn an_item_at_one_in_the_morning_sorts_into_the_broadcast_day_before() {
    let folder = Folder::new("dates-day");
    let store = folder.store();
    let morning = "019b7212-0000-7000-8000-000000000003";
    for asset in [TAKE, EXPORT, morning] {
        store.register_asset(asset).unwrap();
    }
    // Entered out of order: the item at 1 a.m., the late evening before it, and the morning after it.
    store.add(TAKE, "dates", &issued("2026-12-31", "01:00:00-05:00", Some("2026-12-30")), &operator()).unwrap();
    store.add(EXPORT, "dates", &issued("2026-12-30", "23:00:00-05:00", None), &operator()).unwrap();
    store.add(morning, "dates", &issued("2026-12-31", "07:00:00-05:00", None), &operator()).unwrap();
    let item = |asset: &str, date: &str, time: &str| (asset.to_string(), date.to_string(), time.to_string());
    assert_eq!(items(&store, "2026-12-30"), [item(EXPORT, "2026-12-30", "23:00:00-05:00"), item(TAKE, "2026-12-31", "01:00:00-05:00")]);
    assert_eq!(items(&store, "2026-12-31"), [item(morning, "2026-12-31", "07:00:00-05:00")]);
    // The broadcast day goes through a document and still sorts so in another asset. The clock time stays what it was.
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    let part = "<ebucore:date><ebucore:issued date=\"2026-12-31\" time=\"01:00:00-05:00\"/><ebucore:alternative typeLabel=\"Broadcast day\" date=\"2026-12-30\"/></ebucore:date>";
    assert!(document.contains(part), "{document}");
    let other = "019b7212-0000-7000-8000-000000000004";
    store.register_asset(other).unwrap();
    let (imported, asset) = store.import_ebucore(other, &document, &operator()).unwrap();
    assert_eq!(values_of(&asset, "dates"), [issued("2026-12-31", "01:00:00-05:00", Some("2026-12-30"))]);
    assert!(imported.not_read.is_empty(), "{imported:?}");
    assert_eq!(items(&store, "2026-12-30").len(), 3);
}

#[test]
fn items_of_two_zones_sort_by_the_moment_and_one_with_no_time_is_first() {
    let folder = Folder::new("dates-zones");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    for (date, time) in [("2026-12-30", "20:00:00-05:00"), ("2026-12-31", "00:30:00Z"), ("2026-12-30", "18:00:00.500-05:00")] {
        store.add(TAKE, "dates", &issued(date, time, Some("2026-12-30")), &operator()).unwrap();
    }
    store.add(TAKE, "dates", &json!({"kind": "planned", "dates": {"start_date": "2026-12-30", "end_date": "2027-01-02"}}), &operator()).unwrap();
    let times: Vec<_> = items(&store, "2026-12-30").into_iter().map(|item| item.2).collect();
    assert_eq!(times, ["-", "18:00:00.500-05:00", "00:30:00Z", "20:00:00-05:00"]);
    assert!(store.broadcast_day("today").is_err() && store.broadcast_day("2026-12-30Z").is_err());
}

#[test]
fn every_kind_of_date_comes_back_from_a_document() {
    let folder = Folder::new("dates-kinds");
    let store = folder.store();
    for asset in [TAKE, EXPORT] {
        store.register_asset(asset).unwrap();
    }
    let all: Vec<Value> = KINDS
        .iter()
        .map(|kind| {
            let mut date = json!({"kind": kind, "dates": {"date": "2026-12-30", "time": "20:15:00-05:00"}, "broadcast_day": "2026-12-30", "precision": "minute", "note": "by the studio clock"});
            if *kind == ALTERNATIVE {
                date["type"] = json!({"label": "Rehearsal"});
            }
            date
        })
        .collect();
    for date in &all {
        store.add(TAKE, "dates", date, &operator()).unwrap();
    }
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    let (imported, asset) = store.import_ebucore(EXPORT, &document, &operator()).unwrap();
    assert_eq!(values_of(&asset, "dates"), all);
    assert!(imported.not_read.is_empty(), "{imported:?}");
    assert_eq!(store.import_ebucore(EXPORT, &document, &operator()).unwrap().0.added, 0);
    assert_eq!(found(&store, "rehearsal").len(), 2);
}

#[test]
fn many_dates_in_one_element_are_read_and_what_is_lost_is_told() {
    let folder = Folder::new("dates-many");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let document = r#"<e:ebuCoreMain xmlns:e="urn:ebu:metadata-schema:ebucore" xmlns:dc="http://purl.org/dc/elements/1.1/"><e:coreMetadata>
        <e:date precision="day"><e:created date="2026-12-29"/><e:issued date="2026-12-30" time="01:00:00"/><e:alternative typeLabel="broadcast day" date="2026-12-29"/><e:note>two</e:note></e:date>
        <e:date typeLabel="recorded"><dc:date>2026</dc:date></e:date><e:date><e:planned time="09:00:00"/></e:date></e:coreMetadata></e:ebuCoreMain>"#;
    let (imported, asset) = store.import_ebucore(TAKE, document, &operator()).unwrap();
    assert_eq!(values_of(&asset, "dates"), [
        json!({"kind": "created", "dates": {"date": "2026-12-29"}}),
        json!({"kind": "issued", "dates": {"date": "2026-12-30"}}),
        // Nobody can say to which of the two it belongs.
        json!({"kind": "alternative", "type": {"label": "broadcast day"}, "dates": {"date": "2026-12-29"}}),
    ]);
    let told = imported.not_read.join("\n");
    for part in ["note, precision", "the time of issued", "does not say what happened", "needs a date"] {
        assert!(told.contains(part), "{part}\n{told}");
    }
}

#[test]
fn a_wrong_date_is_refused_with_its_reason() {
    for (date, reason) in [
        (json!({"kind": "born", "dates": {"date": "2026-12-30"}}), "kind is one of"),
        (json!({"kind": "created", "dates": {}}), "needs a date"),
        (json!({"kind": "created"}), "missing field"),
        (json!({"kind": "created", "dates": {"date": "2026-02-30"}}), "not in the form"),
        (json!({"kind": "created", "dates": {"date": "2026-12-30", "time": "01:00:00"}}), "needs its zone"),
        (json!({"kind": "created", "dates": {"start_date": "2026-12-30", "end_time": "01:00:00"}}), "needs its zone"),
        (json!({"kind": "alternative", "dates": {"date": "2026-12-30"}}), "needs its type"),
        (json!({"kind": "created", "type": {"label": "x"}, "dates": {"date": "2026-12-30"}}), "no other date has one"),
        (json!({"kind": "issued", "dates": {"date": "2026-12-30"}, "broadcast_day": "30 December"}), "not in the form"),
        (json!({"kind": "issued", "dates": {"date": "2026-12-30"}, "broadcast_day": "2026-12-28"}), "more than one day"),
        (json!({"kind": "issued", "dates": {"year": "2026"}, "broadcast_day": "2026-12-28"}), "needs its date"),
        (json!({"kind": "issued", "dates": {"date": "2026-12-30"}, "note": ""}), "is empty"),
        (json!({"kind": "issued", "dates": {"date": "2026-12-30"}, "day": "2026-12-28"}), "unknown field"),
    ] {
        let result = (crate::DataType::of::<AssetDate>().check)(&date);
        assert!(matches!(&result, Err(Error::Refused(told)) if told.contains(reason)), "{date}: {result:?}");
    }
}

#[test]
fn the_days_beside_a_month_a_year_and_a_leap_day_are_one_apart() {
    for (day, next) in [("2026-12-31", "2027-01-01"), ("2026-02-28", "2026-03-01"), ("2028-02-29", "2028-03-01"), ("2028-02-28", "2028-02-29"), ("2000-02-29", "2000-03-01"), ("2026-07-31", "2026-08-01")] {
        assert_eq!(day_number(next) - day_number(day), 1, "{day}");
    }
}

/// Writes a finished take with the chunks `bext`, `fmt `, iXML and `data`. `started`: what SPROCKETS writes as the start of the capture.
fn write_take(path: &std::path::Path, uuid: &str, day: &str, started: Option<&str>) {
    let audio = [0u8; 6];
    let mut broadcast = vec![0u8; 602];
    broadcast[320..330].copy_from_slice(day.as_bytes());
    // The time of UTC (Coordinated Universal Time), as SPROCKETS writes it there: on its own it would be read as another day.
    broadcast[330..338].copy_from_slice(b"01:15:00");
    let started = started.map(|started| format!("<CAPTURE_START>{started}</CAPTURE_START>")).unwrap_or_default();
    let identity = format!("<BWFXML><FILE_UID>{uuid}</FILE_UID><WARD_BECK>{started}<AUDIO_SHA256>{}</AUDIO_SHA256></WARD_BECK></BWFXML>", crate::tests::sha256(&audio));
    let format = [&[1, 0, 1, 0][..], &48_000u32.to_le_bytes(), &144_000u32.to_le_bytes(), &[3, 0, 24, 0]].concat();
    let chunk = |name: &[u8], content: &[u8]| [name, &(content.len() as u32).to_le_bytes(), content, &vec![0; content.len() % 2]].concat();
    let body = [b"WAVE".to_vec(), chunk(b"bext", &broadcast), chunk(b"fmt ", &format), chunk(b"iXML", identity.as_bytes()), chunk(b"data", &audio)].concat();
    std::fs::write(path, chunk(b"RIFF", &body)).unwrap();
}

/// "Record creation at capture; store with time zone" (WardBeckSystems/WBSps.ca-Site-building-tools#176): a take of SPROCKETS
/// says when it started, with the zone of the clock of its computer, and the catalogue keeps that when the take is registered.
#[test]
fn a_take_is_registered_with_the_moment_of_its_capture_and_its_zone() {
    let folder = Folder::new("dates-capture");
    let store = folder.store();
    let created = |asset: &Value| -> Vec<Value> { asset["entries"]["dates"].as_array().unwrap().iter().map(|entry| json!([entry["value"], entry["source"]["kind"]])).collect() };
    let take = folder.0.join("take.wav");
    write_take(&take, TAKE, "2026-12-30", Some("2026-12-30T20:15:00-05:00"));
    let asset = store.register_file(&take).unwrap();
    assert_eq!(created(&asset), [json!([{"kind": "created", "dates": {"date": "2026-12-30", "time": "20:15:00-05:00"}}, "file"])]);
    let document = store.ebucore(TAKE).unwrap();
    crate::tests::check_schema(&folder, &document);
    assert!(document.contains("<ebucore:created date=\"2026-12-30\" time=\"20:15:00-05:00\"/>"), "{document}");
    // A file of another recorder, and a start that is not a moment with a zone: the day of the chunk bext, and no time.
    for (name, uuid, started) in [("other.wav", EXPORT, None), ("wrong.wav", "019b7212-0000-7000-8000-000000000003", Some("2026-12-30T20:15:00")), ("worse.wav", "019b7212-0000-7000-8000-000000000004", Some("yesterday"))] {
        let path = folder.0.join(name);
        write_take(&path, uuid, "2026:12:29", started);
        assert_eq!(created(&store.register_file(&path).unwrap()), [json!([{"kind": "created", "dates": {"date": "2026-12-29"}}, "file"])], "{name}");
    }
}
