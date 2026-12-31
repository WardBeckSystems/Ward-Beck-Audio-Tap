// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The test vectors of Comcast/scte35-go (tests/reference/scte35-go.tsv, which gives their licence) against this crate.

use wbs_scte35::text::{from_base64, from_hexadecimal, to_base64, to_hexadecimal};
use wbs_scte35::{
    checksum, AudioChannel, BreakDuration, DecodeError, DeliveryRestrictions, Direction, SegmentationDescriptor, SegmentationDetails,
    SegmentationUpid, SpliceCommand, SpliceDescriptor, SpliceInformationSection, SpliceInsert, SpliceInsertDetails, SplicePoint, SubSegments,
};

struct Vector {
    valid: bool,
    name: &'static str,
    base64: &'static str,
}

fn vectors() -> Vec<Vector> {
    let lines = include_str!("reference/scte35-go.tsv").lines().filter(|line| !line.starts_with('#'));
    lines
        .map(|line| {
            let columns: Vec<&str> = line.split('\t').collect();
            Vector { valid: columns[0] == "valid", name: columns[1], base64: columns[2] }
        })
        .collect()
}

fn valid_sections() -> Vec<(&'static str, Vec<u8>)> {
    vectors().into_iter().filter(|vector| vector.valid).map(|vector| (vector.name, from_base64(vector.base64).unwrap())).collect()
}

fn section(name: &str) -> SpliceInformationSection {
    let bytes = valid_sections().into_iter().find(|(known, _)| *known == name).unwrap().1;
    SpliceInformationSection::decode(&bytes).unwrap()
}

fn command_and_descriptors(name: &str) -> (SpliceCommand, Vec<SpliceDescriptor>) {
    let body = section(name).clear_body().unwrap().clone();
    (body.command, body.descriptors)
}

fn segmentation(descriptor: &SpliceDescriptor) -> &SegmentationDetails {
    let SpliceDescriptor::Segmentation(SegmentationDescriptor { details: Some(details), .. }) = descriptor else { panic!("{descriptor:?}") };
    details
}

/// Gives a section shortened to `end` bytes and closed again with a right length and a right checksum. Why: only the
/// inner lengths can then tell that something is missing.
fn closed_at(section: &[u8], end: usize) -> Vec<u8> {
    let mut bytes = section[..end].to_vec();
    let length = (end + 4 - 3) as u16;
    bytes[1] = bytes[1] & 0xF0 | (length >> 8) as u8;
    bytes[2] = length as u8;
    let checksum = checksum(&bytes);
    bytes.extend_from_slice(&checksum.to_be_bytes());
    bytes
}

#[test]
fn every_valid_vector_is_written_as_it_was_read() {
    let sections = valid_sections();
    assert_eq!(sections.len(), 21);
    for (name, bytes) in sections {
        let section = SpliceInformationSection::decode(&bytes).unwrap_or_else(|error| panic!("{name}: {error}"));
        assert_eq!(section.encode().unwrap(), bytes, "{name}");
        assert_eq!(from_hexadecimal(&to_hexadecimal(&bytes)).unwrap(), bytes, "{name}");
    }
    for vector in vectors().iter().filter(|vector| vector.valid) {
        assert_eq!(to_base64(&from_base64(vector.base64).unwrap()), vector.base64, "{}", vector.name);
    }
}

#[test]
fn every_invalid_vector_is_refused() {
    let refused: Vec<_> = vectors()
        .iter()
        .filter(|vector| !vector.valid)
        .map(|vector| (vector.name, from_base64(vector.base64).map(|bytes| SpliceInformationSection::decode(&bytes).unwrap_err()).ok()))
        .collect();
    assert_eq!(
        refused,
        [
            ("Empty Data", Some(DecodeError::Truncated("table_id"))),
            ("Invalid Encoding", None),
            ("SpliceInsert Time Specified With Invalid Component Count", Some(DecodeError::TableIdentifier(0x16))),
            ("Invalid CRC_32", Some(DecodeError::Checksum { computed: 0xA798_3B73, received: 0xA798_3B74 })),
        ]
    );
}

#[test]
fn a_damaged_cue_can_still_be_shown() {
    let vector = vectors().into_iter().find(|vector| vector.name == "Invalid CRC_32").unwrap();
    let section = SpliceInformationSection::decode_ignoring_checksum(&from_base64(vector.base64).unwrap()).unwrap();
    assert!(matches!(section.clear_body().unwrap().command, SpliceCommand::SpliceInsert(_)));
}

#[test]
fn a_section_cut_at_any_length_is_refused() {
    for (name, bytes) in valid_sections() {
        for end in 0..bytes.len() {
            assert!(SpliceInformationSection::decode(&bytes[..end]).is_err(), "{name} cut at {end}");
            assert!(SpliceInformationSection::decode_ignoring_checksum(&bytes[..end]).is_err(), "{name} cut at {end}");
        }
        let mut longer = bytes.clone();
        longer.push(0xFF);
        assert_eq!(SpliceInformationSection::decode(&longer), Err(DecodeError::TrailingBytes(1)), "{name}");
    }
}

/// The stuffing has no length of its own, so only a cut inside it leaves a good section.
#[test]
fn a_section_cut_and_closed_again_is_refused_before_its_stuffing() {
    for (name, bytes) in valid_sections() {
        let stuffing = SpliceInformationSection::decode(&bytes).unwrap().clear_body().unwrap().alignment_stuffing.len();
        let end_of_descriptors = bytes.len() - 4 - stuffing;
        for end in 3..bytes.len() - 4 {
            let result = SpliceInformationSection::decode(&closed_at(&bytes, end));
            assert_eq!(result.is_ok(), end >= end_of_descriptors, "{name} cut at {end}: {result:?}");
        }
    }
}

/// Not a proof, but many wrong inputs: each byte of each vector is changed to 18 values, and each result that reads is written and
/// read again.
#[test]
fn a_changed_byte_never_makes_a_panic() {
    let mut read = 0;
    for (name, bytes) in valid_sections() {
        for position in 0..bytes.len() {
            for value in (0..=u8::MAX).step_by(15) {
                let mut changed = bytes.clone();
                changed[position] = value;
                let Ok(section) = SpliceInformationSection::decode_ignoring_checksum(&changed) else { continue };
                let written = section.encode().unwrap_or_else(|error| panic!("{name}, byte {position} = {value}: {error}"));
                assert_eq!(SpliceInformationSection::decode(&written).as_ref(), Ok(&section), "{name}, byte {position} = {value}");
                read += 1;
            }
        }
    }
    assert!(read > 10_000, "only {read} changed sections were read: the test does not reach the fields");
}

/// The values are those that the standard prints beside this sample (section 14.2).
#[test]
fn the_splice_insert_of_the_standard() {
    let (command, descriptors) = command_and_descriptors("Sample 14.2 splice_insert");
    assert_eq!(
        command,
        SpliceCommand::SpliceInsert(SpliceInsert {
            event_identifier: 0x4800_008F,
            details: Some(SpliceInsertDetails {
                direction: Direction::Out,
                event_identifier_compliance_flag: true,
                point: SplicePoint::Program { presentation_time: Some(0x0_7369_C02E) },
                break_duration: Some(BreakDuration { auto_return: true, duration: 0x0_0052_CCF5 }),
                unique_program_identifier: 0,
                available_number: 0,
                availables_expected: 0,
            }),
        })
    );
    assert_eq!(descriptors, [SpliceDescriptor::Avail { provider_available_identifier: 309 }]);
    let section = section("Sample 14.2 splice_insert");
    assert_eq!((section.tier, section.stream_access_point_type, section.time_adjustment), (0xFFF, 3, 0));
}

#[test]
fn the_placement_opportunity_start_of_the_standard() {
    let (command, descriptors) = command_and_descriptors("Sample 14.1 time_signal - Placement Opportunity Start");
    assert_eq!(command, SpliceCommand::TimeSignal { presentation_time: Some(0x0_72BD_0050) });
    assert_eq!(
        descriptors,
        [SpliceDescriptor::Segmentation(SegmentationDescriptor {
            event_identifier: 0x4800_008E,
            event_identifier_compliance_flag: true,
            details: Some(SegmentationDetails {
                components: None,
                duration: Some(0x01A5_99B0),
                delivery_restrictions: Some(DeliveryRestrictions {
                    web_delivery_allowed: false,
                    no_regional_blackout: true,
                    archive_allowed: true,
                    device_restrictions: 3,
                }),
                upid: SegmentationUpid { upid_type: 8, bytes: vec![0, 0, 0, 0, 0x2C, 0xA0, 0xA1, 0x8A] },
                type_identifier: 0x34,
                segment_number: 2,
                segments_expected: 0,
                sub_segments: None,
                additional_bytes: Vec::new(),
            }),
        })]
    );
}

#[test]
fn a_list_of_identifiers_is_read_and_made() {
    let (_, descriptors) = command_and_descriptors("Multiple SegmentationUPIDs");
    let upid = &segmentation(&descriptors[0]).upid;
    let identifiers = upid.identifiers().unwrap();
    assert_eq!(identifiers.iter().map(SegmentationUpid::type_name).collect::<Vec<_>>(), ["EIDR", "EIDR", "ADI"]);
    assert!(identifiers.iter().all(SegmentationUpid::has_valid_length));
    assert_eq!(identifiers[2].bytes, b"SIGNAL:Ly9EMGxKR0hFZUtpMHdCUVZnRUFnZz1");
    assert_eq!(&SegmentationUpid::list(&identifiers).unwrap(), upid);
}

#[test]
fn sub_segments_are_there_only_when_sent() {
    let (_, descriptors) = command_and_descriptors("Unused Subsegments Included");
    assert_eq!((segmentation(&descriptors[0]).type_identifier, segmentation(&descriptors[0]).sub_segments), (0x31, None));
    assert_eq!((segmentation(&descriptors[1]).type_identifier, segmentation(&descriptors[1]).sub_segments), (0x30, Some(SubSegments { number: 0, expected: 0 })));
}

#[test]
fn the_other_descriptors() {
    let (_, descriptors) = command_and_descriptors("SpliceInsert With DTMF");
    assert_eq!(descriptors, [SpliceDescriptor::Tones { lead_time_tenths: 80, keys: b"519*".to_vec() }]);
    let (_, descriptors) = command_and_descriptors("Signal with non-CUEI descriptor");
    assert_eq!(descriptors[0], SpliceDescriptor::Other { tag: 0, identifier: u32::from_be_bytes(*b"SAPS"), bytes: vec![0x0B] });
    let (_, descriptors) = command_and_descriptors("AudioDescriptor Underflow");
    let channel = AudioChannel { component_tag: 0, language: *b"eng", bit_stream_mode: 0, channel_count_code: 8, full_service: true };
    assert_eq!(descriptors, [SpliceDescriptor::Audio(vec![channel])]);
}

#[test]
fn an_adjusted_time_and_the_forms_of_old_senders() {
    let adjusted = section("AudioDescriptor Underflow");
    assert_eq!((adjusted.time_adjustment, adjusted.splice_time()), (5940, Some(7_337_557_610 + 5940)));
    assert!(!section("Legacy splice_command_length: 0xFFF").clear_body().unwrap().has_command_length);
    assert_eq!(section("Alignment Stuffing without Encryption").clear_body().unwrap().alignment_stuffing.len(), 3);
}
