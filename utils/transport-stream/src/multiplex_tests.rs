// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The multiplexer, read back packet by packet and by the demultiplexer. 302M is the PCM (Pulse Code Modulation)
//! audio format of the tests; a PCR is a Program Clock Reference.

use super::*;

const RATE: u64 = 2_000_000;

fn setup() -> Setup {
    let stream = |packet_identifier, coding, language: &str| StreamSetup { packet_identifier, coding, language: Some(language.into()) };
    Setup {
        transport_stream_identifier: 7,
        bits_per_second: RATE,
        programs: vec![
            ProgramSetup {
                number: 1,
                map_packet_identifier: 0x1000,
                clock_packet_identifier: 0x100,
                streams: vec![stream(0x101, AudioCoding::Mpeg, "eng"), stream(0x102, AudioCoding::Ac3, "fra")],
            },
            ProgramSetup {
                number: 2,
                map_packet_identifier: 0x1001,
                clock_packet_identifier: 0x200,
                streams: vec![stream(0x201, AudioCoding::Pcm302m, "spa")],
            },
        ],
    }
}

/// Runs the multiplexer for two seconds with a unit on each stream each 24 milliseconds.
fn run(multiplexer: &mut Multiplexer) -> Vec<u8> {
    let mut stream = Vec::new();
    let mut number = 0u64;
    while multiplexer.clock() < 2 * 90_000 {
        while number < 70 && number * 2160 <= multiplexer.clock() + 4500 {
            for packet_identifier in [0x101, 0x102, 0x201] {
                multiplexer.push(packet_identifier, 9000 + number * 2160, &[number as u8; 500]).expect("room");
            }
            number += 1;
        }
        stream.extend(multiplexer.packet());
    }
    stream
}

#[test]
fn the_stream_reads_back_with_all_its_units() {
    let mut multiplexer = Multiplexer::new(&setup()).expect("a good setup");
    let stream = run(&mut multiplexer);
    let mut demultiplexer = Demultiplexer::new();
    let mut units = demultiplexer.push(&stream);
    units.extend(demultiplexer.finish());

    let programs = demultiplexer.programs();
    assert_eq!(programs.iter().map(|program| program.clock_packet_identifier).collect::<Vec<_>>(), [Some(0x100), Some(0x200)]);
    let streams: Vec<_> = programs.iter().flat_map(|program| &program.streams).map(|stream| (stream.audio, stream.language.clone())).collect();
    assert_eq!(
        streams,
        [(Some(AudioCoding::Mpeg), Some("eng".into())), (Some(AudioCoding::Ac3), Some("fra".into())), (Some(AudioCoding::Pcm302m), Some("spa".into()))]
    );
    for packet_identifier in [0x101, 0x102, 0x201] {
        let own: Vec<_> = units.iter().filter(|unit| unit.packet_identifier == packet_identifier).collect();
        assert_eq!(own.len(), 70);
        for (number, unit) in own.iter().enumerate() {
            assert_eq!(unit.presentation_timestamp, Some(9000 + number as u64 * 2160));
            assert_eq!(unit.data, [number as u8; 500]);
        }
    }
    let counters = demultiplexer.counters();
    assert_eq!((counters.continuity_errors, counters.checksum_errors, counters.damaged_units, counters.synchronisation_losses), (0, 0, 0, 0));
    assert_eq!((multiplexer.counters().late_units, multiplexer.counters().dropped_units), (0, 0));
    assert!(multiplexer.counters().null_packets > 0);
}

/// The clock references name their place at the constant rate, and references and tables come often enough.
#[test]
fn clock_references_and_tables_keep_time() {
    let stream = run(&mut Multiplexer::new(&setup()).expect("a good setup"));
    let ticks_of_byte = |byte: usize| byte as u64 * 8 * 27_000_000 / RATE;
    let mut last_clock = [None::<usize>; 2];
    let mut last_table = None::<usize>;
    let mut clocks_seen = 0;
    for (number, packet) in stream.chunks_exact(PACKET_SIZE).enumerate() {
        let packet_identifier = u16::from_be_bytes([packet[1] & 0x1f, packet[2]]);
        if packet_identifier == 0x100 || packet_identifier == 0x200 {
            let mut field = [0; 8];
            field[2..].copy_from_slice(&packet[6..12]);
            let field = u64::from_be_bytes(field);
            assert_eq!((field >> 15) * 300 + (field & 0x1ff), ticks_of_byte(number * PACKET_SIZE + 10));
            let last = &mut last_clock[usize::from(packet_identifier == 0x200)];
            if let Some(last) = last.replace(number) {
                assert!(ticks_of_byte((number - last) * PACKET_SIZE) <= 27_000_000 / 25, "a reference each 40 milliseconds");
            }
            clocks_seen += 1;
        }
        if packet_identifier == 0 {
            if let Some(last) = last_table.replace(number) {
                assert!(ticks_of_byte((number - last) * PACKET_SIZE) <= 27_000_000 / 5, "tables each 200 milliseconds");
            }
        }
    }
    assert!(clocks_seen > 100);
}

#[test]
fn a_unit_past_its_time_is_dropped_and_counted() {
    let mut multiplexer = Multiplexer::new(&setup()).expect("a good setup");
    for _ in 0..2000 {
        multiplexer.packet();
    }
    multiplexer.push(0x101, 0, &[1; 100]).expect("room");
    multiplexer.packet();
    assert_eq!(multiplexer.counters().dropped_units, 1);
    assert_eq!(multiplexer.push(0x999, 0, &[1]), Err(PushError::UnknownPacketIdentifier));
    assert_eq!(multiplexer.push(0x101, 0, &[]), Err(PushError::BadLength));
    assert_eq!(multiplexer.push(0x101, 0, &vec![0; 70_000]), Err(PushError::BadLength));
}

#[test]
fn refuses_a_wrong_setup() {
    let wrong = |change: fn(&mut Setup)| {
        let mut setup = setup();
        change(&mut setup);
        assert!(Multiplexer::new(&setup).is_err());
    };
    wrong(|setup| setup.programs.clear());
    wrong(|setup| setup.programs[1].number = 1);
    wrong(|setup| setup.programs[0].streams[0].packet_identifier = 0x102);
    wrong(|setup| setup.programs[0].streams[0].packet_identifier = 0x11);
    wrong(|setup| setup.programs[0].streams[0].language = Some("english".into()));
    wrong(|setup| setup.bits_per_second = 100_000);
}

/// Pictures that wait on a video stream have a limit in bytes, not only in number: the ninth picture of 8 mebibytes is
/// refused, and a small one too while the eight wait.
#[test]
fn waiting_pictures_have_a_limit_in_bytes() {
    let mut multiplexer = Multiplexer::new(&setup()).unwrap();
    multiplexer.add_video(1, 0x110, 0x1b).unwrap();
    let picture = vec![0u8; 8 * 1024 * 1024 - 64];
    for number in 0..8u64 {
        assert_eq!(multiplexer.push_video(0x110, 90_000 + number * 3600, 90_000 + number * 3600, &picture), Ok(()), "picture {number}");
    }
    assert_eq!(multiplexer.push_video(0x110, 200_000, 200_000, &picture), Err(PushError::Full));
    assert_eq!(multiplexer.push_video(0x110, 200_000, 200_000, &[0u8; 1024]), Err(PushError::Full));
}
