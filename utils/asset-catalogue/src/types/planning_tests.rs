// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the planning (WardBeckSystems/WBSps.ca-Site-building-tools#188).

use super::*;
use crate::tests::{check_schema, operator, Folder, EXPORT, TAKE};
use crate::{Edit, Source};

/// The most seconds between a planned event and one that only its time brings to it.
const HALF_AN_HOUR: f64 = 1800.0;

/// Gives an event on the channel Two.
fn event(event_id: &str, date: &str, time: &str) -> Value {
    json!({"event_id": event_id, "date": date, "time": time, "channel": {"name": "Two"}})
}

fn parse(events: &[Value]) -> Vec<PublicationEvent> {
    events.iter().map(|event| PublicationEvent::deserialize(event).unwrap()).collect()
}

fn system() -> Edit {
    Edit::by_system(Source::of("import"))
}

/// The "done when" of the issue. The plan is for 23:58; it aired after midnight, in the schedule of the same day. The
/// as-run log here is in Coordinated Universal Time, so the date differs by more than midnight.
#[test]
fn a_planned_item_and_its_as_run_entry_reconcile_past_midnight() {
    let folder = Folder::new("planning");
    let store = folder.store();
    store.register_asset(TAKE).unwrap();
    let plan = json!({"event_id": "urn:example:plan:1", "date": "2026-12-30", "time": "23:58:00-05:00", "duration": "PT1H", "schedule_date": "2026-12-30", "channel": {"name": "Two"}});
    let second = json!({"event_id": "urn:example:plan:2", "date": "2026-12-31", "time": "01:00:00-05:00", "schedule_date": "2026-12-30", "channel": {"name": "Two"}});
    // A person plans; the log writes what happened.
    for event in [&plan, &second] {
        store.add(TAKE, "planning", event, &operator()).unwrap();
    }
    let before = store.reconcile(TAKE, HALF_AN_HOUR).unwrap();
    assert_eq!(before["planned"][0], json!({"planned": "urn:example:plan:1", "as_run": null, "matched_by": null, "late_seconds": null, "longer_seconds": null}));
    let as_run = json!({"event_id": "urn:example:as-run:1", "date": "2026-12-31", "time": "05:03:10Z", "duration": "PT58M30S", "schedule_date": "2026-12-30", "channel": {"name": "two"}});
    store.add(TAKE, "publication_history", &as_run, &system()).unwrap();
    assert_eq!(
        store.reconcile(TAKE, HALF_AN_HOUR).unwrap(),
        json!({
            "planned": [
                {"planned": "urn:example:plan:1", "as_run": "urn:example:as-run:1", "matched_by": "time", "late_seconds": 310.0, "longer_seconds": -90.0},
                {"planned": "urn:example:plan:2", "as_run": null, "matched_by": null, "late_seconds": null, "longer_seconds": null},
            ],
            "not_planned": [],
        })
    );
    // The plan is as it was, and is apart from the history in the document too.
    let document = store.ebucore(TAKE).unwrap();
    check_schema(&folder, &document);
    let read = roxmltree::Document::parse(&document).unwrap();
    let inside = |parent: &str| read.descendants().find(|node| node.tag_name().name() == parent).unwrap().children().map(|event| event.attribute("publicationEventId").unwrap().to_string()).collect::<Vec<_>>();
    assert_eq!((inside("planning"), inside("publicationHistory")), (vec!["urn:example:plan:1".into(), "urn:example:plan:2".into()], vec!["urn:example:as-run:1".to_string()]));
    store.register_asset(EXPORT).unwrap();
    let (_, copy) = store.import_ebucore(EXPORT, &document, &operator()).unwrap();
    assert_eq!((&copy["entries"]["planning"][0]["value"], &copy["entries"]["planning"][1]["value"]), (&plan, &second));
    assert!(copy["entries"]["publication_history"].as_array().unwrap().is_empty(), "a person does not import a history");
}

#[test]
fn an_identifier_decides_before_the_time_and_each_publication_is_used_once() {
    let mut late = event("urn:run:1", "2027-01-02", "09:00:00Z");
    late["related_event_ids"] = json!(["urn:plan:1"]);
    let planned = parse(&[event("urn:plan:1", "2027-01-01", "12:00:00Z"), event("urn:plan:2", "2027-01-02", "09:01:00Z"), event("urn:plan:3", "2027-01-02", "09:20:00Z")]);
    let as_run = parse(&[late, event("urn:run:2", "2027-01-02", "09:19:00Z"), event("urn:run:3", "2027-01-05", "09:00:00Z")]);
    let result = reconcile(&planned, &as_run, HALF_AN_HOUR);
    let pairs: Vec<_> = result.planned.iter().map(|one| (one.as_run.as_deref(), one.matched_by, one.late_seconds)).collect();
    // The second plan loses its publication to the third, which is nearer.
    assert_eq!(pairs, [(Some("urn:run:1"), Some(MatchedBy::Identifier), Some(75_600.0)), (None, None, None), (Some("urn:run:2"), Some(MatchedBy::Time), Some(-60.0))]);
    assert_eq!(result.not_planned, ["urn:run:3"]);
}

#[test]
fn times_that_say_too_little_bring_nothing_together() {
    let plan = event("urn:plan:1", "2026-12-31", "12:00:00-05:00");
    let on = |name: &str, value: Value| {
        let mut run = event("urn:run:1", "2026-12-31", "12:01:00-05:00");
        run[name] = value;
        run
    };
    let is_found = |plan: &Value, run: Value| reconcile(&parse(std::slice::from_ref(plan)), &parse(&[run]), HALF_AN_HOUR).planned[0].as_run.is_some();
    assert!(is_found(&plan, on("note", json!("the same"))));
    assert!(!is_found(&plan, on("time", json!("12:01:00"))), "one has no zone");
    assert!(!is_found(&plan, on("time", json!(null))), "it has no time");
    assert!(!is_found(&plan, on("time", json!("12:31:00-05:00"))), "too far apart");
    assert!(!is_found(&plan, on("channel", json!({"name": "One"}))), "another channel");
    assert!(!is_found(&plan, on("channel", json!({"link": "https://example.org/two"}))), "a link and a name do not compare");
    let mut of_the_day_before = plan.clone();
    of_the_day_before["schedule_date"] = json!("2026-12-30");
    assert!(!is_found(&of_the_day_before, on("schedule_date", json!("2026-12-31"))), "another day of the schedule");
    // Without channels the services decide, by their links.
    let service = |link: &str| json!({"event_id": "urn:a:1", "date": "2026-12-31", "time": "12:00:00", "service": {"name": "Radio", "link": link}});
    assert!(is_found(&service("https://example.org/1"), service("https://example.org/1")));
    assert!(!is_found(&service("https://example.org/1"), service("https://example.org/2")));
}

#[test]
fn moments_are_counted_over_zones_years_and_leap_days() {
    let at = |date: &str, time: &str| starts_at(&PublicationEvent { date: date.into(), time: Some(time.into()), ..PublicationEvent::default() }).unwrap();
    // The same moment in two zones, over the end of a year, and the length of a leap February.
    assert_eq!(at("2026-12-31", "23:30:00-05:00"), at("2027-01-01", "04:30:00Z"));
    assert_eq!(at("2027-01-01", "00:00:00Z").seconds - at("2026-12-31", "23:59:59.5Z").seconds, 0.5);
    assert_eq!(at("2028-03-01", "00:00:00").seconds - at("2028-02-28", "00:00:00").seconds, 2.0 * SECONDS_IN_A_DAY);
    assert_eq!(at("2027-03-01", "00:00:00").seconds - at("2027-02-28", "00:00:00").seconds, SECONDS_IN_A_DAY);
    assert!(!at("2026-12-31", "23:30:00").has_zone);
}
