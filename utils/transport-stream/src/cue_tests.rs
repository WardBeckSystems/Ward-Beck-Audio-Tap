// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Splice cues read from streams built here, and sent by the multiplexer and read back. A PCR is a Program Clock
//! Reference; a CRC is a Cyclic Redundancy Check.

use wbs_scte35::{DecodeError, SpliceCommand, SpliceDescriptor, SpliceInformationSection, CUE_IDENTIFIER};

use super::tests::{packet, section, section_packets};
use super::*;

const CUES: u16 = 0x1f0;
const MOVED_CUES: u16 = 0x1f1;
const REGISTRATION: [u8; 6] = [0x05, 0x04, b'C', b'U', b'E', b'I'];

/// A time_signal at `presentation_time` with `extra` bytes of a private descriptor, to make it long.
fn time_signal(presentation_time: u64, extra: usize) -> Vec<u8> {
    let descriptors = (0..extra.div_ceil(200)).map(|_| SpliceDescriptor::Other { tag: 0x80, identifier: CUE_IDENTIFIER + 1, bytes: vec![0x55; 200] }).collect();
    SpliceInformationSection::new(SpliceCommand::TimeSignal { presentation_time: Some(presentation_time) }, descriptors).encode().unwrap()
}

/// A PMT (Program Map Table) section of programme 1 with this version: the clock on 0x100, and one stream.
fn map(version: u8, program_information: &[u8], stream_type: u8, packet_identifier: u16, stream_information: &[u8]) -> Vec<u8> {
    let [high, low] = (0xe000 | packet_identifier).to_be_bytes();
    let mut body = vec![0xe1, 0x00, 0xf0, program_information.len() as u8];
    body.extend(program_information);
    body.extend([stream_type, high, low, 0xf0, stream_information.len() as u8]);
    body.extend(stream_information);
    let mut section = section(2, 1, &body);
    section[5] = 0xc1 | version << 1;
    section.truncate(section.len() - 4);
    section.extend(tables::checksum(&section).to_be_bytes());
    section
}

fn association() -> Vec<u8> {
    section_packets(0, &section(0, 1, &[0, 1, 0xf0, 0x00]))
}

/// Makes the packets of a payload that is ready (its pointer field too), from this continuity counter on.
fn packets(packet_identifier: u16, counter: u8, payload: &[u8]) -> Vec<Vec<u8>> {
    payload.chunks(PACKET_SIZE - 4).enumerate().map(|(number, part)| packet(packet_identifier, number == 0, counter + number as u8, part)).collect()
}

/// A packet with the PCR `time` (90 kilohertz ticks) on the packet identifier 0x100 and no payload.
fn clock(time: u64) -> Vec<u8> {
    let mut packet = vec![0xff; PACKET_SIZE];
    packet[..6].copy_from_slice(&[0x47, 0x01, 0x00, 0x20, 183, 0x10]);
    packet[6..12].copy_from_slice(&(time << 15 | 0x7e00).to_be_bytes()[2..]);
    packet
}

fn with_pointer(section: &[u8]) -> Vec<u8> {
    [&[0], section].concat()
}

/// A demultiplexer that knows the cue packet identifier.
fn prepared() -> Demultiplexer {
    let mut demultiplexer = Demultiplexer::new();
    demultiplexer.collect_cues();
    demultiplexer.push(&association());
    demultiplexer.push(&section_packets(0x1000, &map(0, &REGISTRATION, 0x86, CUES, &[])));
    demultiplexer
}

#[test]
fn a_cue_stream_is_known_by_its_type_and_registration() {
    let known = |program_information: &[u8], stream_type: u8, stream_information: &[u8]| {
        let mut demultiplexer = Demultiplexer::new();
        demultiplexer.push(&association());
        demultiplexer.push(&section_packets(0x1000, &map(0, program_information, stream_type, CUES, stream_information)));
        let program = demultiplexer.programs().remove(0);
        (program.streams[0].cues, program.cue_registration)
    };
    assert_eq!(known(&REGISTRATION, 0x86, &[]), (true, true));
    assert_eq!(known(&[], 0x86, &[]), (true, false), "the registration is missing, and that is told");
    assert_eq!(known(&[0x05, 4, b'H', b'D', b'M', b'V'], 0x86, &[]), (false, false), "the sound of a film for sale");
    assert_eq!(known(&[], 0x86, &[0x05, 4, b'D', b'T', b'S', b'2']), (false, false), "the stream says it is something else");
    assert_eq!(known(&[], 0x06, &REGISTRATION), (true, false));
    assert_eq!(known(&REGISTRATION, 0x06, &[]), (false, true), "private data of a programme with cues");
    assert_eq!(known(&REGISTRATION, 0x1b, &[]), (false, true));
}

#[test]
fn a_cue_in_one_packet_is_read_with_its_time() {
    let mut demultiplexer = prepared();
    let before_the_wrap = (1 << 33) - 90_000;
    demultiplexer.push(&clock(before_the_wrap));
    let sent = time_signal(4 * 90_000, 0);
    demultiplexer.push(&packets(CUES, 0, &with_pointer(&sent)).concat());
    let cues = demultiplexer.take_cues();
    assert_eq!(cues.len(), 1);
    assert_eq!((cues[0].packet_identifier, &cues[0].programs[..], cues[0].stream_time, &cues[0].section), (CUES, &[1][..], Some(before_the_wrap), &sent));
    assert_eq!(cues[0].ticks_to_splice(), Some(5 * 90_000), "across the wrap");
    assert!(demultiplexer.take_cues().is_empty(), "each cue is given once");
    assert_eq!((demultiplexer.counters().cues, demultiplexer.counters().damaged_cues), (1, 0));
}

#[test]
fn a_cue_over_several_packets_is_joined() {
    let mut demultiplexer = prepared();
    let (long, short) = (time_signal(90_000, 800), time_signal(180_000, 0));
    // the short one starts in the last packet of the long one
    let mut parts = packets(CUES, 0, &with_pointer(&long));
    assert!(parts.len() > 4);
    let last = parts.pop().unwrap();
    let tail = long.len() + 1 - parts.len() * (PACKET_SIZE - 4);
    let mut payload = vec![tail as u8];
    payload.extend(&long[long.len() - tail..]);
    let begun = 10;
    assert!(payload.len() + begun <= PACKET_SIZE - 4 && begun < short.len());
    payload.extend(&short[..begun]);
    parts.push(packet(CUES, true, last[3], &payload));
    parts.push(packet(CUES, false, last[3] + 1, &short[begun..]));
    for part in parts {
        demultiplexer.push(&clock(0)); // other packets come between
        demultiplexer.push(&part);
    }
    let cues = demultiplexer.take_cues();
    assert_eq!(cues.iter().map(|cue| cue.section.clone()).collect::<Vec<_>>(), [long, short]);
    assert!(cues.iter().all(|cue| cue.contents.is_ok()));
}

#[test]
fn a_damaged_cue_is_told_and_counted_and_a_cut_one_is_only_counted() {
    let mut demultiplexer = prepared();
    let mut wrong = time_signal(90_000, 0);
    let end = wrong.len() - 1;
    wrong[end] ^= 1;
    demultiplexer.push(&packets(CUES, 0, &with_pointer(&wrong)).concat());
    let cues = demultiplexer.take_cues();
    assert!(matches!(cues[0].contents, Err(DecodeError::Checksum { .. })));
    assert_eq!((cues[0].ticks_to_splice(), demultiplexer.counters().damaged_cues, demultiplexer.counters().cues), (None, 1, 0));
    // a packet in the middle is lost: the section is not joined from the wrong parts
    let mut parts = packets(CUES, 1, &with_pointer(&time_signal(90_000, 800)));
    parts.remove(2);
    let next = parts.len() as u8 + 2;
    demultiplexer.push(&parts.concat());
    demultiplexer.push(&packets(CUES, next, &with_pointer(&time_signal(90_000, 0))).concat());
    assert_eq!(demultiplexer.take_cues().iter().map(|cue| cue.contents.is_ok()).collect::<Vec<_>>(), [true]);
    assert_eq!((demultiplexer.counters().damaged_cues, demultiplexer.counters().cues), (2, 1));
    assert_eq!(demultiplexer.counters().checksum_errors, 0, "the programme tables are good");
}

#[test]
fn a_cue_packet_identifier_can_appear_and_move() {
    let mut demultiplexer = Demultiplexer::new();
    demultiplexer.collect_cues();
    demultiplexer.push(&association());
    let table = |version: u8, map: &[u8]| packets(0x1000, version, &with_pointer(map)).concat();
    let cue = |packet_identifier: u16, counter: u8, time: u64| packets(packet_identifier, counter, &with_pointer(&time_signal(time, 0))).concat();
    let times = |demultiplexer: &mut Demultiplexer| demultiplexer.take_cues().iter().map(|cue| (cue.packet_identifier, cue.contents.as_ref().unwrap().splice_time().unwrap())).collect::<Vec<_>>();
    demultiplexer.push(&table(0, &map(0, &[], 0x1b, 0x200, &[])));
    demultiplexer.push(&cue(CUES, 0, 1));
    assert!(times(&mut demultiplexer).is_empty(), "nobody has announced it");
    demultiplexer.push(&table(1, &map(1, &REGISTRATION, 0x86, CUES, &[])));
    demultiplexer.push(&cue(CUES, 1, 2));
    assert_eq!(times(&mut demultiplexer), [(CUES, 2)]);
    // the first part of a section, then the move: the old part must not come out
    let long = packets(CUES, 2, &with_pointer(&time_signal(3, 400)));
    demultiplexer.push(&long[0]);
    demultiplexer.push(&table(2, &map(2, &REGISTRATION, 0x86, MOVED_CUES, &[])));
    demultiplexer.push(&long[1..].concat());
    demultiplexer.push(&cue(CUES, 5, 4));
    demultiplexer.push(&cue(MOVED_CUES, 0, 5));
    assert_eq!(times(&mut demultiplexer), [(MOVED_CUES, 5)]);
}

#[test]
fn cues_are_kept_only_when_asked_for() {
    let mut demultiplexer = Demultiplexer::new();
    demultiplexer.push(&association());
    demultiplexer.push(&section_packets(0x1000, &map(0, &REGISTRATION, 0x86, CUES, &[])));
    demultiplexer.push(&packets(CUES, 0, &with_pointer(&time_signal(1, 0))).concat());
    assert!(demultiplexer.take_cues().is_empty());
}

#[test]
fn any_bytes_on_a_cue_stream_are_safe() {
    let mut state = 0x9e37_79b9u32;
    let mut random = move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state as usize
    };
    let good = [packets(CUES, 0, &with_pointer(&time_signal(90_000, 600))).concat(), clock(0), packets(CUES, 4, &with_pointer(&time_signal(1, 0))).concat()].concat();
    for _ in 0..5000 {
        let mut stream = good.clone();
        for _ in 0..4 {
            let position = random() % stream.len();
            // Keep the synchronisation bytes, so that the damage reaches the fields behind them.
            if !position.is_multiple_of(PACKET_SIZE) {
                stream[position] = random() as u8;
            }
        }
        let mut demultiplexer = prepared();
        demultiplexer.push(&stream);
        demultiplexer.finish();
        assert!(demultiplexer.take_cues().iter().all(|cue| cue.section.len() <= 4098));
    }
}

fn multiplexer() -> Multiplexer {
    let streams = vec![StreamSetup { packet_identifier: 0x101, coding: AudioCoding::Mpeg, language: None }];
    let program = ProgramSetup { number: 1, map_packet_identifier: 0x1000, clock_packet_identifier: 0x100, streams };
    Multiplexer::new(&Setup { transport_stream_identifier: 1, bits_per_second: 2_000_000, programs: vec![program] }).unwrap()
}

/// The version numbers of the PAT (Program Association Table) and the PMT in a packet that starts one.
fn table_version(packet: &[u8]) -> Option<(u16, u8)> {
    let packet_identifier = u16::from_be_bytes([packet[1] & 0x1f, packet[2]]);
    (matches!(packet_identifier, 0 | 0x1000) && packet[1] & 0x40 != 0).then(|| (packet_identifier, packet[10] >> 1 & 0x1f))
}

#[test]
fn a_cue_stream_added_on_the_air_gets_a_new_table_version_before_its_first_cue() {
    let mut multiplexer = multiplexer();
    let (mut demultiplexer, mut monitor) = (Demultiplexer::new(), Monitor::default());
    demultiplexer.collect_cues();
    let (short, long) = (time_signal(5 * 90_000, 0), time_signal(6 * 90_000, 1000));
    let (mut versions, mut cues, mut added_at) = (Vec::new(), Vec::new(), None);
    while multiplexer.clock() < 8 * 90_000 {
        let now = multiplexer.clock();
        if added_at.is_none() && now > 95_000 {
            added_at = Some(now);
            multiplexer.add_cues(1, CUES).unwrap();
            // the later one is given first
            multiplexer.push_cue(CUES, 2 * 90_000, &long).unwrap();
            multiplexer.push_cue(CUES, 0, &short).unwrap();
        }
        let packet = multiplexer.packet();
        if let Some(version) = table_version(&packet).filter(|version| versions.last() != Some(version)) {
            versions.push(version);
        }
        demultiplexer.push(&packet);
        monitor.observe(&packet, &demultiplexer.programs(), now as f64 / 90_000.0);
        monitor.check(&demultiplexer.programs(), now as f64 / 90_000.0);
        cues.extend(demultiplexer.take_cues().into_iter().map(|cue| (now, cue)));
    }
    versions.dedup();
    assert!(versions.contains(&(0x1000, 0)) && versions.ends_with(&[(0, 0), (0x1000, 1)]), "the programme table alone has a new version: {versions:?}");
    assert_eq!(cues.iter().map(|(_, cue)| &cue.section).collect::<Vec<_>>(), [&short, &long]);
    assert!(cues[0].0 - added_at.unwrap() < 900, "at once after the tables: {}", cues[0].0 - added_at.unwrap());
    assert!((180_000..181_500).contains(&cues[1].0), "at its time: {}", cues[1].0);
    let program = demultiplexer.programs().remove(0);
    assert!(program.cue_registration && program.streams.iter().any(|stream| stream.cues && stream.stream_type == 0x86));
    let counters = demultiplexer.counters();
    assert_eq!((counters.continuity_errors, counters.checksum_errors, counters.damaged_cues, multiplexer.counters().cues), (0, 0, 0, 2));
    let errors = monitor.counters();
    // the audio stream of this test has no units: that is the one missing packet identifier. The silent cues are none.
    assert_eq!((errors.program_map_errors, errors.program_association_errors, errors.clock_errors, errors.packet_identifier_errors), (0, 0, 0, 1));
}

#[test]
fn a_cue_stream_from_the_start_is_in_the_first_version_and_wrong_sections_are_refused() {
    let mut multiplexer = multiplexer();
    assert!(multiplexer.add_cues(2, CUES).is_err() && multiplexer.add_cues(1, 0x101).is_err());
    multiplexer.add_cues(1, CUES).unwrap();
    assert!(multiplexer.add_cues(1, CUES).is_err(), "used");
    let mut wrong = time_signal(1, 0);
    wrong[10] ^= 1;
    assert_eq!(multiplexer.push_cue(CUES, 0, &wrong), Err(PushError::BadSection));
    assert_eq!(multiplexer.push_cue(CUES, 0, &section(2, 1, &[0; 8])), Err(PushError::BadSection));
    assert_eq!(multiplexer.push_cue(MOVED_CUES, 0, &time_signal(1, 0)), Err(PushError::UnknownPacketIdentifier));
    let mut demultiplexer = Demultiplexer::new();
    for _ in 0..20 {
        let packet = multiplexer.packet();
        assert!(table_version(&packet).is_none_or(|(_, version)| version == 0));
        demultiplexer.push(&packet);
    }
    assert!(demultiplexer.programs()[0].streams[1].cues);
    for time in 0..64 {
        multiplexer.push_cue(CUES, 90_000_000, &time_signal(time, 0)).unwrap();
    }
    assert_eq!(multiplexer.push_cue(CUES, 90_000_000, &time_signal(1, 0)), Err(PushError::Full));
}
