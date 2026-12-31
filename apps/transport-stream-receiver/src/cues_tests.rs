// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The list and the log lines of splice cues.

use super::*;
use wbs_scte35::{BreakDuration, SegmentationDetails, SpliceInsertDetails, TIME_MASK};

fn cue(section: SpliceInformationSection, stream_time: u64) -> Cue {
    let bytes = section.encode().unwrap();
    Cue { packet_identifier: 500, programs: vec![1], stream_time: Some(stream_time), section: bytes, contents: Ok(section) }
}

/// A break of 30 seconds that starts at `time`.
fn out(event_identifier: u32, time: u64) -> SpliceInformationSection {
    let details = SpliceInsertDetails {
        direction: Direction::Out,
        event_identifier_compliance_flag: true,
        point: SplicePoint::Program { presentation_time: Some(time) },
        break_duration: Some(BreakDuration { auto_return: true, duration: 30 * 90_000 }),
        unique_program_identifier: 1,
        available_number: 0,
        availables_expected: 0,
    };
    SpliceInformationSection::new(SpliceCommand::SpliceInsert(SpliceInsert { event_identifier, details: Some(details) }), Vec::new())
}

#[test]
fn a_cue_is_told_with_its_times_across_the_wrap() {
    let mut history = CueHistory::default();
    history.add("received", "", cue(out(1207, 4 * 90_000), TIME_MASK + 1 - 90_000), 1.0);
    let reply = history.json();
    let first = &reply["recent"][0];
    assert_eq!((reply["last"].as_str(), first["seconds_to_splice"].as_f64(), first["break_seconds"].as_f64()), (Some("OUT 1207 30S"), Some(5.0), Some(30.0)));
    assert_eq!((first["direction"].as_str(), first["splice_time_text"].as_str(), first["stream_time_text"].as_str()), (Some("out"), Some("00:00:04.000"), Some("26:30:42.717")));
    let lines = history.take_lines();
    assert_eq!(lines.len(), 1);
    assert!(lines[0].starts_with("splice cue received: PID (packet identifier) 500, at 26:30:42.717, splice_insert [OUT 1207 30S], splice at 00:00:04.000 (in 5.000 s), section /D"), "{}", lines[0]);
    assert!(history.take_lines().is_empty());
}

#[test]
fn a_segment_is_named() {
    let details = SegmentationDetails {
        components: None,
        duration: Some(60 * 90_000),
        delivery_restrictions: None,
        upid: SegmentationUpid { upid_type: 0x0f, bytes: b"urn:one".to_vec() },
        type_identifier: 0x30,
        segment_number: 1,
        segments_expected: 2,
        sub_segments: None,
        additional_bytes: Vec::new(),
    };
    let segment = SegmentationDescriptor { event_identifier: 12, event_identifier_compliance_flag: true, details: Some(details) };
    let section = SpliceInformationSection::new(SpliceCommand::TimeSignal { presentation_time: None }, vec![SpliceDescriptor::Segmentation(segment)]);
    let described = describe(&cue(section, 0));
    assert_eq!(described["summary"], "PROVIDER ADVERTISEMENT START 12");
    assert_eq!((described["segments"][0]["direction"].as_str(), described["segments"][0]["duration_seconds"].as_f64(), described["segments"][0]["unique_program_identifier"].as_str()), (Some("out"), Some(60.0), Some("urn:one")));
    assert!(described["splice_time"].is_null());
}

#[test]
fn repeats_and_heartbeats_are_counted_and_a_loop_is_new() {
    let mut history = CueHistory::default();
    let heartbeat = || cue(SpliceInformationSection::new(SpliceCommand::SpliceNull, Vec::new()), 0);
    history.add("received", "", heartbeat(), 0.0);
    for (time, now) in [(90_000, 1.0), (180_000, 2.0), (90_000, 5.0), (900_000, 30.0)] {
        history.add("received", "", cue(out(1, 900_000), time), now);
    }
    // the second is a repeat; at the third the stream had started again; the fourth is long after
    assert_eq!((history.cues, history.heartbeats, history.entries.len(), history.take_lines().len()), (4, 1, 3, 3));
    assert_eq!(history.json()["recent"][2]["repeats"], 1);
}

#[test]
fn a_damaged_cue_tells_what_it_seems_to_say_and_a_flood_is_held() {
    let mut damaged = cue(out(9, 90_000), 0);
    let end = damaged.section.len() - 1;
    damaged.section[end] ^= 1;
    damaged.contents = SpliceInformationSection::decode(&damaged.section);
    let mut history = CueHistory::default();
    history.add("received", "", damaged, 0.0);
    let reply = history.json();
    assert_eq!((reply["damaged"].as_u64(), reply["last"].as_str(), reply["recent"][0]["event_identifier"].as_u64()), (Some(1), Some("DAMAGED"), Some(9)));
    assert!(reply["recent"][0]["error"].as_str().unwrap().contains("checksum"));
    for number in 0..1000 {
        history.add("received", "", cue(out(number, 0), 0), 0.5);
    }
    assert_eq!((history.take_lines().len(), history.entries.len(), history.cues), (MOST_LINES_IN_A_SECOND as usize, MOST_ENTRIES, 1000));
}
