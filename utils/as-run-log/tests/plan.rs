// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A made-up day log on a real catalogue: every house number finds its asset or is named, the plan goes to the data type
//! `planning`, the catalogue puts it beside what was played, and the cart rack gets its short log with the markers.

use serde_json::{json, Value};
use std::collections::BTreeMap;
use uuid::Uuid;
use wbs_as_run_log::{cart_log, day_of, hand_over, hand_over_plan, keep_markers, markers_of, resolve, BroadcastDay, Catalogue, Outlet};
use wbs_asset_catalogue::{Edit, Store};
use wbs_asset_ledger::Chain;
use wbs_broadcast_log::{BroadcastLog, ClockTime, Encoding, Layout, LineKind, Resolution, Transition, RIVENDELL_COUNTERPOINT};
use wbs_cue_markers::{CueMarkers, Marker, SetterKind};

const OUTPUT: &str = "wbs-carts-pl400-1";

fn number(place: u128) -> Uuid {
    Uuid::from_u128(0x019b_7212_0000_7000_8000_0000_0000_0000 + place)
}

/// The catalogue of the test, asked as the plugin asks the real one by its route.
struct Kept(Store);

impl Catalogue for Kept {
    fn assets_with_identifier(&self, value: &str, scheme: Option<&str>) -> Result<Vec<Uuid>, String> {
        let found = self.0.assets_with_identifier(value, scheme).map_err(|error| error.to_string())?;
        Ok(found.iter().map(|asset| Uuid::parse_str(asset).unwrap()).collect())
    }

    fn entries(&self, asset: Uuid, data_type: &str) -> Result<Vec<(i64, Value)>, String> {
        let known = self.0.asset(&asset.to_string()).map_err(|error| error.to_string())?;
        Ok(known["entries"][data_type].as_array().into_iter().flatten().filter_map(|entry| Some((entry["entry_id"].as_i64()?, entry["value"].clone()))).collect())
    }

    fn add(&self, asset: Uuid, data_type: &str, value: &Value) -> Result<(), String> {
        self.0.add(&asset.to_string(), data_type, value, &Edit::by_operator()).map(|_| ()).map_err(|error| error.to_string())
    }

    fn remove(&self, asset: Uuid, entry: i64) -> Result<(), String> {
        self.0.remove(&asset.to_string(), entry, &Edit::by_operator()).map(|_| ()).map_err(|error| error.to_string())
    }
}

/// A catalogue in a folder of its own, with one asset for each house number; `000300` is the number of two assets.
fn catalogue(name: &str) -> Kept {
    let kept = Kept(Store::open(&wbs_log::test_folder().unwrap().join(format!("{name}.sqlite"))).unwrap());
    for (place, house_number) in [(1, "000100"), (2, "000200"), (3, "000300"), (4, "000300"), (5, "100")] {
        kept.0.register_asset(&number(place).to_string()).unwrap();
        kept.add(number(place), "identifiers", &json!({"value": house_number, "scheme": {"label": "house number"}})).unwrap();
    }
    kept
}

/// One line of a text log in the layout of the test.
fn text_line(start: &str, house_number: &str, title: &str) -> String {
    format!("{:<10}{:<15}{:<34} {:<9}{:<32} {:<32}\n", start, house_number, title, "00:00:30", "", "")
}

/// Reads a text log of the service CKUT for 2026-12-31, whose day starts at 05:00. The identifiers of the lines count up.
fn day_log(text: &str) -> BroadcastLog {
    let header = BroadcastLog { day_start: Some(ClockTime::try_from("05:00:00".to_string()).unwrap()), ..BroadcastLog::new("CKUT", "2026-12-31") };
    let mut next = 1000;
    let identifier = || {
        next += 1;
        number(next)
    };
    Layout::read(RIVENDELL_COUNTERPOINT).unwrap().read_log(text.as_bytes(), Encoding::Utf8, header, identifier).unwrap()
}

/// The "done when" of WardBeckSystems/WBSps.ca-Site-building-tools#166, with a day that has two wrong lines on purpose.
#[test]
fn a_day_log_resolves_each_house_number_to_one_asset_and_names_the_others() {
    let kept = catalogue("resolve");
    let mut text = String::new();
    for place in 0..298 {
        let house_number = if place % 2 == 0 { "000100" } else { "000200" };
        text += &text_line(&format!("{:02}:{:02}:00", 5 + place / 60, place % 60), house_number, "Song");
    }
    text += &text_line("10:00:00", "000300", "Two assets have this number");
    text += &text_line("10:01:00", "00100", "No asset has this number");
    let resolved = resolve(&kept, day_log(&text), None).unwrap();
    assert_eq!((resolved.lines_that_play, resolved.resolved, resolved.is_ready), (300, 298, false));
    assert_eq!((resolved.more_than_one, resolved.not_found), (vec![299], vec![300]), "the two wrong lines are named and stay in the log");
    assert_eq!(resolved.log.lines.len(), 300);
    assert_eq!((resolved.log.lines[0].asset, resolved.log.lines[1].asset), (Some(number(1)), Some(number(2))));
    assert_eq!((resolved.log.lines[298].resolution, resolved.log.lines[299].resolution), (Some(Resolution::MoreThanOne), Some(Resolution::NotFound)));
    assert!(resolved.log.lines[299].asset.is_none(), "never by the start of a number, and never by the title");

    // A second time changes nothing, and a day without the two lines is ready.
    let again = resolve(&kept, resolved.log.clone(), None).unwrap();
    assert_eq!((again.resolved, &again.log), (298, &resolved.log));
    let good = resolve(&kept, day_log(&text_line("06:00:00", "000100", "Song")), Some("House Number")).unwrap();
    assert!(good.is_ready && good.resolved == 1);
    let other_scheme = resolve(&kept, day_log(&text_line("06:00:00", "000100", "Song")), Some("ISRC")).unwrap();
    assert_eq!((other_scheme.is_ready, other_scheme.not_found), (false, vec![1]));
}

/// WardBeckSystems/WBSps.ca-Site-building-tools#188 and #169: the plan goes to `planning` once, and the catalogue puts it
/// beside the airings that the as-run log handed to the publication history.
#[test]
fn the_plan_goes_to_the_catalogue_once_and_is_reconciled_with_what_was_played() {
    let kept = catalogue("plan");
    let text = text_line("23:58:00", "000100", "Before midnight") + &text_line("00:30:00", "000200", "After midnight") + &text_line("01:00:00", "000999", "Not in the catalogue");
    let resolved = resolve(&kept, day_log(&text), None).unwrap();
    let first = hand_over_plan(&kept, &resolved.log, Some("90.3 FM")).unwrap();
    assert_eq!(first.added, [number(1001), number(1002)]);
    assert_eq!(first.not_taken.iter().map(|line| line.position).collect::<Vec<_>>(), [3], "a line without its recording is named");
    let second = hand_over_plan(&kept, &resolved.log, Some("90.3 FM")).unwrap();
    assert_eq!((second.added.len(), second.there_already), (0, 2));
    // The same text read again has other identifiers for its lines: it is still the same plan.
    let mut read_again = resolve(&kept, day_log(&text), None).unwrap().log;
    for line in &mut read_again.lines {
        line.line_identifier = number(2000 + u128::from(line.position));
    }
    assert_eq!(hand_over_plan(&kept, &read_again, Some("90.3 FM")).unwrap().there_already, 2);

    let planned = kept.entries(number(2), "planning").unwrap();
    assert_eq!(planned.len(), 1);
    let event = &planned[0].1;
    assert_eq!((&event["event_id"], &event["date"], &event["schedule_date"], &event["duration"]), (&json!(format!("urn:uuid:{}", number(1002))), &json!("2027-01-01"), &json!("2026-12-31"), &json!("PT30S")));
    assert_eq!((&event["service"]["name"], &event["channel"]["name"], &event["name"]), (&json!("CKUT"), &json!("90.3 FM"), &json!("After midnight")));
    let time = event["time"].as_str().unwrap();
    assert!(time.starts_with("00:30:00") && time.len() == 14, "the time has its distance from UTC: {time}");

    // What was played: the second item 12 seconds late and 2 seconds short, on the clock of this computer.
    let chain = Chain::new(&wbs_log::test_folder().unwrap().join("chain-plan"));
    let started_at = format!("2027-01-01T00:30:12{}", &time[8..]);
    let entry = json!({"event": "ended", "airing": number(50), "player": "carts", "output": OUTPUT, "item": "000200.wav", "asset": number(2), "started_at": started_at, "played_samples": 28 * 48_000, "sample_rate": 48_000, "played_through": true});
    chain.append(&entry).unwrap();
    let day = BroadcastDay::new("2026-12-31", resolved.log.day_start).unwrap();
    let outlets = BTreeMap::from([(OUTPUT.to_string(), Outlet { service: "CKUT".into(), channel: Some("90.3 FM".into()) })]);
    assert_eq!(hand_over(&kept.0, &day_of(&chain, &day).unwrap().airings, &day, &outlets).added, [number(50)]);
    let reconciled = kept.0.reconcile(&number(2).to_string(), 1800.0).unwrap();
    assert_eq!(reconciled["planned"][0], json!({"planned": format!("urn:uuid:{}", number(1002)), "as_run": format!("urn:uuid:{}", number(50)), "matched_by": "time", "late_seconds": 12.0, "longer_seconds": -2.0}));
    assert_eq!(reconciled["not_planned"], json!([]));
    // The first item was planned and not played: its plan stands alone.
    assert_eq!(kept.0.reconcile(&number(1).to_string(), 1800.0).unwrap()["planned"][0]["as_run"], json!(null));
}

/// WardBeckSystems/WBSps.ca-Site-building-tools#165: the markers are kept in the catalogue, and a short log goes to the cart
/// rack with the markers that a person set or accepted.
#[test]
fn the_markers_are_kept_in_the_catalogue_and_go_into_the_log_of_the_cart_rack() {
    let kept = catalogue("markers");
    assert_eq!(markers_of(&kept, number(1)).unwrap(), None);
    let mut record = CueMarkers::new(number(1), 44_100);
    record.markers.audio_start = Some(Marker::new(441, SetterKind::Person, "Host"));
    record.markers.segue_start = Some(Marker { accepted_by: Some("Host".into()), ..Marker::new(88_200, SetterKind::Tool, "level finder") });
    record.markers.audio_end = Some(Marker::new(90_000, SetterKind::Tool, "level finder"));
    assert_eq!(keep_markers(&kept, &record).unwrap(), 3);
    kept.add(number(1), "parts", &json!({"position": {"sample": 0, "sample_rate": 44_100}, "name": "Chapter one", "type": {"label": "chapter"}})).unwrap();
    // A new record takes the place of the old one, and leaves the chapter.
    record.markers.segue_start.as_mut().unwrap().sample = 80_000;
    assert_eq!(keep_markers(&kept, &record).unwrap(), 3);
    assert_eq!(kept.entries(number(1), "parts").unwrap().len(), 4);
    let read = markers_of(&kept, number(1)).unwrap().unwrap();
    assert_eq!((read.sample_rate, read.markers.segue_start.unwrap().sample), (44_100, 80_000));
    assert!(keep_markers(&kept, &CueMarkers::new(number(77), 48_000)).is_err(), "the catalogue does not know this asset");

    let text = text_line("06:00:00", "000100", "One") + &text_line("06:03:00", "000200", "Two") + &text_line("06:06:00", "000999", "Nothing") + &text_line("06:09:00", "100", "Never reached");
    let mut log = resolve(&kept, day_log(&text), None).unwrap().log;
    log.lines[1].transition = Some(Transition::Segue);
    let answer = cart_log(&kept, &log, 1, 10).unwrap();
    assert_eq!(answer.items.len(), 2, "the log ends at the line without a recording: {answer:?}");
    assert_eq!(answer.items[0], json!({"asset": format!("urn:uuid:{}", number(1)), "position": 1, "title": "One", "sample_rate": 44_100, "markers": {"audio_start": 441, "segue_start": 80_000}}));
    assert_eq!(answer.items[1], json!({"asset": format!("urn:uuid:{}", number(2)), "position": 2, "title": "Two", "transition": "segue"}));
    assert_eq!(answer.proposals_not_used, [json!({"position": 1, "marker": "audio_end"})], "what only a tool proposed starts and ends nothing");
    assert_eq!((answer.left_out.len(), answer.left_out[0].position), (1, 3));
    // A line that waits for a person ends the log in front of it; the first line can be such a one.
    log.lines[1].transition = Some(Transition::Stop);
    assert_eq!(cart_log(&kept, &log, 1, 10).unwrap().items.len(), 1);
    assert_eq!(cart_log(&kept, &log, 2, 10).unwrap().items.len(), 1);
    assert_eq!(cart_log(&kept, &log, 1, 0).unwrap().items.len(), 0);
    assert_eq!(log.lines.iter().filter(|line| line.kind == LineKind::Asset).count(), 4);
}
