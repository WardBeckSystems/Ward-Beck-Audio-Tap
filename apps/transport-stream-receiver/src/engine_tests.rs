// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The engine with no socket and no decoder: ST 302 audio from the library's multiplexer.

use super::*;
use wbs_transport_stream::{Multiplexer, ProgramSetup, Setup, StreamSetup, UncompressedAudio};

#[derive(Default)]
struct Kept {
    positions: BTreeMap<u16, Vec<(u64, usize)>>,
    closed: Vec<u16>,
}

impl Sink for Kept {
    fn write(&mut self, packet_identifier: u16, _language: Option<&str>, position: u64, planar: &[Vec<f32>]) {
        self.positions.entry(packet_identifier).or_default().push((position, planar[0].len()));
    }
    fn close(&mut self, packet_identifier: u16) {
        self.closed.push(packet_identifier);
    }
}

/// Half a second of two programmes of ST 302 audio, as datagrams of seven packets.
fn datagrams() -> Vec<Vec<u8>> {
    let program = |number: u16, base: u16| ProgramSetup { number, map_packet_identifier: base, clock_packet_identifier: base + 1, streams: vec![StreamSetup { packet_identifier: base + 2, coding: AudioCoding::Pcm302m, language: None }] };
    let mut multiplexer = Multiplexer::new(&Setup { transport_stream_identifier: 1, bits_per_second: 8_000_000, programs: vec![program(1, 0x100), program(2, 0x200)] }).unwrap();
    let mut packers = [UncompressedAudio::new(2).unwrap(), UncompressedAudio::new(2).unwrap()];
    let (mut bytes, mut block) = (Vec::new(), 0u64);
    while block < 25 {
        if multiplexer.clock() >= block * 1800 {
            for (packer, packet_identifier) in packers.iter_mut().zip([0x102, 0x202]) {
                multiplexer.push(packet_identifier, 27_000 + block * 1800, &packer.pack(&[0.25; 1920]).unwrap()).unwrap();
            }
            block += 1;
        }
        bytes.extend(multiplexer.packet());
    }
    for _ in 0..2000 {
        bytes.extend(multiplexer.packet());
    }
    bytes.chunks(188 * 7).map(<[u8]>::to_vec).collect()
}

fn run(settings: Settings, datagrams: &[Vec<u8>]) -> (Engine, Kept) {
    let (mut engine, mut kept) = (Engine::new(settings), Kept::default());
    for (number, datagram) in datagrams.iter().enumerate() {
        let now = number as f64 * 0.001316;
        engine.media(0, datagram, now);
        engine.step(now, 1_000_000 + (now * RATE as f64) as u64, &mut kept);
    }
    engine.step(100.0, 3_000_000, &mut kept);
    (engine, kept)
}

#[test]
fn streams_are_timed_by_their_presentation_times_and_stay_together() {
    let settings = Settings { real_time_protocol: false, offset_milliseconds: 200, buffer_milliseconds: 10, ..Settings::default() };
    let (engine, kept) = run(settings, &datagrams());
    assert_eq!(kept.positions.len(), 2);
    let first = &kept.positions[&0x102];
    assert_eq!(first[0].0, kept.positions[&0x202][0].0, "one clock for both");
    // 25 blocks of 960 samples, one after the other
    assert_eq!(first.iter().map(|piece| piece.1).sum::<usize>(), 24_000);
    assert!(first.windows(2).all(|pair| pair[0].0 + pair[0].1 as u64 == pair[1].0));
    assert_eq!(engine.slips, 0);
}

#[test]
fn the_programme_and_the_packet_identifiers_are_chosen() {
    let settings = Settings { real_time_protocol: false, program: 2, buffer_milliseconds: 10, ..Settings::default() };
    let (engine, kept) = run(settings, &datagrams());
    assert_eq!(engine.streams.keys().copied().collect::<Vec<_>>(), [0x202]);
    assert_eq!(kept.positions.keys().copied().collect::<Vec<_>>(), [0x202]);
    let settings = Settings { real_time_protocol: false, chosen: Some([0x102].into()), buffer_milliseconds: 10, ..Settings::default() };
    let (mut engine, mut kept) = run(settings, &datagrams());
    assert_eq!(kept.positions.keys().copied().collect::<Vec<_>>(), [0x102]);
    engine.close(&mut kept);
    assert_eq!(kept.closed, [0x102]);
}

#[test]
fn a_break_in_one_stream_is_a_slip_of_that_stream_only() {
    let settings = Settings { real_time_protocol: false, buffer_milliseconds: 10, ..Settings::default() };
    let (mut engine, _) = run(settings, &datagrams());
    let unit = |packet_identifier, time| AccessUnit { packet_identifier, presentation_timestamp: Some(time), decoding_timestamp: None, data: Vec::new() };
    let count = |engine: &Engine| (engine.streams[&0x102].slips, engine.streams[&0x202].slips);
    // the last presentation time of each stream is 27 000 + 24 * 1800 ticks
    assert_eq!(count(&engine), (0, 0));
    engine.unit(unit(0x102, 70_200 + 90_000), 1_100_000);
    assert_eq!(count(&engine), (1, 0), "one second ahead: a break of this stream");
    engine.unit(unit(0x202, 70_200 + 1800), 1_100_000);
    assert_eq!(count(&engine), (1, 0), "the other stream runs on");
}

#[test]
fn audio_that_comes_faster_than_its_time_has_a_limit() {
    let mut stream = Stream { coding: AudioCoding::Pcm302m, language: None, decoder: None, decoder_started: None, last_time: None, next_position: Some(0), queue: VecDeque::new(), channels: 0, meters: Meters::new(0), error: String::new(), slips: 0 };
    for _ in 0..200 {
        queue(&mut stream, 2, &[0.0; 960 * 20]);
        assert!(stream.queue.len() <= MOST_PIECES);
    }
    assert_eq!((stream.slips, stream.next_position), (1, None));
}

#[test]
fn a_stream_whose_times_jump_starts_one_decoder_each_second() {
    let mut engine = Engine::new(Settings::default());
    engine.streams.insert(0x102, Stream { coding: AudioCoding::Mpeg, language: None, decoder: None, decoder_started: None, last_time: None, next_position: None, queue: VecDeque::new(), channels: 0, meters: Meters::new(0), error: String::new(), slips: 0 });
    // each time is two seconds after the last one, and a unit comes each 20 milliseconds, for two seconds
    let mut starts = std::collections::BTreeSet::new();
    for number in 0..100u64 {
        engine.unit(AccessUnit { packet_identifier: 0x102, presentation_timestamp: Some(number * 180_000), decoding_timestamp: None, data: Vec::new() }, 1_000_000 + number * 960);
        starts.extend(engine.streams[&0x102].decoder_started);
    }
    assert!(engine.streams[&0x102].slips >= 99, "each break is counted");
    assert_eq!(starts.len(), 2, "one start each second");
}
