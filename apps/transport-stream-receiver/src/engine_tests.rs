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
pub(crate) fn datagrams() -> Vec<Vec<u8>> {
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

/// Three splice cues in the stream: one short, one over several packets, one damaged. The first two are listed with their
/// time; all of them leave on the video output, byte for byte.
#[test]
fn splice_cues_are_listed_with_their_time_and_pass_to_the_video_output() {
    use wbs_scte35::{SpliceCommand, SpliceDescriptor, SpliceInformationSection, CUE_IDENTIFIER};
    let section = |seconds: u64, descriptors| SpliceInformationSection::new(SpliceCommand::TimeSignal { presentation_time: Some(seconds * 90_000) }, descriptors).encode().unwrap();
    let long = (0..3).map(|_| SpliceDescriptor::Other { tag: 0x80, identifier: CUE_IDENTIFIER + 1, bytes: vec![7; 200] }).collect();
    let stream = StreamSetup { packet_identifier: 0x102, coding: AudioCoding::Pcm302m, language: None };
    let program = ProgramSetup { number: 1, map_packet_identifier: 0x100, clock_packet_identifier: 0x101, streams: vec![stream] };
    let mut multiplexer = Multiplexer::new(&Setup { transport_stream_identifier: 1, bits_per_second: 8_000_000, programs: vec![program] }).unwrap();
    multiplexer.add_cues(1, 0x1f0).unwrap();
    let marked = section(77, Vec::new());
    for (send_time, section) in [(90_000, section(6, Vec::new())), (180_000, section(7, long)), (225_000, marked.clone())] {
        multiplexer.push_cue(0x1f0, send_time, &section).unwrap();
    }
    let mut bytes = Vec::new();
    while multiplexer.clock() < 3 * 90_000 {
        let mut packet = multiplexer.packet();
        // the damage: one bit of the checksum of the third cue
        if packet[1..3] == [0x41, 0xf0] && packet[5..5 + marked.len()] == marked[..] {
            packet[5 + marked.len() - 1] ^= 1;
        }
        bytes.extend(packet);
    }
    let datagrams: Vec<Vec<u8>> = bytes.chunks_exact(188 * 7).map(<[u8]>::to_vec).collect();
    let run = |program: u16| {
        let settings = Settings { real_time_protocol: false, buffer_milliseconds: 10, program, ..Settings::default() };
        let (mut engine, mut kept, mut sent_on) = (Engine::new(settings), Kept::default(), Vec::new());
        for (number, datagram) in datagrams.iter().enumerate() {
            let now = number as f64 * 0.001316;
            engine.media(0, datagram, now);
            sent_on.extend(engine.step(now, 0, &mut kept));
        }
        sent_on.extend(engine.step(100.0, 0, &mut kept));
        (engine, sent_on)
    };
    let (mut engine, sent_on) = run(1);
    assert_eq!(sent_on, datagrams);
    let reply = engine.cues.json();
    assert_eq!((reply["cues"].as_u64(), reply["damaged"].as_u64(), engine.demultiplexer.counters().damaged_cues), (Some(2), Some(1), 1));
    let waits: Vec<f64> = reply["recent"].as_array().unwrap().iter().rev().map(|cue| cue["seconds_to_splice"].as_f64().unwrap()).collect();
    // the last clock reference is at most 30 milliseconds old
    for (wait, wanted) in waits.iter().zip([5.0, 5.0, 74.5]) {
        assert!((0.0..0.035).contains(&(wait - wanted)), "{waits:?}");
    }
    assert_eq!(engine.cues.take_lines().len(), 3);
    let (engine, _) = run(2);
    assert_eq!(engine.cues.json()["cues"], 0, "another programme is asked for");
}

#[test]
fn audio_that_comes_faster_than_its_time_has_a_limit() {
    let mut stream = Stream { coding: AudioCoding::Pcm302m, language: None, decoder: None, decoder_started: None, last_time: None, next_position: Some(0), queue: VecDeque::new(), channels: 0, meters: Meters::new(0), error: String::new(), slips: 0, lost_frames: 0 };
    for _ in 0..200 {
        queue(&mut stream, 2, &[0.0; 960 * 20]);
        assert!(stream.queue.len() <= MOST_PIECES);
    }
    assert_eq!((stream.slips, stream.next_position), (1, None));
}

#[test]
fn a_stream_whose_times_jump_starts_one_decoder_each_second() {
    let mut engine = Engine::new(Settings::default());
    engine.streams.insert(0x102, Stream { coding: AudioCoding::Mpeg, language: None, decoder: None, decoder_started: None, last_time: None, next_position: None, queue: VecDeque::new(), channels: 0, meters: Meters::new(0), error: String::new(), slips: 0, lost_frames: 0 });
    // each time is two seconds after the last one, and a unit comes each 20 milliseconds, for two seconds
    let mut starts = std::collections::BTreeSet::new();
    for number in 0..100u64 {
        engine.unit(AccessUnit { packet_identifier: 0x102, presentation_timestamp: Some(number * 180_000), decoding_timestamp: None, data: Vec::new() }, 1_000_000 + number * 960);
        starts.extend(engine.streams[&0x102].decoder_started);
    }
    assert!(engine.streams[&0x102].slips >= 99, "each break is counted");
    assert_eq!(starts.len(), 2, "one start each second");
}

/// Lost sound is counted and shown, and what comes after it keeps its own time.
#[test]
fn lost_decoded_sound_leaves_its_time_empty() {
    let mut stream = Stream { coding: AudioCoding::Mpeg, language: None, decoder: None, decoder_started: None, last_time: None, next_position: Some(1000), queue: VecDeque::new(), channels: 0, meters: Meters::new(0), error: String::new(), slips: 0, lost_frames: 0 };
    skip_lost(&mut stream, 0);
    assert_eq!((stream.slips, stream.error.as_str()), (0, ""));
    skip_lost(&mut stream, 480);
    queue(&mut stream, 1, &[0.5; 10]);
    assert_eq!((stream.queue[0].0, stream.slips, stream.lost_frames), (1480, 1, 480));
    assert!(stream.error.starts_with("480 samples lost"), "{}", stream.error);
}
