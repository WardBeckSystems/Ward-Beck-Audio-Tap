// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Sections made here: what the reference vectors do not have.

use std::time::Duration;

use wbs_scte35::text::{from_base64, from_hexadecimal, to_base64, TextError};
use wbs_scte35::{
    add_ticks, add_to_time_adjustment, checksum, duration_from_ticks, ticks_from_duration, AudioChannel, BreakDuration, ComponentSplice,
    DecodeError, DeliveryRestrictions, Direction, EncodeError, SectionBody, SegmentationComponent, SegmentationDescriptor, SegmentationDetails,
    SegmentationUpid, ScheduledPoint, ScheduledSplice, ScheduledSpliceDetails, SpliceCommand, SpliceDescriptor, SpliceInformationSection, SpliceInsert, SpliceInsertDetails, SplicePoint, SpliceSchedule, SubSegments,
    SECONDS_FROM_1970_TO_1980, TIME_MASK,
};

fn insert(point: SplicePoint) -> SpliceCommand {
    SpliceCommand::SpliceInsert(SpliceInsert {
        event_identifier: 0xFFFF_FFFF,
        details: Some(SpliceInsertDetails {
            direction: Direction::In,
            event_identifier_compliance_flag: false,
            point,
            break_duration: Some(BreakDuration { auto_return: false, duration: TIME_MASK }),
            unique_program_identifier: 0xFFFF,
            available_number: 0xFF,
            availables_expected: 1,
        }),
    })
}

fn scheduled(event_identifier: u32, point: Option<ScheduledPoint>, break_duration: Option<BreakDuration>) -> ScheduledSplice {
    ScheduledSplice {
        event_identifier,
        event_identifier_compliance_flag: event_identifier % 2 == 0,
        details: point.map(|point| ScheduledSpliceDetails {
            direction: Direction::Out,
            point,
            break_duration,
            unique_program_identifier: 0x1234,
            available_number: 2,
            availables_expected: 3,
        }),
    }
}

fn details() -> SegmentationDetails {
    SegmentationDetails {
        components: None,
        duration: Some((1 << 40) - 1),
        delivery_restrictions: None,
        upid: SegmentationUpid::default(),
        type_identifier: 0x34,
        segment_number: 1,
        segments_expected: 2,
        sub_segments: Some(SubSegments { number: 3, expected: 4 }),
        additional_bytes: Vec::new(),
    }
}

fn segmentation(details: Option<SegmentationDetails>) -> SpliceDescriptor {
    SpliceDescriptor::Segmentation(SegmentationDescriptor { event_identifier: 7, event_identifier_compliance_flag: false, details })
}

fn time_signal(descriptors: Vec<SpliceDescriptor>) -> SpliceInformationSection {
    SpliceInformationSection::new(SpliceCommand::TimeSignal { presentation_time: Some(1) }, descriptors)
}

fn assert_round_trip(section: &SpliceInformationSection) {
    let bytes = section.encode().unwrap_or_else(|error| panic!("{section:?}: {error}"));
    assert_eq!(checksum(&bytes), 0);
    assert_eq!(SpliceInformationSection::decode(&bytes).as_ref(), Ok(section));
}

/// Writes the checksum again after a test changed the bytes.
fn close(mut bytes: Vec<u8>) -> Vec<u8> {
    bytes.truncate(bytes.len() - 4);
    let checksum = checksum(&bytes);
    bytes.extend_from_slice(&checksum.to_be_bytes());
    bytes
}

#[test]
fn every_command_goes_round() {
    let commands = [
        SpliceCommand::SpliceNull,
        SpliceCommand::BandwidthReservation,
        SpliceCommand::TimeSignal { presentation_time: None },
        SpliceCommand::TimeSignal { presentation_time: Some(TIME_MASK) },
        SpliceCommand::SpliceInsert(SpliceInsert { event_identifier: 9, details: None }),
        insert(SplicePoint::Program { presentation_time: None }),
        insert(SplicePoint::Program { presentation_time: Some(0x1_0000_0001) }),
        insert(SplicePoint::ProgramImmediate),
        insert(SplicePoint::Components(vec![ComponentSplice { component_tag: 1, presentation_time: Some(5) }, ComponentSplice { component_tag: 2, presentation_time: None }])),
        insert(SplicePoint::ComponentsImmediate(vec![1, 2, 3])),
        SpliceCommand::SpliceSchedule(SpliceSchedule::default()),
        SpliceCommand::SpliceSchedule(SpliceSchedule { events: vec![
            scheduled(1, Some(ScheduledPoint::Program { splice_time: 0xFFFF_FFFF }), Some(BreakDuration { auto_return: true, duration: TIME_MASK })),
            scheduled(2, Some(ScheduledPoint::Components(vec![(7, 1), (8, 2)])), None),
            scheduled(3, Some(ScheduledPoint::Components(Vec::new())), None),
            scheduled(4, None, None),
        ] }),
        SpliceCommand::Other { command_type: 0xFF, bytes: b"WBSPprivate".to_vec() },
        SpliceCommand::Other { command_type: 0x42, bytes: Vec::new() },
    ];
    for command in commands {
        assert_round_trip(&SpliceInformationSection::new(command, Vec::new()));
    }
}

#[test]
fn every_descriptor_goes_round() {
    let channel = AudioChannel { component_tag: 9, language: *b"fra", bit_stream_mode: 7, channel_count_code: 15, full_service: false };
    let restrictions = |device_restrictions| DeliveryRestrictions {
        web_delivery_allowed: true,
        no_regional_blackout: false,
        archive_allowed: true,
        device_restrictions,
    };
    let components = vec![SegmentationComponent { component_tag: 1, time_offset: TIME_MASK }, SegmentationComponent { component_tag: 2, time_offset: 0 }];
    let descriptors = vec![
        SpliceDescriptor::Avail { provider_available_identifier: 0xFFFF_FFFF },
        SpliceDescriptor::Tones { lead_time_tenths: 40, keys: b"01234*#".to_vec() },
        SpliceDescriptor::Tones { lead_time_tenths: 0, keys: Vec::new() },
        segmentation(None),
        segmentation(Some(details())),
        segmentation(Some(SegmentationDetails { duration: None, sub_segments: None, components: Some(components), ..details() })),
        segmentation(Some(SegmentationDetails { delivery_restrictions: Some(restrictions(0)), additional_bytes: vec![1, 2, 3], ..details() })),
        segmentation(Some(SegmentationDetails { delivery_restrictions: Some(restrictions(2)), upid: SegmentationUpid { upid_type: 0x0F, bytes: vec![b'u'; 200] }, ..details() })),
        SpliceDescriptor::Time { seconds: (1 << 48) - 1, nanoseconds: 999_999_999, coordinated_universal_time_offset: 37 },
        SpliceDescriptor::Audio(vec![channel; 15]),
        SpliceDescriptor::Audio(Vec::new()),
        SpliceDescriptor::Other { tag: 0xF0, identifier: 0x4355_4549, bytes: vec![1] },
        SpliceDescriptor::Other { tag: 0x02, identifier: 1, bytes: vec![9; 250] },
    ];
    for descriptor in &descriptors {
        assert_round_trip(&time_signal(vec![descriptor.clone()]));
    }
    assert_round_trip(&time_signal(descriptors));
}

#[test]
fn the_header_fields_go_round() {
    let mut section = time_signal(Vec::new());
    section.private_indicator = true;
    section.stream_access_point_type = 0;
    section.encryption_algorithm = 63;
    section.time_adjustment = TIME_MASK;
    section.control_word_index = 0xFF;
    section.tier = 0x123;
    assert_round_trip(&section);
}

#[test]
fn an_encrypted_section_is_told_and_kept() {
    let mut section = time_signal(Vec::new());
    section.encryption_algorithm = 2;
    section.control_word_index = 5;
    section.time_adjustment = 90_000;
    section.body = SectionBody::Encrypted { command_length: 5, bytes: (0..16).map(|byte| byte * 15).collect() };
    assert_round_trip(&section);
    let bytes = section.encode().unwrap();
    let decoded = SpliceInformationSection::decode(&bytes).unwrap();
    assert_eq!((decoded.clear_body(), decoded.splice_time()), (None, None));
    // a device can give it new times without the key
    let moved = SpliceInformationSection::decode(&add_to_time_adjustment(&bytes, 10).unwrap()).unwrap();
    assert_eq!((moved.time_adjustment, moved.body), (90_010, section.body.clone()));
    section.body = SectionBody::Encrypted { command_length: 5, bytes: vec![0; 6] };
    assert_eq!(SpliceInformationSection::decode(&section.encode().unwrap()), Err(DecodeError::Truncated("the encrypted part")));
}

#[test]
fn times_wrap_at_33_bits() {
    assert_eq!(add_ticks(TIME_MASK, 1), 0);
    assert_eq!(add_ticks(TIME_MASK, TIME_MASK), TIME_MASK - 1);
    assert_eq!(add_ticks(0, 1 << 33), 0);
    let mut section = SpliceInformationSection::new(SpliceCommand::TimeSignal { presentation_time: Some(TIME_MASK - 9) }, Vec::new());
    for (adjustment, effective) in [(0, TIME_MASK - 9), (9, TIME_MASK), (10, 0), (11, 1), (TIME_MASK, TIME_MASK - 10)] {
        section.time_adjustment = adjustment;
        let decoded = SpliceInformationSection::decode(&section.encode().unwrap()).unwrap();
        assert_eq!(decoded.splice_time(), Some(effective));
        assert_eq!(decoded.clear_body().unwrap().command, SpliceCommand::TimeSignal { presentation_time: Some(TIME_MASK - 9) }, "the command keeps its own time");
    }
}

#[test]
fn the_adjustment_of_a_section_moves_and_wraps() {
    let mut section = time_signal(vec![segmentation(Some(details()))]);
    section.time_adjustment = TIME_MASK;
    let bytes = section.encode().unwrap();
    let moved = add_to_time_adjustment(&bytes, 5).unwrap();
    section.time_adjustment = 4;
    assert_eq!(moved, section.encode().unwrap());
    assert_eq!(add_to_time_adjustment(&moved, (1 << 33) - 5).unwrap(), bytes, "the offset taken away again");
    let mut damaged = bytes.clone();
    damaged[20] ^= 1;
    assert!(matches!(add_to_time_adjustment(&damaged, 5), Err(DecodeError::Checksum { .. })), "a damaged cue must not get a good checksum");
}

#[test]
fn the_splice_time_of_each_command() {
    let time = |command| SpliceInformationSection::new(command, Vec::new()).splice_time();
    assert_eq!(time(insert(SplicePoint::Program { presentation_time: Some(3) })), Some(3));
    assert_eq!(time(insert(SplicePoint::Components(vec![ComponentSplice { component_tag: 1, presentation_time: Some(4) }]))), Some(4));
    assert_eq!(time(insert(SplicePoint::ProgramImmediate)), None);
    assert_eq!(time(SpliceCommand::TimeSignal { presentation_time: None }), None);
    assert_eq!(time(SpliceCommand::SpliceNull), None);
}

/// Each case changes one byte of a good section (a time_signal and one avail_descriptor) and closes it again.
#[test]
fn malformed_sections_are_refused_with_their_reason() {
    let good = time_signal(vec![SpliceDescriptor::Avail { provider_available_identifier: 1 }]).encode().unwrap();
    assert_eq!((good[12], good[13], good[20], good[22]), (5, 6, 10, 8), "the places of the lengths and the command type");
    let changed = |position: usize, value: u8| {
        let mut bytes = good.clone();
        bytes[position] = value;
        SpliceInformationSection::decode(&close(bytes))
    };
    assert_eq!(changed(0, 0x02), Err(DecodeError::TableIdentifier(2)));
    assert_eq!(changed(1, 0xB0), Err(DecodeError::LongSection));
    assert_eq!(changed(3, 1), Err(DecodeError::ProtocolVersion(1)));
    assert_eq!(changed(12, 4), Err(DecodeError::Truncated("pts_time")));
    assert_eq!(changed(12, 6), Err(DecodeError::CommandLength { command_type: 6, length: 6, read: 5 }));
    assert_eq!(changed(13, 0), Err(DecodeError::CommandLength { command_type: 0, length: 5, read: 0 }));
    assert_eq!(changed(20, 11), Err(DecodeError::Truncated("the descriptor loop")));
    assert_eq!(changed(20, 9), Err(DecodeError::Truncated("splice_descriptor")));
    assert_eq!(changed(22, 3), Err(DecodeError::Truncated("identifier")));
    assert_eq!(changed(22, 7), Err(DecodeError::Truncated("provider_avail_id")));
}

#[test]
fn malformed_descriptors_and_commands_are_refused() {
    let section = |command_type: u8, command: &[u8], descriptors: &[u8]| {
        let mut bytes = vec![0xFC, 0x30, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xF0, command.len() as u8, command_type];
        bytes.extend_from_slice(command);
        bytes.extend_from_slice(&[0, descriptors.len() as u8]);
        bytes.extend_from_slice(descriptors);
        bytes[2] = (bytes.len() + 4 - 3) as u8;
        bytes.extend_from_slice(&[0; 4]);
        SpliceInformationSection::decode(&close(bytes))
    };
    assert_eq!(section(5, &[0, 0, 0, 1, 0x7F, 0x8F, 0], &[]), Err(DecodeError::NoComponents));
    assert_eq!(section(5, &[0, 0, 0, 1, 0x7F, 0x9F, 200, 1, 2], &[]), Err(DecodeError::Truncated("component_tag")));
    // an avail_descriptor with one byte too many
    assert_eq!(section(0, &[], &[0, 9, b'C', b'U', b'E', b'I', 0, 0, 0, 1, 0]), Err(DecodeError::DescriptorLength { tag: 0, length: 9, read: 8 }));
    // a segmentation_descriptor: a component count of 0, half of the sub-segment fields, a list whose entry is too long
    let segmentation = |rest: &[u8]| {
        let mut bytes = vec![2, (9 + rest.len()) as u8, b'C', b'U', b'E', b'I', 0, 0, 0, 1, 0x7F];
        bytes.extend_from_slice(rest);
        section(0, &[], &bytes)
    };
    assert!(segmentation(&[0xBF, 0, 0, 0x10, 1, 1]).is_ok());
    assert_eq!(segmentation(&[0x3F, 0, 0, 0, 0x10, 1, 1]), Err(DecodeError::NoComponents));
    assert_eq!(segmentation(&[0xBF, 0, 0, 0x10, 1, 1, 1]), Err(DecodeError::Truncated("sub_segments_expected")));
    assert_eq!(segmentation(&[0xBF, 0x0D, 3, 1, 9, 0, 0x10, 1, 1]), Err(DecodeError::Truncated("segmentation_upid")));
}

#[test]
fn an_unknown_command_needs_its_length() {
    let mut bytes = SpliceInformationSection::new(SpliceCommand::Other { command_type: 0x42, bytes: vec![0] }, Vec::new()).encode().unwrap();
    bytes[11] = 0xFF;
    bytes[12] = 0xFF;
    assert_eq!(SpliceInformationSection::decode(&close(bytes)), Err(DecodeError::UnknownCommandLength(0x42)));
}

#[test]
fn values_that_do_not_fit_are_not_written() {
    let out_of_range = |section: &SpliceInformationSection| match section.encode() {
        Err(EncodeError::OutOfRange { field, .. }) => field,
        other => panic!("{other:?}"),
    };
    let mut section = time_signal(Vec::new());
    section.time_adjustment = TIME_MASK + 1;
    assert_eq!(out_of_range(&section), "pts_adjustment");
    section = time_signal(Vec::new());
    section.tier = 0x1000;
    assert_eq!(out_of_range(&section), "tier");
    assert_eq!(out_of_range(&SpliceInformationSection::new(SpliceCommand::TimeSignal { presentation_time: Some(1 << 33) }, Vec::new())), "pts_time");
    assert_eq!(out_of_range(&SpliceInformationSection::new(SpliceCommand::Other { command_type: 0xFF, bytes: vec![0; 4095] }, Vec::new())), "splice_command_length");
    assert_eq!(out_of_range(&time_signal(vec![SpliceDescriptor::Tones { lead_time_tenths: 0, keys: vec![b'0'; 8] }])), "dtmf_count");
    let long = SpliceDescriptor::Other { tag: 9, identifier: 9, bytes: vec![0; 251] };
    assert_eq!(out_of_range(&time_signal(vec![long])), "descriptor_length");
    let full = SpliceDescriptor::Other { tag: 9, identifier: 9, bytes: vec![0; 250] };
    assert_eq!(out_of_range(&time_signal(vec![full; 16])), "section_length");
    let error = |command, descriptors| SpliceInformationSection::new(command, descriptors).encode().unwrap_err();
    assert_eq!(error(SpliceCommand::Other { command_type: 5, bytes: Vec::new() }, Vec::new()), EncodeError::KnownType(5));
    assert_eq!(error(SpliceCommand::Other { command_type: 4, bytes: vec![0] }, Vec::new()), EncodeError::KnownType(4));
    assert_eq!(error(insert(SplicePoint::Components(Vec::new())), Vec::new()), EncodeError::NoComponents);
    let broken_list = SegmentationUpid { upid_type: 0x0D, bytes: vec![1, 9] };
    assert_eq!(error(SpliceCommand::SpliceNull, vec![segmentation(Some(SegmentationDetails { upid: broken_list, ..details() }))]), EncodeError::IdentifierList);
    let additional = SegmentationDetails { sub_segments: None, additional_bytes: vec![1], ..details() };
    assert_eq!(error(SpliceCommand::SpliceNull, vec![segmentation(Some(additional))]), EncodeError::AdditionalBytes);
}

#[test]
fn ticks_and_time() {
    assert_eq!(duration_from_ticks(90), Duration::from_millis(1));
    assert_eq!(duration_from_ticks(3003), Duration::from_nanos(33_366_667));
    for ticks in (0..200_000).chain(TIME_MASK - 10..=TIME_MASK) {
        assert_eq!(ticks_from_duration(duration_from_ticks(ticks)), ticks);
    }
    assert_eq!(ticks_from_duration(Duration::MAX), u64::MAX);
    assert!(duration_from_ticks(u64::MAX).as_secs() > 0);
}

#[test]
fn text_forms() {
    assert_eq!(["", "f", "fo", "foo", "foob"].map(|text| to_base64(text.as_bytes())), ["", "Zg==", "Zm8=", "Zm9v", "Zm9vYg=="]);
    assert_eq!(from_base64("Zg").unwrap(), b"f");
    for wrong in ["Z", "Zh==", "Zg=", "Zm9v=", "===="] {
        assert_eq!(from_base64(wrong), Err(TextError::Length), "{wrong}");
    }
    assert_eq!(from_base64("Zm 9v"), Err(TextError::Character(' ')));
    assert_eq!(from_hexadecimal("0XfC30"), Ok(vec![0xFC, 0x30]));
    assert_eq!(from_hexadecimal("0xBROKEN"), Err(TextError::Character('R')));
    assert_eq!(from_hexadecimal("ABC"), Err(TextError::Length));
}

/// A splice_schedule written out by hand from the table of the standard: one break for the whole programme with a length, and one
/// cancellation. Why by hand: no reference vector has this command.
#[test]
fn a_splice_schedule_is_read_field_by_field() {
    let command = [
        2, // splice_count
        0x00, 0x00, 0x00, 0x2A, 0x3F, // event 42, not cancelled, the compliance flag clear, the reserved bits set
        0xFF, // out of network, the whole programme, with a duration, the reserved bits set
        0x58, 0x6F, 0x2E, 0x80, // utc_splice_time
        0xFE, 0x00, 0x52, 0x65, 0xC0, // auto_return, 60 seconds
        0x00, 0x07, 0x01, 0x04, // unique_program_id 7, avail 1 of 4
        0x00, 0x00, 0x00, 0x2B, 0xFF, // event 43, cancelled, the compliance flag set
    ];
    let mut bytes = vec![0xFC, 0x30, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF, 0xF0, command.len() as u8, 0x04];
    bytes.extend_from_slice(&command);
    bytes.extend_from_slice(&[0, 0]);
    let length = bytes.len() - 3 + 4;
    bytes[2] = length as u8;
    bytes.extend_from_slice(&[0; 4]);
    let section = SpliceInformationSection::decode(&close(bytes.clone())).unwrap();
    let SpliceCommand::SpliceSchedule(schedule) = &section.clear_body().unwrap().command else { panic!("not a schedule: {section:?}") };
    assert_eq!(schedule.events.len(), 2);
    let details = schedule.events[0].details.as_ref().unwrap();
    assert_eq!((schedule.events[0].event_identifier, schedule.events[0].event_identifier_compliance_flag, details.direction), (42, false, Direction::Out));
    assert_eq!(details.point, ScheduledPoint::Program { splice_time: 0x586F_2E80 });
    assert_eq!(details.point.seconds_since_1970(), Some(0x586F_2E80 + SECONDS_FROM_1970_TO_1980));
    assert_eq!(details.break_duration, Some(BreakDuration { auto_return: true, duration: 60 * 90_000 }));
    assert_eq!((details.unique_program_identifier, details.available_number, details.availables_expected), (7, 1, 4));
    assert_eq!(schedule.events[1], ScheduledSplice { event_identifier: 43, event_identifier_compliance_flag: true, details: None });
    assert_eq!(section.splice_time(), None, "a schedule has no presentation time");
    assert_eq!(section.encode().unwrap(), close(bytes), "written again byte for byte");
}

/// A schedule that ends before its count is refused, with or without the length of the command.
#[test]
fn a_cut_splice_schedule_is_an_error() {
    let whole = SpliceInformationSection::new(SpliceCommand::SpliceSchedule(SpliceSchedule { events: vec![scheduled(1, Some(ScheduledPoint::Program { splice_time: 5 }), None)] }), Vec::new());
    let bytes = whole.encode().unwrap();
    for cut in 15..bytes.len() - 4 {
        let mut shorter = bytes[..cut].to_vec();
        shorter[2] = (cut - 3 + 4) as u8;
        shorter.extend_from_slice(&[0; 4]);
        assert!(SpliceInformationSection::decode(&close(shorter)).is_err(), "cut at {cut}");
    }
    let mut counts_two = bytes.clone();
    counts_two[14] = 2;
    assert!(SpliceInformationSection::decode(&close(counts_two)).is_err());
}
