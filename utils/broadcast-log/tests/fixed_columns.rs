// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The reader of fixed columns: the documented layouts, damaged lines that stay visible, a day across midnight, and
//! hostile text. All logs here are made up.

use uuid::Uuid;
use wbs_broadcast_log::{BroadcastLog, Encoding, Layout, Line, LineKind, Refusal, MOST_LINES, MOST_SOURCE, RIVENDELL_COUNTERPOINT, RIVENDELL_STANDARD};

/// Makes one line as the documentation of "Rivendell Standard" says.
fn row(start: &str, number: &str, title: &str, length: &str, identifier: &str) -> String {
    format!("{start:<10}{number:<15}{title:<35}{length:<9}{identifier:<32}")
}

fn header() -> BroadcastLog {
    BroadcastLog::new("Example Radio", "2026-12-31")
}

fn read_as(layout: &str, source: &[u8], encoding: Encoding) -> Result<BroadcastLog, Refusal> {
    let mut last = 0;
    let log = Layout::read(layout).unwrap().read_log(source, encoding, header(), || {
        last += 1;
        Uuid::from_u128(last)
    })?;
    assert_eq!(BroadcastLog::read(&log.write().unwrap()).unwrap(), log, "what is read can be written");
    Ok(log)
}

fn read(source: &str) -> BroadcastLog {
    read_as(RIVENDELL_STANDARD, source.as_bytes(), Encoding::Utf8).unwrap()
}

/// Reads one line, which must be damaged, and gives the reason.
fn problem(line: &str) -> String {
    let log = read(&format!("{line}\r\n"));
    assert_eq!((log.lines.len(), log.lines[0].kind), (1, LineKind::Unknown), "{line:?}");
    assert_eq!(log.lines[0].source_line.as_deref(), Some(line));
    log.lines[0].problem.clone().unwrap()
}

#[test]
fn each_column_of_the_standard_layout_is_where_the_documentation_says() {
    // Each value fills its columns: 1 to 8, 11 to 25 (six digits at most), 26 to 59, 61 to 68 and 70 to 101.
    let (title, identifier) = ("T".repeat(34), "G".repeat(32));
    let line = format!("01:02:03  000042         {title} 00:03:20 {identifier}");
    assert_eq!(line.len(), 101);
    let log = read(&format!("{line}\r\n"));
    assert_eq!(log.source_layout.as_deref(), Some("rivendell-standard"));
    let expected = Line {
        scheduled_start: Some("01:02:03".to_string().try_into().unwrap()),
        scheduled_length_seconds: Some(200),
        house_number: Some("000042".into()),
        title: Some(title),
        return_identifier: Some(identifier),
        source_line_number: Some(1),
        source_line: Some(line),
        ..Line::new(Uuid::from_u128(1), 1, LineKind::Asset)
    };
    assert_eq!(log.lines, [expected]);
}

#[test]
fn the_counterpoint_layout_has_the_code_of_the_advertisement() {
    let line = format!("{} {:<32}", row("08:00:00", "000042", "A spot", "00:00:30", "ABCD1234000H"), "return me");
    let log = read_as(RIVENDELL_COUNTERPOINT, line.as_bytes(), Encoding::Utf8).unwrap();
    assert_eq!(log.lines[0].advertising_identifier.as_deref(), Some("ABCD1234000H"));
    assert_eq!(log.lines[0].return_identifier.as_deref(), Some("return me"));
    // The same line with the other layout is not read wrongly: it is shown.
    assert!(problem(&line).starts_with("column 103 has text"));
}

#[test]
fn breaks_and_places_for_voice_tracks() {
    let log = read(&[row("08:00:00", "BREAK", "Morning break", "00:02:00", "B1"), row("08:02:00", "", "VOICETRACK", "00:00:15", "V1"), row("08:02:15", "000100", "VOICETRACK", "00:00:15", "")].join("\r\n"));
    assert_eq!(log.lines.iter().map(|line| line.kind).collect::<Vec<_>>(), [LineKind::TrafficBreak, LineKind::VoiceTrackPlace, LineKind::VoiceTrackPlace]);
    assert_eq!((log.lines[0].house_number.as_deref(), log.lines[0].title.as_deref()), (None, Some("Morning break")));
    assert_eq!((log.lines[1].title.as_deref(), log.lines[1].scheduled_length_seconds), (None, Some(15)));
    assert_eq!(log.lines[2].house_number.as_deref(), Some("000100"));
    assert!(problem(&row("08:00:00", "BREAK", "VOICETRACK", "00:02:00", "")).contains("two words"));
    // Only the whole word, as it is documented.
    assert_eq!(read(&row("08:00:00", "000001", "VOICETRACK MIND", "00:02:00", "")).lines[0].kind, LineKind::Asset);
    assert!(problem(&row("08:00:00", "break", "", "00:02:00", "")).contains("\"break\""));
}

#[test]
fn a_damaged_line_says_what_is_wrong() {
    for (line, reason) in [
        (String::new(), "blank"),
        (" ".repeat(120), "blank"),
        ("08:00".into(), "scheduled_length is blank"),
        (row("08:00", "000001", "A song", "00:03:00", ""), "scheduled_start is \"08:00\""),
        (row("8:00:00", "000001", "A song", "00:03:00", ""), "scheduled_start"),
        (row(" 8:00:00", "000001", "A song", "00:03:00", ""), "scheduled_start"),
        (row("08:60:00", "000001", "A song", "00:03:00", ""), "scheduled_start"),
        (row("48:00:00", "000001", "A song", "00:03:00", ""), "48 hours"),
        (row("０8:00:0", "000001", "A song", "00:03:00", ""), "scheduled_start"),
        (row("", "000001", "A song", "00:03:00", ""), "scheduled_start is blank"),
        (row("08:00:00", "000001", "A song", "", ""), "scheduled_length is blank"),
        (row("08:00:00", "000001", "A song", "3:00", ""), "scheduled_length"),
        (row("08:00:00", "", "A song", "00:03:00", ""), "house_number is blank"),
        (row("08:00:00", "1234567", "A song", "00:03:00", ""), "at most 6 digits"),
        (row("08:00:00", " 00001", "A song", "00:03:00", ""), "at most 6 digits"),
        (row("08:00:00", "00-001", "A song", "00:03:00", ""), "at most 6 digits"),
        (row("08:00:00 x", "000001", "A song", "00:03:00", ""), "column 10 has text"),
        (row("08:00:00", "000001", "A\tsong", "00:03:00", ""), "column 27 has a control"),
        (row("08:00:00", "000001", "A\u{0}song", "00:03:00", ""), "control"),
        (row("08:00:00", "000001", "A\rsong", "00:03:00", ""), "control"),
        ("\u{1a}".into(), "control"),
        (format!("{}x", row("08:00:00", "000001", "A song", "00:03:00", "")), "column 102"),
        // One column to the right from the title on, as when a program counted something else.
        (row("08:00:00", "000001", " A song", "00:03:00", "").replacen("A song", "A song ", 1), "column 69"),
    ] {
        let given = problem(&line);
        assert!(given.contains(reason), "{line:?}: {given}");
    }
}

#[test]
fn a_line_cut_short_anywhere_is_read_or_shown() {
    let line = row("08:00:00", "000001", "A song", "00:03:00", "A-0001");
    for count in 0..=line.len() {
        // From column 68 on, all that is needed is there.
        assert_eq!(read(&format!("{}\n", &line[..count])).lines[0].kind == LineKind::Asset, count >= 68, "{count} characters");
    }
}

#[test]
fn both_line_ends_are_read_and_no_line_is_lost() {
    let line = row("08:00:00", "000001", "A song", "00:03:00", "");
    for (source, count) in [(line.clone(), 1), (format!("{line}\n"), 1), (format!("{line}\r\n{line}\n{line}"), 3), (format!("{line}\r\n\r\n{line}\r\n\r\n"), 4), ("\n".into(), 1)] {
        let log = read(&source);
        assert_eq!(log.lines.len(), count, "{source:?}");
        assert_eq!(log.lines.iter().map(|line| line.source_line_number.unwrap()).collect::<Vec<_>>(), (1..=count as u32).collect::<Vec<_>>());
    }
}

#[test]
fn letters_with_accents_need_the_right_encoding() {
    let line = row("08:00:00", "000001", "Où est l'été", "00:03:00", "A-0001");
    let latin: Vec<u8> = line.chars().map(|character| character as u8).collect();
    assert_eq!(read_as(RIVENDELL_STANDARD, &latin, Encoding::Latin1).unwrap().lines[0].title.as_deref(), Some("Où est l'été"));
    assert_eq!(read(&line).lines[0].title.as_deref(), Some("Où est l'été"));
    assert_eq!(read(&format!("\u{feff}{line}")).lines[0].kind, LineKind::Asset, "a mark in front of the text");
    // With the wrong one the line is shown, and each byte of it can be found again.
    let wrong = read_as(RIVENDELL_STANDARD, &latin, Encoding::Utf8).unwrap();
    assert!(wrong.lines[0].problem.as_deref().unwrap().contains("not UTF-8"));
    assert_eq!(wrong.lines[0].source_line.as_ref().unwrap().chars().map(|character| character as u8).collect::<Vec<_>>(), latin);
    assert_eq!(read_as(RIVENDELL_STANDARD, line.as_bytes(), Encoding::Latin1).unwrap().lines[0].kind, LineKind::Unknown);
    // Text whose columns were counted in bytes moves the columns after the title: it is shown too.
    for title in ["Été", "Où"] {
        let filled_in_bytes = format!("{title}{}", " ".repeat(35 - title.len()));
        assert!(problem(&format!("08:00:00  000001         {filled_in_bytes}00:03:00 A-0001")).contains("column 60 has text"));
    }
}

#[test]
fn a_day_of_300_lines_across_midnight_with_two_damaged() {
    let mut source = String::new();
    for index in 0..300u32 {
        // From 06:00:00, one line each 4 minutes and 48 seconds; the hours after midnight start at 00 again.
        let seconds = (6 * 3600 + index * 288) % 86_400;
        let start = format!("{:02}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60);
        let line = row(&start, &format!("{:06}", index + 1), &format!("Song {index}"), "00:04:48", &format!("ID{index}"));
        source += &if index == 100 || index == 250 { line.replace(':', ";") } else { line };
        source += "\r\n";
    }
    let layout = Layout::read(RIVENDELL_STANDARD).unwrap();
    let mut last = 0;
    let day = BroadcastLog { day_start: Some("06:00:00".to_string().try_into().unwrap()), ..header() };
    let log = layout.read_log(source.as_bytes(), Encoding::Utf8, day, || { last += 1; Uuid::from_u128(last) }).unwrap();
    assert_eq!(log.lines.iter().filter(|line| line.kind == LineKind::Unknown).map(|line| line.source_line_number.unwrap()).collect::<Vec<_>>(), [101, 251]);
    assert!(log.starts_that_go_back().is_empty());
    let dates: Vec<_> = log.lines.iter().filter_map(|line| log.local_start(line)).map(|start| start.date).collect();
    assert_eq!(dates.iter().filter(|date| *date == "2026-12-31").count(), 224, "18 hours of lines, less the damaged one");
    assert_eq!(dates.iter().filter(|date| *date == "2027-01-01").count(), 74);
    // Nobody said when the day starts: the line after midnight is pointed at.
    assert_eq!(read(&source).starts_that_go_back(), [226]);
    // The lines come back as they were.
    let lines: String = log.lines.iter().map(|line| format!("{}\r\n", line.source_line.as_ref().unwrap())).collect();
    assert_eq!(lines, source);
}

#[test]
fn hostile_and_very_long_text() {
    let layout = Layout::read(RIVENDELL_STANDARD).unwrap();
    let refused = |source: &[u8]| layout.read_log(source, Encoding::Utf8, header(), || Uuid::from_u128(1)).unwrap_err();
    assert!(refused(b"").to_string().contains("empty"));
    assert!(refused("\u{feff}".as_bytes()).to_string().contains("empty"));
    assert!(matches!(refused(&vec![b'a'; MOST_SOURCE + 1]), Refusal::TooMany(_)));
    assert!(refused(b"a\nb\n").to_string().contains("identifier"), "a program that gives the same identifier twice");
    // The worst that fits: one line, or the most lines, of what grows most when it is written.
    for byte in [0u8, 0xff, b' ', b'"', b'0'] {
        let log = read_as(RIVENDELL_STANDARD, &vec![byte; MOST_SOURCE], Encoding::Latin1).unwrap();
        assert_eq!((log.lines.len(), log.lines[0].kind), (1, LineKind::Unknown));
    }
    let many = [vec![1u8; MOST_SOURCE / MOST_LINES - 1], vec![b'\n']].concat().repeat(MOST_LINES);
    assert_eq!(read_as(RIVENDELL_STANDARD, &many, Encoding::Utf8).unwrap().lines.len(), MOST_LINES);
    assert!(matches!(refused(&b"\n".repeat(MOST_LINES + 1)), Refusal::TooMany(_)));
    // Noise, always the same: each line is read or shown.
    let mut state = 1u32;
    for _ in 0..200 {
        let noise: Vec<u8> = (0..500).map(|_| { state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223); (state >> 24) as u8 }).collect();
        let count = noise.strip_suffix(b"\n").unwrap_or(&noise).split(|byte| *byte == b'\n').count();
        assert_eq!(read_as(RIVENDELL_STANDARD, &noise, Encoding::Utf8).unwrap().lines.len(), count);
    }
}

#[test]
fn a_log_that_has_lines_is_not_added_to() {
    let layout = Layout::read(RIVENDELL_STANDARD).unwrap();
    let used = read(&row("08:00:00", "000001", "A song", "00:03:00", ""));
    assert!(layout.read_log(b"x", Encoding::Utf8, used, || Uuid::from_u128(1)).is_err());
}

#[test]
fn a_layout_is_data_with_its_own_version() {
    let counterpoint = Layout::read(RIVENDELL_COUNTERPOINT).unwrap();
    assert!(counterpoint.other.contains_key("documented_in"), "an unknown field is kept");
    assert_eq!(Layout::read(&counterpoint.write().unwrap()).unwrap(), counterpoint);
    let newer = RIVENDELL_STANDARD.replace("layout/1", "layout/2");
    assert_eq!(Layout::read(&newer).unwrap_err(), Refusal::NewerRecord { version: 2, known: 1 });
    for (from, to, reason) in [
        ("\"first_column\": 26", "\"first_column\": 25", "title and house_number share"),
        ("\"first_column\": 1,", "\"first_column\": 0,", "scheduled_start is not in columns"),
        ("\"width\": 34", "\"width\": 0", "title is not in columns"),
        ("\"width\": 32", "\"width\": 18446744073709551615", "return_identifier is not in columns"),
        ("\"field\": \"return_identifier\"", "\"field\": \"title\"", "title is there twice"),
        ("\"field\": \"return_identifier\"", "\"field\": \"weather\"", "weather"),
        ("\"word\": \"BREAK\"", "\"word\": \" \"", "does not fit"),
        ("\"word\": \"BREAK\"", "\"word\": \"A BREAK OF FIFTEEN\"", "does not fit"),
        ("\"field\": \"title\", \"word\"", "\"field\": \"artist\", \"word\"", "does not fit"),
        ("\"traffic_break\"", "\"asset\"", "cannot give this kind"),
        ("\"rivendell-standard\"", "\"\"", "a name"),
    ] {
        assert!(RIVENDELL_STANDARD.contains(from), "{from}");
        let refused = Layout::read(&RIVENDELL_STANDARD.replacen(from, to, 1)).unwrap_err().to_string();
        assert!(refused.contains(reason), "{to}: {refused}");
    }
}

#[test]
fn a_layout_made_by_a_user_can_have_other_columns() {
    let layout = r#"{"schema": "wbs-fixed-column-layout/1", "name": "mine", "columns": [
        {"field": "house_number", "first_column": 1, "width": 8}, {"field": "artist", "first_column": 10, "width": 10},
        {"field": "recording_code", "first_column": 21, "width": 12}, {"field": "event_identifier", "first_column": 33, "width": 4}]}"#;
    let log = read_as(layout, b"AB-12    The Band   CAXXX2600001EV01", Encoding::Utf8).unwrap();
    let line = &log.lines[0];
    assert_eq!((line.house_number.as_deref(), line.artist.as_deref()), (Some("AB-12"), Some("The Band")));
    assert_eq!((line.recording_code.as_deref(), line.event_identifier.as_deref()), (Some("CAXXX2600001"), Some("EV01")));
    assert_eq!((line.scheduled_start, line.scheduled_length_seconds), (None, None), "absent, not invented");
}
