// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Tests on streams built here, packet by packet. tests/ffmpeg.rs tests against streams from a different maker.
//! The audio codings named here are AAC (Advanced Audio Coding), 302M (PCM (Pulse Code Modulation) audio) and AC-3
//! (Audio Codec 3).

use super::*;
use crate::tables::checksum;

/// Makes one packet. A short body is filled up with an adaptation field.
pub(crate) fn packet(packet_identifier: u16, unit_start: bool, counter: u8, body: &[u8]) -> Vec<u8> {
    assert!(body.len() <= PACKET_SIZE - 4);
    let [high, low] = packet_identifier.to_be_bytes();
    let stuffing = PACKET_SIZE - 4 - body.len();
    let control = if stuffing == 0 { 0x10 } else { 0x30 };
    let mut packet = vec![SYNCHRONISATION_BYTE, high | if unit_start { 0x40 } else { 0 }, low, control | (counter & 0x0f)];
    if stuffing > 0 {
        packet.push(stuffing as u8 - 1);
        if stuffing > 1 {
            packet.push(0);
            packet.resize(4 + stuffing, 0xff);
        }
    }
    packet.extend_from_slice(body);
    packet
}

/// Makes a table section with its CRC.
pub(crate) fn section(table_identifier: u8, table_identifier_extension: u16, body: &[u8]) -> Vec<u8> {
    let length = 5 + body.len() + 4;
    let [high, low] = table_identifier_extension.to_be_bytes();
    let mut section = vec![table_identifier, 0xb0 | (length >> 8) as u8, length as u8, high, low, 0xc1, 0, 0];
    section.extend_from_slice(body);
    section.extend(checksum(&section).to_be_bytes());
    section
}

/// Puts a section in packets, after a pointer field of 0.
pub(crate) fn section_packets(packet_identifier: u16, section: &[u8]) -> Vec<u8> {
    let mut payload = vec![0];
    payload.extend_from_slice(section);
    payload.chunks(PACKET_SIZE - 4).enumerate().flat_map(|(number, part)| packet(packet_identifier, number == 0, number as u8, part)).collect()
}

/// Two programmes: programme 1 with video and two audio streams, programme 2 with enough audio streams that its PMT
/// crosses a packet boundary.
fn tables() -> Vec<u8> {
    let mut stream = section_packets(0, &section(0, 1, &[0, 0, 0xe0, 0x10, 0, 1, 0xf0, 0x00, 0, 2, 0xf1, 0x00]));
    let first = [
        0xe1, 0x00, 0xf0, 0x00, // clock on 0x100, no programme information
        0x1b, 0xe1, 0x00, 0xf0, 0x00, // video
        0x0f, 0xe1, 0x01, 0xf0, 0x06, 0x0a, 0x04, b'e', b'n', b'g', 0, // AAC, English
        0x06, 0xe1, 0x02, 0xf0, 0x06, 0x05, 0x04, b'B', b'S', b'S', b'D', // 302M
    ];
    stream.extend(section_packets(0x1000, &section(2, 1, &first)));
    let mut second = vec![0xe2, 0x01, 0xf0, 0x00];
    for number in 0..40u8 {
        second.extend([0x06, 0xe2, number, 0xf0, 0x03, 0x6a, 0x01, 0x00]); // AC-3 as DVB (Digital Video Broadcasting) says it
    }
    stream.extend(section_packets(0x1100, &section(2, 2, &second)));
    stream
}

/// Makes the PES packets of one audio unit on `packet_identifier`, with the counters from `counter`.
fn unit(packet_identifier: u16, counter: u8, presentation_timestamp: u64, data: &[u8]) -> Vec<u8> {
    let [high, low] = (8 + data.len() as u16).to_be_bytes();
    let mut bytes = vec![0, 0, 1, 0xc0, high, low, 0x80, 0x80, 5];
    bytes.extend([
        0x21 | (((presentation_timestamp >> 30) & 7) as u8) << 1,
        (presentation_timestamp >> 22) as u8,
        ((presentation_timestamp >> 14) as u8) | 1,
        (presentation_timestamp >> 7) as u8,
        ((presentation_timestamp << 1) as u8) | 1,
    ]);
    bytes.extend_from_slice(data);
    bytes.chunks(PACKET_SIZE - 4).enumerate().flat_map(|(number, part)| packet(packet_identifier, number == 0, counter + number as u8, part)).collect()
}

#[test]
fn lists_the_programmes_and_their_audio() {
    let mut demultiplexer = Demultiplexer::new();
    demultiplexer.push(&tables());
    let programs = demultiplexer.programs();
    assert_eq!(programs.len(), 2);
    assert_eq!((programs[0].number, programs[0].clock_packet_identifier), (1, Some(0x100)));
    assert_eq!(
        programs[0].streams.iter().map(|stream| (stream.packet_identifier, stream.audio, stream.language.as_deref())).collect::<Vec<_>>(),
        vec![(0x100, None, None), (0x101, Some(AudioCoding::AacAdts), Some("eng")), (0x102, Some(AudioCoding::Pcm302m), None)]
    );
    assert_eq!(programs[1].streams.len(), 40);
    assert!(programs[1].streams.iter().all(|stream| stream.audio == Some(AudioCoding::Ac3)));
    assert_eq!(demultiplexer.counters().checksum_errors, 0);
}

#[test]
fn a_section_with_a_wrong_checksum_is_not_used() {
    let mut stream = tables()[..PACKET_SIZE].to_vec();
    stream[PACKET_SIZE - 1] ^= 1;
    let mut demultiplexer = Demultiplexer::new();
    demultiplexer.push(&stream);
    demultiplexer.finish();
    assert!(demultiplexer.programs().is_empty());
    assert_eq!(demultiplexer.counters().checksum_errors, 1);
}

#[test]
fn gives_whole_units_with_their_times_from_pieces_of_any_size() {
    let audio: Vec<u8> = (0..700u32).map(|value| value as u8).collect();
    let mut stream = tables();
    stream.extend(unit(0x101, 0, 0x1_2345_6789, &audio));
    stream.extend(unit(0x102, 0, 90_000, b"pulse code"));
    let mut demultiplexer = Demultiplexer::new();
    let mut units: Vec<AccessUnit> = stream.chunks(101).flat_map(|piece| demultiplexer.push(piece)).collect();
    units.extend(demultiplexer.finish());
    assert_eq!(units.len(), 2);
    assert_eq!(units[0], AccessUnit { packet_identifier: 0x101, presentation_timestamp: Some(0x1_2345_6789), decoding_timestamp: None, data: audio });
    assert_eq!((units[1].packet_identifier, &units[1].data[..]), (0x102, &b"pulse code"[..]));
    assert_eq!(demultiplexer.counters().damaged_units, 0);
}

#[test]
fn only_the_chosen_streams_are_collected() {
    let mut stream = tables();
    stream.extend(unit(0x101, 0, 0, b"one"));
    stream.extend(unit(0x102, 0, 0, b"two"));
    let mut demultiplexer = Demultiplexer::new();
    demultiplexer.choose(Some(BTreeSet::from([0x102])));
    let units = demultiplexer.push(&stream);
    assert_eq!(units.iter().map(|unit| unit.packet_identifier).collect::<Vec<_>>(), vec![0x102]);
}

#[test]
fn a_lost_packet_is_counted_and_its_unit_is_thrown_away() {
    let audio = vec![7; 500];
    let mut stream = tables();
    let mut broken = unit(0x101, 0, 0, &audio);
    broken.drain(PACKET_SIZE..2 * PACKET_SIZE);
    stream.extend(broken);
    stream.extend(unit(0x101, 3, 3000, &audio));
    let mut demultiplexer = Demultiplexer::new();
    let units = demultiplexer.push(&stream);
    assert_eq!(units.iter().map(|unit| unit.presentation_timestamp).collect::<Vec<_>>(), vec![Some(3000)]);
    let counters = demultiplexer.counters();
    assert_eq!((counters.continuity_errors, counters.damaged_units), (1, 1));
}

#[test]
fn counts_duplicate_scrambled_and_marked_packets() {
    let good = unit(0x101, 0, 0, b"audio");
    let mut scrambled = unit(0x101, 1, 0, b"secret");
    scrambled[3] |= 0x80;
    let mut marked = unit(0x101, 2, 0, b"bad");
    marked[1] |= 0x80;
    let stream = [tables(), good.clone(), good, scrambled, marked].concat();
    let mut demultiplexer = Demultiplexer::new();
    assert_eq!(demultiplexer.push(&stream).len(), 1);
    let counters = demultiplexer.counters();
    assert_eq!((counters.duplicate_packets, counters.scrambled_packets, counters.transport_errors), (1, 1, 1));
}

#[test]
fn finds_the_packet_boundary_again() {
    let mut stream = vec![0x47, 1, 2, 3, 4]; // the end of a packet that was joined in the middle
    stream.extend(tables());
    stream.extend([9; 50]); // noise
    stream.extend(unit(0x101, 0, 0, b"after"));
    stream.extend(unit(0x101, 1, 0, b"more"));
    let mut demultiplexer = Demultiplexer::new();
    assert_eq!(demultiplexer.push(&stream).len(), 2);
    assert_eq!(demultiplexer.counters().synchronisation_losses, 1);
}

#[test]
fn any_bytes_are_safe() {
    // A simple fixed generator: the same bytes on every run.
    let mut state = 0x2545_f491u32;
    let mut random = move || {
        state ^= state << 13;
        state ^= state >> 17;
        state ^= state << 5;
        state as u8
    };
    let good = [tables(), unit(0x101, 0, 0, &[1; 600])].concat();
    for _ in 0..2000 {
        let mut stream = good.clone();
        for _ in 0..8 {
            let position = (random() as usize * 256 + random() as usize) % stream.len();
            // Keep the synchronisation bytes, so that the damage reaches the fields behind them.
            if !position.is_multiple_of(PACKET_SIZE) {
                stream[position] = random();
            }
        }
        let mut demultiplexer = Demultiplexer::new();
        demultiplexer.push(&stream);
        demultiplexer.finish();
        // Damaged tables fail the CRC, so the table parser also gets random bodies with a good CRC.
        let mut tables = tables::Tables::default();
        let mut counters = Counters::default();
        let body: Vec<u8> = (0..random() % 60).map(|_| random()).collect();
        tables.read(0, true, &[&[0], &section(0, 1, &[0, 1, 0xe0, 0x20])[..]].concat(), &mut counters);
        tables.read(0x20, true, &[&[0], &section(2, 1, &body)[..]].concat(), &mut counters);
        let mut noise = vec![random() % 4];
        noise.extend(body);
        tables.read(0x20, true, &noise, &mut counters);
    }
}

/// Gives a table that names `count` programmes, over as many sections as it takes, all with their map on 0x1000.
fn association_of(count: u16) -> Vec<u8> {
    let numbers: Vec<u16> = (1..=count).collect();
    let mut stream = Vec::new();
    for (section_number, part) in numbers.chunks(200).enumerate() {
        let entries: Vec<u8> = part.iter().flat_map(|number| [(number >> 8) as u8, *number as u8, 0xf0, 0x00]).collect();
        let mut section = section(0, 1, &entries);
        section[6] = section_number as u8;
        section.truncate(section.len() - 4);
        section.extend(checksum(&section).to_be_bytes());
        // Each section starts its counter where the one before it stopped, or the break would throw it away.
        let packets_before = stream.len() / PACKET_SIZE;
        let mut packets = section_packets(0, &section);
        for (number, packet) in packets.chunks_mut(PACKET_SIZE).enumerate() {
            packet[3] = (packet[3] & 0xf0) | ((packets_before + number) & 0x0f) as u8;
        }
        stream.extend(packets);
    }
    stream
}

#[test]
fn the_tables_keep_a_limited_number_of_programmes_and_streams() {
    let mut demultiplexer = Demultiplexer::new();
    demultiplexer.push(&association_of(1000));
    assert_eq!(demultiplexer.programs().len(), tables::MOST_PROGRAMS);
    let mut map = vec![0xe1, 0x00, 0xf0, 0x00];
    for number in 0..200u8 {
        map.extend([0x0f, 0xe2, number, 0xf0, 0x00]);
    }
    demultiplexer.push(&section_packets(0x1000, &section(2, 1, &map)));
    assert_eq!(demultiplexer.programs()[0].streams.len(), tables::MOST_STREAMS_OF_A_PROGRAM);
}

#[test]
fn all_units_together_have_a_limit() {
    let mut units = units::Units::default();
    let (mut complete, mut counters) = (Vec::new(), Counters::default());
    // The length field is 0: each unit goes on until its next start. Forty of them, three mebibytes each.
    let part = vec![0; 1 << 20];
    for packet_identifier in 0..40 {
        units.read(packet_identifier, true, &[0, 0, 1, 0xc0, 0, 0, 0x80, 0, 0], &mut complete, &mut counters);
        (0..3).for_each(|_| units.read(packet_identifier, false, &part, &mut complete, &mut counters));
    }
    units.finish(&mut complete, &mut counters);
    let collected: usize = complete.iter().map(|unit| unit.data.len()).sum();
    assert!(collected <= units::MOST_COLLECTED, "{collected} bytes");
    assert!(complete.len() >= 20, "the first units stay whole");
    assert_eq!(complete.len() + counters.damaged_units as usize, 40);
}
