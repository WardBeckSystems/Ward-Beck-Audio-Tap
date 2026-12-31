// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The cue tags of HLS (HTTP (HyperText Transfer Protocol) Live Streaming) playlists.

use std::time::Duration;

use wbs_scte35::hls::{AttributeValue, CueTag, DateRange, PlaylistError};
use wbs_scte35::{
    BreakDuration, Direction, SegmentationDescriptor, SegmentationDetails, SegmentationUpid, SpliceCommand, SpliceDescriptor, SpliceInformationSection,
    SpliceInsert, SpliceInsertDetails, SplicePoint,
};

fn parse(line: &str) -> CueTag {
    CueTag::parse(line).unwrap_or_else(|error| panic!("{line}: {error}")).unwrap_or_else(|| panic!("{line}: not a cue tag"))
}

fn date_range(line: &str) -> DateRange {
    let CueTag::DateRange(range) = parse(line) else { panic!("{line}") };
    range
}

fn milliseconds(milliseconds: u64) -> Option<Duration> {
    Some(Duration::from_millis(milliseconds))
}

/// Section 8.10 of RFC (Request for Comments) 8216, with the lines of the page joined. Its sections are not real ones.
#[test]
fn the_example_of_the_standard_goes_round() {
    let start = "#EXT-X-DATERANGE:ID=\"splice-6FFFFFF0\",START-DATE=\"2014-03-05T11:15:00Z\",PLANNED-DURATION=59.993,SCTE35-OUT=0xFC002F0000000000FF000014056FFFFFF000E011622DCAFF000052636200000000000A0008029896F50000008700000000";
    let end = "#EXT-X-DATERANGE:ID=\"splice-6FFFFFF0\",DURATION=59.993,SCTE35-IN=0xFC002A0000000000FF00000F056FFFFFF000401162802E6100000000000A0008029896F50000008700000000";
    let range = date_range(start);
    assert_eq!((range.identifier.as_str(), range.planned_duration), ("splice-6FFFFFF0", milliseconds(59_993)));
    assert_eq!(range.scte35_out.unwrap()[..3], [0xFC, 0x00, 0x2F]);
    assert_eq!((date_range(end).start_date, date_range(end).duration), (None, milliseconds(59_993)));
    for line in [start, end] {
        assert_eq!(parse(line).to_string(), line);
    }
}

#[test]
fn a_full_date_range_goes_round() {
    let range = DateRange {
        identifier: "break, 1".into(),
        class: Some("0x34".into()),
        start_date: Some("2026-12-30T12:00:00.000Z".into()),
        planned_duration: Some(Duration::from_nanos(60_293_566_667)),
        end_on_next: true,
        scte35_command: Some(vec![1]),
        scte35_out: Some(vec![0xFC, 0xAB]),
        scte35_in: Some(Vec::new()),
        other_attributes: vec![
            ("X-CA-WBSPS-NAME".into(), AttributeValue::Quoted("a=b,c".into())),
            ("X-COUNT".into(), AttributeValue::Unquoted("0x1F".into())),
        ],
        ..DateRange::default()
    };
    let line = CueTag::DateRange(range.clone()).to_string();
    assert_eq!(
        line,
        "#EXT-X-DATERANGE:ID=\"break, 1\",CLASS=\"0x34\",START-DATE=\"2026-12-30T12:00:00.000Z\",PLANNED-DURATION=60.293566667,\
         X-CA-WBSPS-NAME=\"a=b,c\",X-COUNT=0x1F,END-ON-NEXT=YES,SCTE35-CMD=0x01,SCTE35-OUT=0xFCAB,SCTE35-IN=0x"
    );
    assert_eq!(date_range(&line), range);
}

#[test]
fn wrong_date_ranges_are_refused() {
    let error = |attributes: &str| CueTag::parse(&format!("#EXT-X-DATERANGE:{attributes}")).unwrap_err();
    let value = |name: &str| PlaylistError::Value(name.into());
    assert_eq!(error("START-DATE=\"2026-12-30T12:00:00Z\""), PlaylistError::NoIdentifier);
    assert_eq!(error("ID=1"), value("ID"));
    assert_eq!(error("ID=\"1\",ID=\"1\""), PlaylistError::Repeated("ID".into()));
    assert_eq!(error("ID=\"1\",DURATION=-1"), value("DURATION"));
    assert_eq!(error("ID=\"1\",DURATION=."), value("DURATION"));
    assert_eq!(error("ID=\"1\",DURATION=99999999999999999999"), value("DURATION"));
    assert_eq!(error("ID=\"1\",SCTE35-OUT=FC30"), value("SCTE35-OUT"));
    assert_eq!(error("ID=\"1\",SCTE35-OUT=\"0xFC30\""), value("SCTE35-OUT"));
    assert_eq!(error("ID=\"1\",SCTE35-OUT=0xFC3"), value("SCTE35-OUT"));
    assert_eq!(error("ID=\"1\",END-ON-NEXT=NO"), value("END-ON-NEXT"));
    assert_eq!(error("ID=\"1\",END-ON-NEXT=YES"), PlaylistError::EndOnNext);
    assert_eq!(error("ID=\"1\",CLASS=\"a\",DURATION=1,END-ON-NEXT=YES"), PlaylistError::EndOnNext);
    for list in ["", "ID", "ID=\"1", "ID=\"1\"X=1", "ID=\"1\",", "=1", "ID=\"1\",lower=1"] {
        assert!(matches!(error(list), PlaylistError::AttributeList(_)), "{list}");
    }
}

/// A text from outside must not be able to end its quotation marks or its line.
#[test]
fn a_range_that_would_make_another_tag_is_not_written() {
    let range = |identifier: &str| DateRange { identifier: identifier.into(), ..DateRange::default() };
    assert_eq!(range("a\",X=\"").check(), Err(PlaylistError::Value("ID".into())));
    assert_eq!(range("a\n#EXT-X-ENDLIST").check(), Err(PlaylistError::Value("ID".into())));
    let with = |name: &str, value: &str| {
        DateRange { other_attributes: vec![(name.into(), AttributeValue::Unquoted(value.into()))], ..range("1") }.check()
    };
    assert_eq!(with("X-A", "1"), Ok(()));
    assert_eq!(with("X-A", "1,DURATION=2"), Err(PlaylistError::Value("X-A".into())));
    assert_eq!(with("x", "1"), Err(PlaylistError::Value("x".into())));
    assert_eq!(with("DURATION", "1"), Err(PlaylistError::Repeated("DURATION".into())));
}

/// The lines are the forms of the AWS (Amazon Web Services) Elemental MediaLive and MediaTailor guides, of Google Ad Manager and of x9k3.
#[test]
fn both_forms_of_the_cue_tags_are_read() {
    let continued = |elapsed, duration| CueTag::CueOutContinued { elapsed, duration, section: None };
    assert_eq!(parse("#EXT-X-CUE-OUT:30.000 "), CueTag::CueOut { duration: milliseconds(30_000) });
    assert_eq!(parse("#EXT-X-CUE-OUT:DURATION=30"), CueTag::CueOut { duration: milliseconds(30_000) });
    assert_eq!(parse("#EXT-X-CUE-OUT:DURATION=\"30.5\",ID=\"4\""), CueTag::CueOut { duration: milliseconds(30_500) });
    assert_eq!(parse("#EXT-X-CUE-OUT"), CueTag::CueOut { duration: None });
    assert_eq!(parse("#EXT-X-CUE-OUT-CONT: 8.308/30"), continued(milliseconds(8_308), milliseconds(30_000)));
    assert_eq!(parse("#EXT-X-CUE-OUT-CONT:4.796145/242.0"), continued(Some(Duration::from_micros(4_796_145)), milliseconds(242_000)));
    assert_eq!(parse("#EXT-X-CUE-OUT-CONT:8.308"), continued(milliseconds(8_308), None));
    assert_eq!(parse("#EXT-X-CUE-OUT-CONT"), continued(None, None));
    assert_eq!(parse("#EXT-X-CUE-IN\r"), CueTag::CueIn);
    let CueTag::CueOutContinued { elapsed, duration, section } =
        parse("#EXT-X-CUE-OUT-CONT:ElapsedTime=0.634,Duration=21,SCTE35=/DAlAAAAAsvhAP/wFAXwAAAGf+/+AdLfiP4AG3dAAAEBAQAAXytxmQ==")
    else {
        panic!("not a continuation")
    };
    assert_eq!((elapsed, duration), (milliseconds(634), milliseconds(21_000)));
    let section = SpliceInformationSection::decode(&section.unwrap()).unwrap();
    assert!(matches!(&section.clear_body().unwrap().command, SpliceCommand::SpliceInsert(insert) if insert.event_identifier == 0xF000_0006));
}

#[test]
fn the_cue_tags_go_round() {
    for line in [
        "#EXT-X-CUE-OUT",
        "#EXT-X-CUE-OUT:30.000",
        "#EXT-X-CUE-OUT:0.0005",
        "#EXT-X-CUE-OUT-CONT",
        "#EXT-X-CUE-OUT-CONT:8.308",
        "#EXT-X-CUE-OUT-CONT:8.308/30.000",
        "#EXT-X-CUE-OUT-CONT:Duration=30.000",
        "#EXT-X-CUE-OUT-CONT:ElapsedTime=8.308,Duration=30.000,SCTE35=/DARAAAAAAAAAP/wAAAAAHpPv/8=",
        "#EXT-X-CUE-IN",
    ] {
        assert_eq!(parse(line).to_string(), line);
    }
}

#[test]
fn other_lines_are_left_alone_and_wrong_tags_are_refused() {
    for line in ["", "#EXTM3U", "#EXTINF:10.0,", "segment.ts", "#EXT-X-CUE-OUTSIDE:1", "#EXT-X-CUE:DURATION=\"1\"", "#EXT-X-DATERANGES:ID=\"1\""] {
        assert_eq!(CueTag::parse(line), Ok(None), "{line}");
    }
    for line in ["#EXT-X-CUE-OUT:soon", "#EXT-X-CUE-OUT:DURATION=", "#EXT-X-CUE-OUT-CONT:1/", "#EXT-X-CUE-OUT-CONT:/30", "#EXT-X-CUE-OUT-CONT:SCTE35=!"] {
        assert!(CueTag::parse(line).is_err(), "{line}");
    }
}

fn insert(direction: Direction, break_duration: Option<BreakDuration>) -> SpliceCommand {
    let details = SpliceInsertDetails {
        direction,
        event_identifier_compliance_flag: true,
        point: SplicePoint::Program { presentation_time: Some(900_000) },
        break_duration,
        unique_program_identifier: 1,
        available_number: 0,
        availables_expected: 0,
    };
    SpliceCommand::SpliceInsert(SpliceInsert { event_identifier: 42, details: Some(details) })
}

fn segmentation(event_identifier: u32, type_identifier: u8, duration: Option<u64>) -> SpliceDescriptor {
    let details = SegmentationDetails {
        components: None,
        duration,
        delivery_restrictions: None,
        upid: SegmentationUpid::default(),
        type_identifier,
        segment_number: 0,
        segments_expected: 0,
        sub_segments: None,
        additional_bytes: Vec::new(),
    };
    SpliceDescriptor::Segmentation(SegmentationDescriptor { event_identifier, event_identifier_compliance_flag: true, details: Some(details) })
}

fn ranges(command: SpliceCommand, descriptors: Vec<SpliceDescriptor>) -> (Vec<u8>, Vec<DateRange>) {
    let section = SpliceInformationSection::new(command, descriptors).encode().unwrap();
    let name = |event: Option<u32>| event.map_or("command".to_string(), |event| format!("splice-{event}"));
    let ranges = DateRange::of_section(&section, "2026-12-30T12:00:00Z", name).unwrap();
    for range in &ranges {
        assert_eq!(&date_range(&range.to_string()), range);
    }
    (section, ranges)
}

#[test]
fn a_break_makes_an_out_range_and_an_in_range_of_one_name() {
    let (section, out) = ranges(insert(Direction::Out, Some(BreakDuration { auto_return: true, duration: 2_700_000 })), Vec::new());
    let date = Some("2026-12-30T12:00:00Z".to_string());
    let expected = DateRange {
        identifier: "splice-42".into(),
        start_date: date.clone(),
        planned_duration: milliseconds(30_000),
        scte35_out: Some(section),
        ..DateRange::default()
    };
    assert_eq!(out, [expected]);
    let (section, back) = ranges(insert(Direction::In, None), Vec::new());
    assert_eq!(back, [DateRange { identifier: "splice-42".into(), end_date: date, scte35_in: Some(section), ..DateRange::default() }]);
}

#[test]
fn a_time_signal_makes_a_range_for_each_segmentation() {
    let descriptors = vec![
        segmentation(1, 0x35, None),
        segmentation(2, 0x10, Some(90_000)),
        segmentation(3, 0x34, Some(90_000)),
        SpliceDescriptor::Segmentation(SegmentationDescriptor { event_identifier: 4, event_identifier_compliance_flag: true, details: None }),
    ];
    let (_, ranges_of_signal) = ranges(SpliceCommand::TimeSignal { presentation_time: Some(1) }, descriptors);
    let kinds: Vec<_> = ranges_of_signal
        .iter()
        .map(|range| (range.identifier.as_str(), range.scte35_command.is_some(), range.scte35_out.is_some(), range.scte35_in.is_some()))
        .collect();
    assert_eq!(kinds, [("splice-1", false, false, true), ("splice-2", true, false, false), ("splice-3", false, true, false)]);
    assert_eq!(ranges_of_signal[2].planned_duration, milliseconds(1_000));
}

#[test]
fn the_other_commands_are_plain_commands_and_a_cancelled_splice_is_not_shown() {
    for command in [SpliceCommand::SpliceNull, SpliceCommand::TimeSignal { presentation_time: None }, SpliceCommand::Other { command_type: 0xFF, bytes: vec![1; 4] }] {
        let (section, ranges) = ranges(command, Vec::new());
        assert_eq!((ranges.len(), ranges[0].identifier.as_str(), ranges[0].scte35_command.as_ref()), (1, "command", Some(&section)));
    }
    assert!(ranges(SpliceCommand::SpliceInsert(SpliceInsert { event_identifier: 1, details: None }), Vec::new()).1.is_empty());
}
