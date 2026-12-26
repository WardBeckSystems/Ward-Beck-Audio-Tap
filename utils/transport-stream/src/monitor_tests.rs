// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The counters against known injected errors, and a long run of random damage over every parser.

use super::*;
use crate::{AudioCoding, Demultiplexer, Multiplexer, ProgramSetup, Receiver, Setup, StreamSetup};

/// A stream of one programme with one AC-3 (Audio Codec 3) stream, made by the multiplexer.
fn stream() -> Vec<u8> {
    let setup = Setup {
        transport_stream_identifier: 1,
        bits_per_second: 1_000_000,
        programs: vec![ProgramSetup { number: 1, map_packet_identifier: 0x100, clock_packet_identifier: 0x102, streams: vec![StreamSetup { packet_identifier: 0x101, coding: AudioCoding::Ac3, language: None }] }],
    };
    let mut multiplexer = Multiplexer::new(&setup).unwrap();
    let mut bytes = Vec::new();
    let mut time = 0u64;
    while bytes.len() < 188 * 3000 {
        let clock = multiplexer.clock();
        while time < clock + 45_000 {
            multiplexer.push(0x101, time + 27_000, &[0x0b; 768]).unwrap();
            time += 2880;
        }
        bytes.extend(multiplexer.packet());
    }
    bytes
}

/// Runs the demultiplexer and the monitor over `bytes` at the rate of the stream.
fn run(bytes: &[u8]) -> (Demultiplexer, Monitor) {
    let (mut demultiplexer, mut monitor) = (Demultiplexer::new(), Monitor::default());
    for (number, datagram) in bytes.chunks(188 * 7).enumerate() {
        let now = number as f64 * 188.0 * 7.0 * 8.0 / 1_000_000.0;
        for unit in demultiplexer.push(datagram) {
            monitor.presentation(unit.packet_identifier, unit.presentation_timestamp.unwrap_or(0));
        }
        let programs = demultiplexer.programs();
        monitor.observe(datagram, &programs, now);
        monitor.check(&programs, now);
    }
    (demultiplexer, monitor)
}

fn identifier(packet: &[u8]) -> u16 {
    u16::from_be_bytes([packet[1] & 0x1f, packet[2]])
}

#[test]
fn a_clean_stream_counts_nothing() {
    let (demultiplexer, monitor) = run(&stream());
    assert_eq!(monitor.counters(), MonitorCounters::default());
    assert_eq!(demultiplexer.counters().continuity_errors + demultiplexer.counters().transport_errors, 0);
}

#[test]
fn injected_errors_are_counted_exactly() {
    let packets: Vec<Vec<u8>> = stream().chunks(188).map(<[u8]>::to_vec).collect();
    // no PAT (Program Association Table) for the second half, then a lost and a damaged packet of the audio
    let half = packets.len() / 2;
    let mut kept: Vec<Vec<u8>> = packets.iter().enumerate().filter(|(number, packet)| *number < half || identifier(packet) != 0).map(|(_, packet)| packet.clone()).collect();
    let audio: Vec<usize> = kept.iter().enumerate().filter(|(_, packet)| identifier(packet) == 0x101).map(|(number, _)| number).collect();
    kept.remove(audio[40]);
    kept[audio[80]][1] |= 0x80;
    let (demultiplexer, monitor) = run(&kept.concat());
    assert_eq!(monitor.counters().program_association_errors, 1);
    assert_eq!(monitor.counters().program_map_errors, 0);
    // the lost packet, and the one marked as damaged (its counter is missed by the next)
    assert_eq!(demultiplexer.counters().continuity_errors, 2);
    assert_eq!(demultiplexer.counters().transport_errors, 1);
}

#[test]
fn a_stream_that_stops_is_a_packet_identifier_error() {
    let bytes = stream();
    let (demultiplexer, mut monitor) = run(&bytes);
    let programs = demultiplexer.programs();
    monitor.check(&programs, 100.0);
    monitor.check(&programs, 101.0);
    let counters = monitor.counters();
    assert_eq!((counters.program_association_errors, counters.program_map_errors, counters.packet_identifier_errors), (1, 1, 1));
}

/// A repeatable random number.
fn random(state: &mut u64) -> u64 {
    *state ^= *state << 13;
    *state ^= *state >> 7;
    *state ^= *state << 17;
    *state
}

/// Fuzz test: damaged, cut, shuffled and pure random input into the demultiplexer, the monitor and the receive buffer.
/// Nothing may panic. `WBS_FUZZ_ROUNDS` sets a longer run.
#[test]
fn random_damage_never_breaks_a_parser() {
    let base = stream();
    let rounds: usize = std::env::var("WBS_FUZZ_ROUNDS").ok().and_then(|text| text.parse().ok()).unwrap_or(300);
    let mut state = 0x9e37_79b9_7f4a_7c15u64;
    let (mut demultiplexer, mut monitor, mut receiver) = (Demultiplexer::new(), Monitor::default(), Receiver::new(0.01));
    for round in 0..rounds {
        let length = 1 + random(&mut state) as usize % 3000;
        let start = random(&mut state) as usize % (base.len() - length);
        let mut piece = base[start..start + length].to_vec();
        if round % 5 == 0 {
            piece.iter_mut().for_each(|byte| *byte = random(&mut state) as u8);
        }
        for _ in 0..random(&mut state) % 40 {
            let at = random(&mut state) as usize % piece.len();
            piece[at] = random(&mut state) as u8;
        }
        let now = round as f64 * 0.01;
        for unit in demultiplexer.push(&piece) {
            monitor.presentation(unit.packet_identifier, unit.presentation_timestamp.unwrap_or(0));
        }
        let programs = demultiplexer.programs();
        monitor.observe(&piece, &programs, now);
        monitor.check(&programs, now);
        // the same bytes as datagrams, with and without an RTP (Real-time Transport Protocol) like first byte
        if let Some(first) = piece.first_mut() {
            if round % 2 == 0 {
                *first = 0x80 | (*first & 0x3f);
            }
        }
        receiver.media(round % 2, &piece, now);
        receiver.repair_datagram(&piece, now);
        receiver.take(now);
    }
    demultiplexer.finish();
}
