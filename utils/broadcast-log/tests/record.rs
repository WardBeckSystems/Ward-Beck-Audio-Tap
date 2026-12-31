// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The record of a day: its written form, midnight, the as-run results, and hostile text.

use serde_json::{json, Value};
use uuid::Uuid;
use wbs_broadcast_log::{AiredStatus, BroadcastLog, ClockTime, Line, LineKind, Refusal, Resolution, MOST_LINES, MOST_TEXT};

/// A record of version 1 as it was first written. This file never changes: each later version must read it.
const FIRST_VERSION: &str = include_str!("records/version-1.json");

fn read_with(change: impl FnOnce(&mut Value)) -> Result<BroadcastLog, String> {
    let mut record: Value = serde_json::from_str(FIRST_VERSION).unwrap();
    change(&mut record);
    BroadcastLog::read(&record.to_string()).map_err(|refusal| refusal.to_string())
}

fn clock(text: &str) -> ClockTime {
    ClockTime::try_from(text.to_string()).unwrap()
}

/// Makes a log with one note at each of these times.
fn day(date: &str, day_start: Option<&str>, starts: &[&str]) -> BroadcastLog {
    let mut log = BroadcastLog::new("Example Radio", date);
    log.day_start = day_start.map(clock);
    for (start, position) in starts.iter().zip(1..) {
        log.lines.push(Line { scheduled_start: Some(clock(start)), ..Line::new(Uuid::from_u128(position), position as u32, LineKind::Note) });
    }
    log.check().unwrap();
    log
}

fn local_starts(log: &BroadcastLog) -> Vec<String> {
    log.lines.iter().map(|line| log.local_start(line).unwrap()).map(|start| format!("{} {}", start.date, start.time)).collect()
}

#[test]
fn a_record_of_version_1_is_read_and_written_the_same() {
    let log = BroadcastLog::read(FIRST_VERSION).unwrap();
    assert_eq!((log.lines.len(), log.as_run.len()), (3, 2));
    assert_eq!(log.lines[0].house_number.as_deref(), Some("012345"), "the zero in front counts");
    assert_eq!(log.as_run[1].status, AiredStatus::NotPlayed);
    assert_eq!(log.write().unwrap(), FIRST_VERSION);
}

#[test]
fn what_is_not_given_is_absent() {
    let text = BroadcastLog::new("Example Radio", "2026-12-31").write().unwrap();
    let written: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(written.as_object().unwrap().keys().collect::<Vec<_>>(), ["schema", "service", "broadcast_date", "lines"]);
}

#[test]
fn a_day_that_starts_in_the_morning_runs_past_midnight() {
    let log = day("2026-12-31", Some("06:00:00"), &["06:00:00", "23:59:59", "00:00:00", "05:59:59"]);
    assert_eq!(local_starts(&log), ["2026-12-31 06:00:00", "2026-12-31 23:59:59", "2027-01-01 00:00:00", "2027-01-01 05:59:59"]);
    assert!(log.starts_that_go_back().is_empty());
}

#[test]
fn times_after_24_hours_are_on_the_next_date() {
    let log = day("2028-02-28", None, &["23:59:59", "24:00:00", "25:10:00", "47:59:59"]);
    assert_eq!(local_starts(&log), ["2028-02-28 23:59:59", "2028-02-29 00:00:00", "2028-02-29 01:10:00", "2028-02-29 23:59:59"]);
    assert!(log.starts_that_go_back().is_empty());
    // The same with a start of the day: 25:10:00 and 01:10:00 are one time.
    let log = day("2027-02-28", Some("05:00:00"), &["05:00:00", "25:10:00", "01:10:00"]);
    assert_eq!(local_starts(&log)[1..], ["2027-03-01 01:10:00", "2027-03-01 01:10:00"]);
}

#[test]
fn midnight_without_a_start_of_the_day_is_shown_and_not_guessed() {
    let log = day("2026-12-31", None, &["23:50:00", "00:05:00", "00:10:00"]);
    assert_eq!(log.starts_that_go_back(), [2]);
    assert_eq!(local_starts(&log)[1], "2026-12-31 00:05:00");
    // The hour that comes twice when the clocks go back: the order is kept.
    let log = day("2026-10-31", Some("06:00:00"), &["06:00:00", "01:59:00", "01:01:00", "02:00:00"]);
    assert_eq!(log.starts_that_go_back(), [3]);
}

#[test]
fn a_newer_version_is_refused_with_that_reason() {
    for version in [2, 40] {
        let text = format!(r#"{{"schema": "wbs-broadcast-log/{version}", "lines": "in another form"}}"#);
        assert_eq!(BroadcastLog::read(&text).unwrap_err(), Refusal::NewerRecord { version, known: 1 });
    }
    for schema in [json!("wbs-broadcast-log/0"), json!("wbs-broadcast-log/-1"), json!("wbs-cue-markers/1"), Value::Null] {
        assert!(read_with(|record| record["schema"] = schema.clone()).unwrap_err().contains("not a record"), "{schema}");
    }
}

#[test]
fn unknown_fields_are_kept_at_each_level() {
    let log = read_with(|record| {
        for place in ["", "/lines/0", "/lines/0/marker_overrides", "/lines/0/marker_overrides/markers/segue_start", "/lines/2", "/as_run/0"] {
            record.pointer_mut(place).unwrap()["later"] = json!({"deep": [1, 0.1, null]});
        }
    });
    let log = log.unwrap();
    let text = log.write().unwrap();
    assert_eq!(text.matches("\"later\"").count(), 6);
    assert_eq!(BroadcastLog::read(&text).unwrap(), log);
}

#[test]
fn wrong_values_are_refused_with_their_place() {
    type Change = fn(&mut Value);
    let changes: [(Change, &str); 36] = [
        (|record| record["service"] = json!(" "), "service"),
        (|record| record["broadcast_date"] = json!("2026-02-29"), "2026-02-29"),
        (|record| record["broadcast_date"] = json!("31/12/2026"), "YYYY-MM-DD"),
        (|record| record["broadcast_date"] = json!("2026-1é-1"), "YYYY-MM-DD"),
        (|record| record["broadcast_date"] = json!("9999-12-31"), "YYYY-MM-DD"),
        (|record| record["day_start"] = json!("24:00:00"), "day_start"),
        (|record| record["day_start"] = json!("6:00"), "6:00"),
        (|record| record["time_zone"] = json!("<b>"), "time_zone"),
        (|record| record["origin"] = json!("dream"), "dream"),
        (|record| record["source_sha256"] = json!("é".repeat(32)), "hexadecimal"),
        (|record| record["imported_at"] = json!("2026-12-30T16:20:00"), "imported_at"),
        (|record| record["lines"][1]["line_identifier"] = json!("0195d3a0-0000-7000-8000-000000000001"), "position 2: another line"),
        (|record| record["lines"][1]["line_identifier"] = json!("00000000-0000-0000-0000-000000000000"), "no identifier"),
        (|record| record["lines"][0]["position"] = json!(0), "from 1"),
        (|record| record["lines"][1]["position"] = json!(1), "go up"),
        (|record| record["lines"][1]["position"] = json!(4_294_967_296u64), "not a record"),
        (|record| record["lines"][1]["scheduled_start"] = json!("48:00:00"), "48:00:00"),
        (|record| record["lines"][1]["scheduled_start"] = json!("12:60:00"), "12:60:00"),
        (|record| record["lines"][1]["scheduled_length_seconds"] = json!(-1), "not a record"),
        (|record| record["lines"][0]["resolution"] = json!("not_found"), "resolved"),
        (|record| record["lines"][1]["resolution"] = json!("resolved"), "resolved"),
        (|record| record["lines"][1]["problem"] = json!("a problem"), "unknown line"),
        (|record| record["lines"][2]["problem"] = Value::Null, "unknown line"),
        (|record| record["lines"][2]["asset"] = json!("0195d3a0-0000-7000-8000-0000000000aa"), "have a recording"),
        (|record| record["lines"][2]["source_line_number"] = json!(0), "the first line of a source"),
        (|record| { record["lines"][1]["start_rule"] = json!("at_time"); record["lines"][1]["scheduled_start"] = Value::Null }, "no scheduled_start"),
        (|record| { record["lines"][1]["kind"] = json!("asset") }, "house number"),
        (|record| record["lines"][0]["marker_overrides"]["sample_rate"] = json!(0), "sample rate"),
        (|record| record["lines"][0]["marker_overrides"]["markers"]["segue_end"] = json!({"sample": 1, "set_by": {"kind": "tool", "name": "a"}}), "segue_start"),
        (|record| record["as_run"][0]["line_identifier"] = json!("0195d3a0-0000-7000-8000-000000000009"), "result 1: line"),
        (|record| record["as_run"][0]["started_at"] = json!("23:57:10"), "started_at"),
        (|record| record["as_run"][0]["started_at"] = Value::Null, "started_at"),
        (|record| record["as_run"][0]["sample_rate"] = Value::Null, "go together"),
        (|record| record["as_run"][0]["played_samples"] = json!(u64::MAX), "at most"),
        (|record| record["as_run"][1]["started_at"] = json!("2026-12-31T23:57:10Z"), "not played"),
        (|record| record["as_run"][1]["line_identifier"] = Value::Null, "no line and no asset"),
    ];
    for (number, (change, reason)) in changes.into_iter().enumerate() {
        let refused = read_with(change).unwrap_err();
        assert!(refused.contains(reason), "change {number}: {refused}");
    }
}

#[test]
fn each_state_of_a_line_can_be_written() {
    // Not looked for yet, not found, found more than once, a place of a voice track that is filled, and an unplanned item.
    let log = read_with(|record| {
        let mut line = record["lines"][0].clone();
        for (field, position) in [(Value::Null, 4), (json!("not_found"), 5), (json!("more_than_one"), 6)] {
            line["resolution"] = field;
            line["asset"] = Value::Null;
            line["position"] = json!(position);
            line["line_identifier"] = json!(Uuid::from_u128(position));
            record["lines"].as_array_mut().unwrap().push(line.clone());
        }
        record["lines"][1]["asset"] = json!(Uuid::from_u128(77));
        record["lines"][1]["resolution"] = json!("resolved");
        record["as_run"].as_array_mut().unwrap().push(json!({"asset": Uuid::from_u128(78), "status": "cut_short", "started_at": "2027-01-01T05:00:00Z"}));
    });
    let log = log.unwrap();
    assert_eq!(log.lines[3].resolution, None);
    assert_eq!(log.lines[4].resolution, Some(Resolution::NotFound));
    assert_eq!(BroadcastLog::read(&log.write().unwrap()).unwrap(), log);
}

#[test]
fn hostile_and_very_long_text_never_stops_the_program() {
    let with_field = |field: &str| FIRST_VERSION.replacen('{', &format!("{{{field},"), 1);
    for text in [
        String::new(), "null".into(), "[]".into(), "{}".into(),
        "[".repeat(1_000_000),
        with_field(&format!(r#""deep": {}{}"#, "[".repeat(100_000), "]".repeat(100_000))),
        with_field(r#""service": "another""#),
        " ".repeat(MOST_TEXT + 1),
    ] {
        assert!(BroadcastLog::read(&text).unwrap_err().to_string().len() < 2000, "a short reason");
    }
    let long = "é".repeat(1 << 20);
    for place in ["/broadcast_date", "/day_start", "/lines/1/kind", "/lines/1/scheduled_start"] {
        assert!(read_with(|record| *record.pointer_mut(place).unwrap() = json!(long)).unwrap_err().len() < 2000);
    }
    assert!(read_with(|record| record["lines"][0]["title"] = json!(long)).is_ok(), "a long title is kept");
    for at in 0..FIRST_VERSION.len() {
        assert!(BroadcastLog::read(&FIRST_VERSION[..at]).is_err() || at + 1 == FIRST_VERSION.len());
        for byte in *b"0-9\"}]" {
            let mut bytes = FIRST_VERSION.as_bytes().to_vec();
            bytes[at] = byte;
            if let Ok(log) = BroadcastLog::read(&String::from_utf8(bytes).unwrap()) {
                log.write().unwrap();
                log.starts_that_go_back();
                log.lines.iter().for_each(|line| { log.local_start(line); });
            }
        }
    }
}

#[test]
fn the_most_lines_are_written_and_one_more_is_refused() {
    let starts = vec!["12:00:00"; MOST_LINES];
    let mut log = day("2026-12-31", None, &starts);
    assert_eq!(BroadcastLog::read(&log.write().unwrap()).unwrap(), log);
    log.lines.push(Line::new(Uuid::from_u128(u128::MAX), u32::MAX, LineKind::Note));
    assert!(matches!(log.write(), Err(Refusal::TooMany(_))));
    log.lines.truncate(1);
    log.other.insert("service".into(), json!("another"));
    assert!(log.write().unwrap_err().to_string().contains("known one"));
}
