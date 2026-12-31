// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! SCTE (Society of Cable Telecommunications Engineers) 104 messages made into SCTE 35 sections. The expected values are
//! worked out by hand: no published pair of a request and its section was found.
#![cfg(feature = "scte104")]

use wbs_anc_wire::scte104::{
    self, Addition, InsertDescriptor, Message, Operation, ProprietaryCommand, Segmentation, SpliceInsert as SpliceRequest, SubSegments as RequestedSubSegments,
    TimeOfDay, Timestamp, Tones,
};
use wbs_scte35::text::from_hexadecimal;
use wbs_scte35::translate::{translate, FrameRate, Remark, Timing, TranslateError};
use wbs_scte35::{
    BreakDuration, DeliveryRestrictions, Direction, SegmentationUpid, SpliceCommand, SpliceDescriptor, SpliceInformationSection, SpliceInsert,
    SpliceInsertDetails, SplicePoint, SubSegments, TIME_MASK,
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
        sub_segments: None,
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
    // 4000 milliseconds are 360 000 ticks
    for (carried_at, presentation_time) in [(TIME_MASK, 359_999), (TIME_MASK - 359_999, 0), (TIME_MASK - 360_000, TIME_MASK)] {
        let timing = Timing { carried_at, ..NOW };
        let details = details(SpliceRequest { lead_time_milliseconds: 4000, ..request(1) }, &timing).unwrap();
        assert_eq!(details.point, SplicePoint::Program { presentation_time: Some(presentation_time) });
        let signal = sections(vec![Operation::TimeSignal { lead_time_milliseconds: 4000 }], &timing);
        assert_eq!(signal[0].splice_time(), Some(presentation_time));
    }
    // a time signal with no lead time names the picture that carried it
    let signal = sections(vec![Operation::TimeSignal { lead_time_milliseconds: 0 }], &Timing { carried_at: TIME_MASK, ..NOW });
    assert_eq!(signal[0].splice_time(), Some(TIME_MASK));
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
    let proprietary = Operation::Addition(Addition::Proprietary(ProprietaryCommand { identifier: 1, command: 2, data: vec![3] }));
    let other = Operation::Unknown { operation_identifier: 0xC000, data: vec![0, 12] };
    let translation = translate(&message(vec![proprietary, Operation::SpliceInsert(without_length), other]), &NOW).unwrap();
    assert_eq!(translation.sections.len(), 1);
    assert_eq!(translation.remarks, [Remark::OperationSkipped(0x010C), Remark::AutomaticReturnWithoutDuration(0x4000_0007), Remark::OperationSkipped(0xC000)]);
}

#[test]
fn a_message_that_cannot_be_right_is_refused() {
    let error = |operation| translate(&message(vec![operation]), &NOW).unwrap_err();
    assert_eq!(error(Operation::SpliceInsert(request(6))), TranslateError::SpliceType(6));
    assert_eq!(error(Operation::Segmentation(segmentation_request())), TranslateError::SegmentationWithoutCommand);
    for operation_identifier in [0x0101, 0x0102, 0x0104, 0x0108, 0x0109, 0x010A, 0x010B, 0x010C, 0x010F, 0x0110] {
        assert_eq!(error(Operation::Unknown { operation_identifier, data: vec![1; 3] }), TranslateError::Malformed(operation_identifier));
    }
    let restrictions = Segmentation { device_restrictions: 4, delivery_not_restricted: false, ..segmentation_request() };
    assert_eq!(translate(&message(vec![Operation::SpliceNull, Operation::Segmentation(restrictions)]), &NOW), Err(TranslateError::Malformed(0x010B)));
    let version = Message { scte35_protocol_version: 1, ..message(Vec::new()) };
    assert_eq!(translate(&version, &NOW), Err(TranslateError::ProtocolVersion(1)));
}

#[test]
fn a_request_with_the_entry_flag_makes_the_same_section() {
    let plain = message(vec![Operation::SpliceInsert(request(1))]);
    let mut bytes = scte104::encode(&plain);
    bytes.push(1);
    let size = bytes.len() as u16;
    bytes[2..4].copy_from_slice(&size.to_be_bytes());
    bytes[15] = 15;
    let (with_flag, _) = scte104::decode(&bytes).unwrap();
    assert_eq!(translate(&with_flag, &NOW).unwrap(), translate(&plain, &NOW).unwrap());
}

const ADDITIONS: &str = "ffff006b00011a0fa00000050101000e010000000100000000025d000000010a000d03000003e9000003ea000003eb0110000c000069667d901dcd65000025010900070f053132333423010c001d0012d6877b596f21596f21596f21536f6d652044617461204865726521";

/// The sample captures `misc-descriptors` and `tier` of https://github.com/m1tk4/wireshark-scte (commit 509606c, MIT licence, see NOTICE).
#[test]
fn the_captures_make_whole_sections() {
    let section_of = |hexadecimal: &str| {
        let (message, _) = scte104::decode(&from_hexadecimal(hexadecimal).unwrap()).unwrap();
        let translation = translate(&message, &NOW).unwrap();
        assert_eq!(translation.sections.len(), 1);
        assert!(translation.remarks.iter().all(|remark| *remark == Remark::OperationSkipped(0x010C)), "{:?}", translation.remarks);
        assert_eq!(SpliceInformationSection::decode(&translation.sections[0].encode().unwrap()).as_ref(), Ok(&translation.sections[0]));
        translation.sections[0].clone()
    };
    let additions = section_of(ADDITIONS);
    assert_eq!(
        additions.clear_body().unwrap().descriptors,
        [
            SpliceDescriptor::Avail { provider_available_identifier: 1001 },
            SpliceDescriptor::Avail { provider_available_identifier: 1002 },
            SpliceDescriptor::Avail { provider_available_identifier: 1003 },
            SpliceDescriptor::Time { seconds: 0x6966_7D90, nanoseconds: 500_000_000, coordinated_universal_time_offset: 37 },
            SpliceDescriptor::Tones { lead_time_tenths: 15, keys: b"1234#".to_vec() },
        ]
    );
    assert_eq!(additions.tier, 0xFFF, "no tier asked");
    assert_eq!(section_of("ffff002400018b0fa00000020101000e010000000100000000025d000000010f0002000c").tier, 12);
}

#[test]
fn sub_segments_and_inserted_descriptors_go_into_the_section() {
    let asked = Segmentation { sub_segments: Some(RequestedSubSegments { number: 2, expected: 5 }), ..segmentation_request() };
    assert_eq!(segmentation(asked, &NOW).details.unwrap().sub_segments, Some(SubSegments { number: 2, expected: 5 }));
    assert_eq!(segmentation(segmentation_request(), &NOW).details.unwrap().sub_segments, None);

    // an avail_descriptor (tag 0) and a descriptor of another owner (tag 0xF0, "ABCD"), written by hand
    let images = b"\x00\x08CUEI\x00\x00\x00\x07\xF0\x05ABCD\x09".to_vec();
    let insert = |count, images: &[u8]| vec![Operation::SpliceNull, Operation::Addition(Addition::Descriptor(InsertDescriptor { count, images: images.to_vec() }))];
    let sections = sections(insert(2, &images), &NOW);
    let descriptors = &sections[0].clear_body().unwrap().descriptors;
    assert_eq!(descriptors[0], SpliceDescriptor::Avail { provider_available_identifier: 7 });
    assert_eq!(descriptors.len(), 2);
    for (count, length) in [(1, images.len()), (3, images.len()), (2, images.len() - 1), (1, 1)] {
        assert_eq!(translate(&message(insert(count, &images[..length])), &NOW), Err(TranslateError::Malformed(0x0108)), "{count} {length}");
    }
}

#[test]
fn an_addition_belongs_to_the_command_before_it() {
    let tier = |tier| Operation::Addition(Addition::Tier(tier));
    let sections = sections(vec![Operation::SpliceNull, tier(1), Operation::TimeSignal { lead_time_milliseconds: 0 }, tier(0xFFE), Operation::SpliceNull], &NOW);
    assert_eq!(sections.iter().map(|section| section.tier).collect::<Vec<_>>(), [1, 0xFFE, 0xFFF]);
    assert_eq!(translate(&message(vec![tier(1), Operation::SpliceNull]), &NOW), Err(TranslateError::AdditionWithoutCommand(0x010F)));
}

#[test]
fn an_addition_that_scte_35_cannot_carry_is_refused() {
    let tones = |keys: &[u8]| Addition::Tones(Tones { lead_time_tenths: 0, keys: keys.to_vec() });
    let time = Addition::Time(TimeOfDay { seconds: 1, nanoseconds: 1_000_000_000, coordinated_universal_time_offset: 37 });
    for (addition, identifier) in [(tones(b""), 0x0109), (tones(b"12345678"), 0x0109), (tones(b"12A"), 0x0109), (Addition::Tier(0x1000), 0x010F), (time, 0x0110)] {
        assert_eq!(translate(&message(vec![Operation::SpliceNull, Operation::Addition(addition)]), &NOW), Err(TranslateError::Malformed(identifier)));
    }
}

#[test]
fn a_timestamp_of_coordinated_universal_time_has_a_place_in_the_stream() {
    let now = 1_798_000_000.0;
    let at = |seconds: f64, carried_at| {
        let whole = (now + seconds).floor();
        let timestamp = Timestamp::Utc { seconds: whole as u32, microseconds: 0 };
        Timing::presentation_time_of(&timestamp, carried_at, now)
    };
    assert_eq!(at(0.0, 5), Some(5));
    assert_eq!(at(2.0, 1000), Some(181_000));
    assert_eq!(at(2.0, TIME_MASK), Some(179_999), "past the end of the 33-bit clock");
    assert_eq!(at(-1.0, 1000), Some(TIME_MASK + 1 - 89_000), "over already");
    assert_eq!(at(20.0 * 3600.0, 0), None, "over half a turn away");
    for timestamp in [Timestamp::None, Timestamp::Gpi { number: 1, edge: 1 }, Timestamp::Vitc { hours: 1, minutes: 2, seconds: 3, frames: 4 }] {
        assert_eq!(Timing::presentation_time_of(&timestamp, 0, now), None);
    }
}

/// The lead time rules of ANSI/SCTE 104 2023: 0 on a normal start or end is immediate (section 9.3.1.1), and a lead time under 4000
/// milliseconds is told (section 12.3) but still translated as sent.
#[test]
fn a_lead_time_of_zero_is_immediate_and_a_short_one_is_remarked() {
    for splice_type in [1, 3] {
        let none = SpliceRequest { lead_time_milliseconds: 0, break_duration_tenths: 0, auto_return: false, ..request(splice_type) };
        assert_eq!(details(none, &NOW).unwrap().point, SplicePoint::ProgramImmediate, "splice_insert_type {splice_type}");
        let short = SpliceRequest { lead_time_milliseconds: 3999, break_duration_tenths: 0, auto_return: false, ..request(splice_type) };
        let translation = translate(&message(vec![Operation::SpliceInsert(short)]), &NOW).unwrap();
        assert_eq!(translation.remarks, [Remark::LeadTimeUnderMinimum(0x4000_0007)]);
        let SpliceCommand::SpliceInsert(insert) = &translation.sections[0].clear_body().unwrap().command else { panic!("{translation:?}") };
        assert_eq!(insert.details.as_ref().unwrap().point, SplicePoint::Program { presentation_time: Some(NOW.carried_at + 3999 * 90) });
    }
    // an immediate type ignores its lead time, and a cancellation has none
    for splice_type in [2, 4, 5] {
        let request = SpliceRequest { lead_time_milliseconds: 100, break_duration_tenths: 0, auto_return: false, ..request(splice_type) };
        assert_eq!(translate(&message(vec![Operation::SpliceInsert(request)]), &NOW).unwrap().remarks, []);
    }
}
