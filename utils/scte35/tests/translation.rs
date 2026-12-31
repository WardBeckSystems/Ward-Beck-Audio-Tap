// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! SCTE (Society of Cable Telecommunications Engineers) 104 messages made into SCTE 35 sections. The expected values are
//! worked out by hand: no published pair of a request and its section was found.
#![cfg(feature = "scte104")]

use wbs_anc_wire::scte104::{self, Message, Operation, Segmentation, SpliceInsert as SpliceRequest, Timestamp};
use wbs_scte35::translate::{translate, FrameRate, Remark, Timing, TranslateError};
use wbs_scte35::{
    BreakDuration, DeliveryRestrictions, Direction, SegmentationUpid, SpliceCommand, SpliceDescriptor, SpliceInformationSection, SpliceInsert,
    SpliceInsertDetails, SplicePoint, TIME_MASK,
};

const NOW: Timing = Timing { carried_at: 1_000_000, timestamp_at: None, frame_rate: None };

fn request(splice_type: u8) -> SpliceRequest {
    SpliceRequest {
        splice_type,
        event_identifier: 0x4000_0007,
        unique_program_identifier: 678,
        lead_time_milliseconds: 4000,
        break_duration_tenths: 305,
        available_number: 6,
        availables_expected: 7,
        auto_return: true,
    }
}

fn segmentation_request() -> Segmentation {
    Segmentation {
        event_identifier: 9,
        cancel: false,
        duration_seconds: 30,
        upid_type: 0x0C,
        upid: b"WBSP1".to_vec(),
        type_identifier: 0x34,
        segment_number: 1,
        segments_expected: 2,
        duration_extension_frames: 0,
        delivery_not_restricted: true,
        web_delivery_allowed: false,
        no_regional_blackout: true,
        archive_allowed: false,
        device_restrictions: 2,
    }
}

fn message(operations: Vec<Operation>) -> Message {
    Message { operations, ..Message::of(1, Operation::SpliceNull) }
}

/// Translates, and checks that each section can be written and read.
fn sections(operations: Vec<Operation>, timing: &Timing) -> Vec<SpliceInformationSection> {
    let translation = translate(&message(operations), timing).unwrap();
    assert_eq!(translation.remarks, []);
    for section in &translation.sections {
        assert_eq!(SpliceInformationSection::decode(&section.encode().unwrap()).as_ref(), Ok(section));
    }
    translation.sections
}

fn details(request: SpliceRequest, timing: &Timing) -> Option<SpliceInsertDetails> {
    let sections = sections(vec![Operation::SpliceInsert(request)], timing);
    let SpliceCommand::SpliceInsert(SpliceInsert { event_identifier: 0x4000_0007, details }) = &sections[0].clear_body().unwrap().command else {
        panic!("{sections:?}")
    };
    details.clone()
}

fn segmentation(request: Segmentation, timing: &Timing) -> wbs_scte35::SegmentationDescriptor {
    let sections = sections(vec![Operation::TimeSignal { lead_time_milliseconds: 0 }, Operation::Segmentation(request)], timing);
    let [SpliceDescriptor::Segmentation(segmentation)] = &sections[0].clear_body().unwrap().descriptors[..] else { panic!("{sections:?}") };
    segmentation.clone()
}

#[test]
fn a_cue_out_has_its_time_and_length_in_ticks() {
    let expected = SpliceInsertDetails {
        direction: Direction::Out,
        event_identifier_compliance_flag: true,
        point: SplicePoint::Program { presentation_time: Some(1_000_000 + 360_000) },
        break_duration: Some(BreakDuration { auto_return: true, duration: 2_745_000 }),
        unique_program_identifier: 678,
        available_number: 6,
        availables_expected: 7,
    };
    assert_eq!(details(request(1), &NOW), Some(expected.clone()));
    assert_eq!(details(request(2), &NOW), Some(SpliceInsertDetails { point: SplicePoint::ProgramImmediate, ..expected.clone() }));
    let end = SpliceInsertDetails { direction: Direction::In, break_duration: None, ..expected };
    assert_eq!(details(request(3), &NOW), Some(end.clone()));
    assert_eq!(details(request(4), &NOW), Some(SpliceInsertDetails { point: SplicePoint::ProgramImmediate, ..end }));
    assert_eq!(details(request(5), &NOW), None, "cancelled");
}

#[test]
fn the_largest_numbers_fit() {
    let largest = SpliceRequest { lead_time_milliseconds: u16::MAX, break_duration_tenths: u16::MAX, auto_return: false, ..request(1) };
    let details = details(largest, &NOW).unwrap();
    assert_eq!(details.point, SplicePoint::Program { presentation_time: Some(1_000_000 + 5_898_150) });
    assert_eq!(details.break_duration, Some(BreakDuration { auto_return: false, duration: 589_815_000 }));
    let restricted = Segmentation { duration_seconds: u16::MAX, upid_type: 0x0F, upid: vec![b'a'; 200], ..segmentation_request() };
    assert_eq!(segmentation(restricted, &NOW).details.unwrap().duration, Some(5_898_150_000));
}

#[test]
fn the_splice_time_wraps_at_33_bits() {
    for (carried_at, lead_time_milliseconds, presentation_time) in [(TIME_MASK, 1, 89), (TIME_MASK - 89, 1, 0), (TIME_MASK - 90, 1, TIME_MASK), (TIME_MASK, 0, TIME_MASK)] {
        let timing = Timing { carried_at, ..NOW };
        let details = details(SpliceRequest { lead_time_milliseconds, ..request(1) }, &timing).unwrap();
        assert_eq!(details.point, SplicePoint::Program { presentation_time: Some(presentation_time) });
        let signal = sections(vec![Operation::TimeSignal { lead_time_milliseconds }], &timing);
        assert_eq!(signal[0].splice_time(), Some(presentation_time));
    }
}

#[test]
fn a_segmentation_descriptor_has_every_field() {
    let open = segmentation(segmentation_request(), &NOW);
    assert_eq!(open.event_identifier, 9);
    let details = open.details.unwrap();
    assert_eq!((details.duration, details.delivery_restrictions), (Some(2_700_000), None));
    assert_eq!(details.upid, SegmentationUpid { upid_type: 0x0C, bytes: b"WBSP1".to_vec() });
    assert_eq!((details.type_identifier, details.segment_number, details.segments_expected), (0x34, 1, 2));
    let restricted = segmentation(Segmentation { delivery_not_restricted: false, duration_seconds: 0, ..segmentation_request() }, &NOW).details.unwrap();
    assert_eq!(
        (restricted.duration, restricted.delivery_restrictions),
        (None, Some(DeliveryRestrictions { web_delivery_allowed: false, no_regional_blackout: true, archive_allowed: false, device_restrictions: 2 }))
    );
    assert_eq!(segmentation(Segmentation { cancel: true, ..segmentation_request() }, &NOW).details, None);
}

#[test]
fn extra_frames_need_the_frame_rate() {
    let request = Segmentation { duration_extension_frames: 15, ..segmentation_request() };
    let with = |frames, seconds| Timing { frame_rate: Some(FrameRate { frames, seconds }), ..NOW };
    assert_eq!(segmentation(request.clone(), &with(30_000, 1001)).details.unwrap().duration, Some(2_700_000 + 15 * 3003));
    assert_eq!(segmentation(request.clone(), &with(25, 1)).details.unwrap().duration, Some(2_700_000 + 15 * 3600));
    let operations = vec![Operation::SpliceNull, Operation::Segmentation(request)];
    assert_eq!(translate(&message(operations.clone()), &NOW), Err(TranslateError::FrameRateNeeded));
    assert_eq!(translate(&message(operations), &with(0, 1)), Err(TranslateError::FrameRateNeeded));
}

#[test]
fn each_command_makes_a_section_and_takes_the_descriptors_after_it() {
    let sections = sections(
        vec![
            Operation::SpliceInsert(request(1)),
            Operation::Segmentation(segmentation_request()),
            Operation::Segmentation(Segmentation { event_identifier: 10, ..segmentation_request() }),
            Operation::SpliceNull,
            Operation::TimeSignal { lead_time_milliseconds: 1500 },
            Operation::Segmentation(segmentation_request()),
        ],
        &NOW,
    );
    let shape: Vec<_> = sections.iter().map(|section| section.clear_body().unwrap()).map(|body| (body.command.command_type(), body.descriptors.len())).collect();
    assert_eq!(shape, [(5, 2), (0, 0), (6, 1)]);
}

#[test]
fn a_timestamp_needs_its_place_in_the_stream() {
    for timestamp in [
        Timestamp::Utc { seconds: 1, microseconds: 0 },
        Timestamp::Vitc { hours: 1, minutes: 2, seconds: 3, frames: 4 },
        Timestamp::Gpi { number: 1, edge: 0 },
    ] {
        let message = Message { timestamp, ..message(vec![Operation::TimeSignal { lead_time_milliseconds: 10 }]) };
        assert_eq!(translate(&message, &NOW), Err(TranslateError::TimestampNotResolved));
        let known = translate(&message, &Timing { timestamp_at: Some(500), ..NOW }).unwrap();
        assert_eq!(known.sections[0].splice_time(), Some(1400));
    }
}

#[test]
fn what_is_not_translated_is_told() {
    let without_length = SpliceRequest { break_duration_tenths: 0, ..request(1) };
    let tier = Operation::Unknown { operation_identifier: 0x010F, data: vec![0, 12] };
    let translation = translate(&message(vec![Operation::SpliceInsert(without_length), tier]), &NOW).unwrap();
    assert_eq!(translation.sections.len(), 1);
    assert_eq!(translation.remarks, [Remark::AutomaticReturnWithoutDuration(0x4000_0007), Remark::OperationSkipped(0x010F)]);
}

#[test]
fn a_message_that_cannot_be_right_is_refused() {
    let error = |operation| translate(&message(vec![operation]), &NOW).unwrap_err();
    assert_eq!(error(Operation::SpliceInsert(request(6))), TranslateError::SpliceType(6));
    assert_eq!(error(Operation::Segmentation(segmentation_request())), TranslateError::SegmentationWithoutCommand);
    for operation_identifier in [0x0101, 0x0102, 0x0104, 0x010B] {
        assert_eq!(error(Operation::Unknown { operation_identifier, data: vec![1; 3] }), TranslateError::Malformed(operation_identifier));
    }
    let restrictions = Segmentation { device_restrictions: 4, delivery_not_restricted: false, ..segmentation_request() };
    assert_eq!(translate(&message(vec![Operation::SpliceNull, Operation::Segmentation(restrictions)]), &NOW), Err(TranslateError::Malformed(0x010B)));
    let version = Message { scte35_protocol_version: 1, ..message(Vec::new()) };
    assert_eq!(translate(&version, &NOW), Err(TranslateError::ProtocolVersion(1)));
}

/// wbs-anc-wire reads this request since M5040-ANC f361393 and gives unknown bytes before it. The section is the same.
#[test]
fn a_request_with_the_entry_flag_is_translated_by_both_versions_of_the_reader() {
    let plain = message(vec![Operation::SpliceInsert(request(1))]);
    let mut bytes = scte104::encode(&plain);
    bytes.push(1);
    let size = bytes.len() as u16;
    bytes[2..4].copy_from_slice(&size.to_be_bytes());
    bytes[15] = 15;
    let (with_flag, _) = scte104::decode(&bytes).unwrap();
    let as_unknown = message(vec![Operation::Unknown { operation_identifier: 0x0101, data: bytes[16..].to_vec() }]);
    let expected = translate(&plain, &NOW).unwrap();
    assert_eq!(translate(&with_flag, &NOW).unwrap(), expected);
    assert_eq!(translate(&as_unknown, &NOW).unwrap(), expected);
}
