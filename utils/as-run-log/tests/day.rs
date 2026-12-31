// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A planned day beside what was played, and the hand-over to a real catalogue. The entries are written as the writer writes
//! them, with times of a station in Toronto.

use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, Ordering};
use uuid::Uuid;
use wbs_as_run_log::{compare, day_of, hand_over, BroadcastDay, Comparison, LocalTime, Outlet, RowState};
use wbs_asset_catalogue::Store;
use wbs_asset_ledger::Chain;
use wbs_broadcast_log::{AiredStatus, BroadcastLog, ClockTime, Encoding, Layout, Line, LineKind, Resolution, RIVENDELL_COUNTERPOINT};

const OUTPUT: &str = "wbs-carts-pl400-1";
const RATE: u64 = 48_000;

fn number(place: u128) -> Uuid {
    Uuid::from_u128(0x019b_7212_0000_7000_8000_0000_0000_0000 + place)
}

fn chain() -> Chain {
    static NEXT: AtomicU32 = AtomicU32::new(0);
    Chain::new(&wbs_log::test_folder().unwrap().join(format!("chain-{}", NEXT.fetch_add(1, Ordering::Relaxed))))
}

/// One airing: its start and its end. `event`: how it ended.
fn play(chain: &Chain, airing: u128, item: &str, asset: Option<Uuid>, started_at: &str, seconds: u64, event: &str) {
    let mut entry = json!({"event": "started", "airing": number(airing), "player": "carts", "output": OUTPUT, "item": item, "started_at": started_at});
    if let Some(asset) = asset {
        entry["asset"] = json!(asset);
    }
    if event != "failed" {
        chain.append(&entry).unwrap();
    }
    if event == "started" {
        return;
    }
    entry["event"] = json!(event);
    if event == "failed" {
        entry["reason"] = json!("the file could not be opened or decoded");
    } else {
        entry["played_samples"] = json!(seconds * RATE);
        entry["sample_rate"] = json!(RATE);
        entry["played_through"] = json!(event == "ended");
    }
    chain.append(&entry).unwrap();
}

fn clock(text: &str) -> Option<ClockTime> {
    Some(ClockTime::try_from(text.to_string()).unwrap())
}

fn line(position: u32, start: &str, house_number: &str, asset: Option<Uuid>) -> Line {
    let resolution = asset.map(|_| Resolution::Resolved);
    Line { scheduled_start: clock(start), scheduled_length_seconds: Some(30), house_number: Some(house_number.into()), asset, resolution, ..Line::new(number(1000 + u128::from(position)), position, LineKind::Asset) }
}

fn log(lines: Vec<Line>) -> BroadcastLog {
    BroadcastLog { day_start: clock("05:00:00"), lines, ..BroadcastLog::new("CKUT", "2026-12-31") }
}

fn compared(chain: &Chain, log: BroadcastLog, now: &str) -> Comparison {
    compare(chain, log, &[OUTPUT.to_string()], 1800, LocalTime::parse(now).unwrap()).unwrap()
}

const NEXT_DAY: &str = "2027-01-01T12:00:00-05:00";

#[test]
fn a_day_past_midnight_is_reconciled() {
    let chain = chain();
    let (news, promotion) = (number(1), number(2));
    // Too early for the day: 04:00 belongs to the one before.
    play(&chain, 10, "000100.wav", None, "2026-12-31T04:00:00-05:00", 30, "ended");
    play(&chain, 11, "renamed.wav", Some(news), "2026-12-31T22:00:04.5-05:00", 31, "ended");
    play(&chain, 12, "spots/000100.wav", None, "2026-12-31T23:59:58-05:00", 12, "cut");
    play(&chain, 13, "000200.wav", None, "2027-01-01T00:31:00-05:00", 0, "failed");
    play(&chain, 14, "000100.wav", None, "2027-01-01T00:59:00-05:00", 30, "ended");
    play(&chain, 15, "000300.wav", Some(promotion), "2027-01-01T01:10:00-05:00", 30, "ended");
    play(&chain, 16, "jingle.wav", None, "2027-01-01T01:11:00-05:00", 3, "ended");
    let lines = vec![line(1, "22:00:00", "000900", Some(news)), line(2, "23:59:00", "000100", None), line(3, "00:30:00", "000200", None), line(4, "01:00:00", "000100", None), line(5, "02:00:00", "000400", None)];
    let result = compared(&chain, log(lines), NEXT_DAY);

    let rows: Vec<(u32, RowState, Option<Uuid>, Option<f64>, Option<f64>)> = result.rows.iter().map(|row| (row.position, row.state, row.airing.as_ref().map(|airing| airing.airing), row.late_seconds, row.longer_seconds)).collect();
    let expected = [
        (1, RowState::Completed, Some(number(11)), Some(4.5), Some(1.0)),
        (2, RowState::CutShort, Some(number(12)), Some(58.0), Some(-18.0)),
        (3, RowState::NotPlayed, Some(number(13)), Some(60.0), None),
        (4, RowState::Completed, Some(number(14)), Some(-60.0), Some(0.0)),
        (5, RowState::NotPlayed, None, None, None),
    ];
    assert_eq!(rows, expected);
    assert_eq!(result.rows[2].scheduled.as_deref(), Some("2027-01-01T00:30:00"));
    assert_eq!(result.not_planned.iter().map(|airing| airing.airing).collect::<Vec<_>>(), [number(15), number(16)]);
    assert!(result.starts_that_go_back.is_empty());

    // Each airing and each line is once in the record, which another program can read again.
    let record = BroadcastLog::read(&result.log.write().unwrap()).unwrap();
    let results: Vec<_> = record.as_run.iter().map(|result| (result.line_identifier, result.asset, result.status, result.started_at.is_some())).collect();
    let expected = [
        (Some(number(1001)), Some(news), AiredStatus::Completed, true),
        (Some(number(1002)), None, AiredStatus::CutShort, true),
        (Some(number(1003)), None, AiredStatus::NotPlayed, false),
        (Some(number(1004)), None, AiredStatus::Completed, true),
        (Some(number(1005)), None, AiredStatus::NotPlayed, false),
        (None, Some(promotion), AiredStatus::Completed, true),
    ];
    assert_eq!(results, expected);
}

#[test]
fn a_line_whose_time_is_not_over_is_not_missing_and_a_title_finds_nothing() {
    let chain = chain();
    play(&chain, 1, "000700.wav", None, "2026-12-31T10:00:00-05:00", 30, "started");
    play(&chain, 2, "Morning Theme.wav", None, "2026-12-31T10:05:00-05:00", 30, "ended");
    play(&chain, 3, "700.wav", None, "2026-12-31T10:20:00-05:00", 30, "ended");
    let lines = vec![line(1, "10:00:00", "000700", None), Line { title: Some("Morning Theme".into()), ..line(2, "10:05:00", "000800", None) }, line(3, "11:00:00", "000700", None)];
    let result = compared(&chain, log(lines), "2026-12-31T10:36:00-05:00");
    let states: Vec<RowState> = result.rows.iter().map(|row| row.state).collect();
    assert_eq!(states, [RowState::CutShort, RowState::NotPlayed, RowState::NotYet]);
    assert!(result.rows[0].airing.as_ref().unwrap().is_open);
    assert_eq!(result.not_planned.len(), 2, "the zeros in front count, and the title never does");
    assert_eq!(result.log.as_run.len(), 2);
}

#[test]
fn a_try_that_failed_does_not_take_the_place_of_the_play() {
    let chain = chain();
    play(&chain, 1, "000700.wav", None, "2026-12-31T10:00:00-05:00", 0, "failed");
    play(&chain, 2, "000700.wav", None, "2026-12-31T10:03:00-05:00", 30, "ended");
    let result = compared(&chain, log(vec![line(1, "10:00:00", "000700", None)]), NEXT_DAY);
    assert_eq!((result.rows[0].state, result.not_planned[0].status), (RowState::Completed, AiredStatus::NotPlayed));
}

#[test]
fn a_traffic_log_is_imported_and_reconciled() {
    let chain = chain();
    play(&chain, 1, "001234.wav", None, "2026-12-31T23:58:10-05:00", 30, "ended");
    let text = format!("{:<10}{:<15}{:<34} {:<9}{:<32} {:<32}\r\n", "23:58:00", "001234", "Sponsor", "00:00:30", "ADID1234", "return-7");
    let layout = Layout::read(RIVENDELL_COUNTERPOINT).unwrap();
    let mut next = 2000;
    let planned = layout.read_log(format!("{text}not a line\r\n").as_bytes(), Encoding::Utf8, log(Vec::new()), || {
        next += 1;
        number(next)
    });
    let result = compared(&chain, planned.unwrap(), NEXT_DAY);
    assert_eq!((result.rows.len(), result.rows[0].state, result.rows[0].late_seconds), (1, RowState::Completed, Some(10.0)));
    assert_eq!(result.unknown_lines, [2], "a damaged line is shown");
    assert_eq!(result.log.lines[0].return_identifier.as_deref(), Some("return-7"), "the traffic system gets its number back");
}

#[test]
fn what_cannot_be_compared_is_refused() {
    let chain = chain();
    let now = LocalTime::parse(NEXT_DAY).unwrap();
    assert!(compare(&chain, log(Vec::new()), &[], 1800, now).is_err());
    assert!(compare(&chain, log(Vec::new()), &[OUTPUT.into()], 90_000, now).is_err());
    let done = compared(&chain, log(vec![line(1, "10:00:00", "1", None)]), NEXT_DAY).log;
    assert!(compare(&chain, done, &[OUTPUT.into()], 1800, now).is_err(), "it has results");
}

#[test]
fn a_finished_airing_goes_to_the_publication_history_once() {
    let chain = chain();
    let (known, unknown) = (number(1), number(2));
    play(&chain, 10, "known.wav", Some(known), "2026-12-31T23:59:59.75-05:00", 30, "ended");
    play(&chain, 11, "known.wav", Some(known), "2027-01-01T00:03:10-05:00", 12, "cut");
    play(&chain, 12, "unknown.wav", Some(unknown), "2027-01-01T00:04:00-05:00", 30, "ended");
    play(&chain, 13, "name only.wav", None, "2027-01-01T00:05:00-05:00", 30, "ended");
    play(&chain, 14, "known.wav", Some(known), "2027-01-01T00:06:00-05:00", 30, "started");
    play(&chain, 15, "known.wav", Some(known), "2027-01-01T00:07:00-05:00", 0, "failed");
    let store = Store::open(&chain.folder().with_extension("sqlite")).unwrap();
    store.register_asset(&known.to_string()).unwrap();
    let broadcast_day = BroadcastDay::new("2026-12-31", clock("05:00:00")).unwrap();
    let day = day_of(&chain, &broadcast_day).unwrap();
    assert_eq!(day.airings.len(), 6);

    let nothing = hand_over(&store, &day.airings, &broadcast_day, &BTreeMap::new());
    assert_eq!((nothing.added.len(), nothing.not_declared.len()), (0, 1), "nobody said that this output is a service");
    let outlets = BTreeMap::from([(OUTPUT.to_string(), Outlet { service: "CKUT".into(), channel: Some("90.3 FM".into()) })]);
    let first = hand_over(&store, &day.airings, &broadcast_day, &outlets);
    assert_eq!(first.added, [number(10), number(11)]);
    assert_eq!(first.not_taken.iter().map(|one| one.airing).collect::<Vec<_>>(), [number(12), number(13), number(14)]);
    let second = hand_over(&store, &day.airings, &broadcast_day, &outlets);
    assert_eq!((second.added.len(), second.there_already), (0, 2));

    let asset = store.asset(&known.to_string()).unwrap();
    let history: Vec<&Value> = asset["entries"]["publication_history"].as_array().unwrap().iter().map(|entry| &entry["value"]).collect();
    assert_eq!(history.len(), 2);
    assert_eq!((&history[1]["date"], &history[1]["schedule_date"], &history[1]["time"], &history[1]["duration"]), (&json!("2027-01-01"), &json!("2026-12-31"), &json!("00:03:10-05:00"), &json!("PT12.000S")));
    assert_eq!((&history[1]["service"]["name"], &history[1]["channel"]["name"]), (&json!("CKUT"), &json!("90.3 FM")));
}
