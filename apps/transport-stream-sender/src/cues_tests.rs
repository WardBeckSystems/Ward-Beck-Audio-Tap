// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Splice cues through the engine: passed with their picture, held, dropped and inserted. No socket and no flow.

use serde_json::json;
use wbs_scte35::{SpliceCommand, SpliceDescriptor, CUE_IDENTIFIER};
use wbs_transport_stream::{AccessUnit, Demultiplexer, ElementaryStream, Monitor, ProgramSetup, Setup, StreamSetup, AudioCoding};

use super::*;
use crate::engine::{ticks, Engine, VIDEO_PACKET_IDENTIFIER};
use crate::settings::Settings;

/// What the tables of the outside encoder say: programme 4 with a picture and cues, programme 5 with cues alone.
fn encoder_programs() -> Vec<Program> {
    let stream = |packet_identifier, stream_type, cues| ElementaryStream { packet_identifier, stream_type, audio: None, language: None, cues };
    let program = |number, streams| Program { number, map_packet_identifier: 0x20 + number, clock_packet_identifier: Some(0x40), cue_registration: true, streams };
    vec![program(4, vec![stream(0x41, 0x1b, false), stream(0x42, 0x86, true)]), program(5, vec![stream(0x52, 0x86, true)])]
}

/// A time_signal at `splice_time`, made by a sender that already adjusts its times by one second.
fn cue(splice_time: u64, stream_time: u64, extra: usize) -> Cue {
    let descriptors = (0..extra).map(|_| SpliceDescriptor::Other { tag: 0x80, identifier: CUE_IDENTIFIER + 1, bytes: vec![3; 200] }).collect();
    let mut section = SpliceInformationSection::new(SpliceCommand::TimeSignal { presentation_time: Some(splice_time.wrapping_sub(90_000) & TIME_MASK) }, descriptors);
    section.time_adjustment = 90_000;
    let bytes = section.encode().unwrap();
    Cue { packet_identifier: 0x42, programs: vec![4], stream_time: Some(stream_time & TIME_MASK), section: bytes, contents: Ok(section) }
}

/// An output with one ST 302 stream of silence, a receiver and a monitor behind it.
struct Bench {
    engine: Engine,
    demultiplexer: Demultiplexer,
    monitor: Monitor,
    units: Vec<AccessUnit>,
    cues: Vec<Cue>,
    fed: u64,
}

impl Bench {
    fn new(change: serde_json::Value) -> Self {
        let mut settings = Settings::default();
        let body = json!({"address": "127.0.0.1:5000", "enabled": true, "video_input": "127.0.0.1:5001", "delay_milliseconds": 500, "streams": [{"flow": "a", "coding": "302m"}]});
        settings.apply(body.as_object().unwrap()).unwrap();
        settings.apply(change.as_object().unwrap()).unwrap();
        let mut demultiplexer = Demultiplexer::new();
        demultiplexer.collect_cues();
        demultiplexer.collect_video();
        Self { engine: Engine::new(&settings).unwrap(), demultiplexer, monitor: Monitor::default(), units: Vec::new(), cues: Vec::new(), fed: 0 }
    }

    /// Runs the output for one picture (40 milliseconds).
    fn step(&mut self) {
        self.engine.feed(0, &[vec![0.0; 1920], vec![0.0; 1920]]);
        self.fed += 1920;
        while self.engine.multiplexer.clock() < ticks(self.fed) {
            let seconds = self.engine.multiplexer.clock() as f64 / 90_000.0;
            let packet = self.engine.multiplexer.packet();
            self.units.extend(self.demultiplexer.push(&packet));
            self.cues.extend(self.demultiplexer.take_cues());
            self.monitor.observe(&packet, &self.demultiplexer.programs(), seconds);
        }
    }

    /// A picture of the encoder, decoded at `time` and presented 40 milliseconds later. Its data is its own presentation time.
    fn picture(&mut self, time: u64) {
        let presentation = (time + 3600) & TIME_MASK;
        self.engine.video(&AccessUnit { packet_identifier: 0x41, presentation_timestamp: Some(presentation), decoding_timestamp: Some(time & TIME_MASK), data: presentation.to_be_bytes().to_vec() });
    }

    fn cue(&mut self, cue: Cue) {
        self.engine.pass_cues(vec![cue], &encoder_programs());
    }

    /// The new presentation time of the picture whose own one was `own`.
    fn new_time(&self, own: u64) -> u64 {
        let own = own & TIME_MASK;
        self.units.iter().find(|unit| unit.packet_identifier == VIDEO_PACKET_IDENTIFIER && unit.data == own.to_be_bytes()).and_then(|unit| unit.presentation_timestamp).expect("the picture came out")
    }

    fn check_stream(&self) {
        let counters = self.demultiplexer.counters();
        assert_eq!((counters.continuity_errors, counters.checksum_errors, counters.damaged_cues), (0, 0, 0));
        assert_eq!((self.monitor.counters().program_map_errors, self.monitor.counters().clock_errors, self.engine.refused_units), (0, 0, 0));
    }
}

/// The clock of the encoder starts 3 seconds before its wrap; the splice is 5 seconds after the cue, past the wrap. The
/// cue must name the same picture after the output as before it, and keep its warning time.
#[test]
fn a_cue_names_the_same_picture_after_the_wrap_of_the_encoder() {
    for offset in [0i64, -300, 700] {
        let mut bench = Bench::new(json!({"video_offset_milliseconds": offset}));
        let start = TIME_MASK + 1 - 3 * 90_000;
        // decoded 200 milliseconds after its arrival
        let arrival = |number: u64| start + number * 3600;
        let splice_time = arrival(25 + 125) + 18_000 + 3600;
        for number in 0..220 {
            bench.picture(arrival(number) + 18_000);
            if number == 25 {
                bench.cue(cue(splice_time, arrival(number), 0));
            }
            if number == 100 {
                bench.cue(cue(splice_time, arrival(number), 4)); // again, after the wrap and over several packets
            }
            bench.step();
        }
        bench.check_stream();
        assert_eq!(bench.cues.len(), 2, "{}", bench.engine.cues.json());
        for (passed, wait) in bench.cues.iter().zip([5.24, 2.24]) {
            let contents = passed.contents.as_ref().unwrap();
            assert_eq!(contents.splice_time(), Some(bench.new_time(splice_time)), "offset {offset}");
            // the clock reference that a receiver has is at most 30 milliseconds old
            let kept = passed.ticks_to_splice().unwrap() as f64 / 90_000.0;
            assert!((wait - 0.001..wait + 0.035).contains(&kept), "offset {offset}: {kept} s");
        }
        // the wrap gives no jump in the pictures
        let times: Vec<u64> = bench.units.iter().filter(|unit| unit.packet_identifier == VIDEO_PACKET_IDENTIFIER).filter_map(|unit| unit.presentation_timestamp).collect();
        assert!(times.windows(2).all(|pair| pair[1] - pair[0] == 3600), "offset {offset}");
        assert_eq!(bench.engine.cues.json()["passed"], 2);
    }
}

/// The encoder starts again with a different clock. A cue that comes before its first new picture waits for that picture.
#[test]
fn a_cue_after_a_jump_of_the_clock_gets_the_new_time() {
    let mut bench = Bench::new(json!({}));
    for number in 0..50 {
        bench.picture(1_000_000 + number * 3600);
        bench.step();
    }
    let new_start = 500_000_000;
    let splice_time = new_start + 60 * 3600 + 3600;
    bench.cue(cue(splice_time, new_start - 9000, 0));
    // a last picture with the old time still comes out of the reader
    bench.picture(1_000_000 + 50 * 3600);
    bench.step();
    assert!(bench.cues.is_empty());
    for number in 0..90 {
        bench.picture(new_start + number * 3600);
        bench.step();
    }
    bench.check_stream();
    assert_eq!(bench.cues[0].contents.as_ref().unwrap().splice_time(), Some(bench.new_time(splice_time)));
}

#[test]
fn a_cue_waits_for_the_first_picture_but_not_for_ever() {
    let mut bench = Bench::new(json!({}));
    bench.cue(cue(900_000, 90_000, 0));
    for _ in 0..25 {
        bench.step();
        bench.engine.pass_cues(Vec::new(), &encoder_programs());
    }
    assert!(bench.cues.is_empty());
    bench.picture(180_000);
    bench.step();
    assert_eq!(bench.cues.len(), 1);
    // no picture at all
    let mut bench = Bench::new(json!({}));
    bench.cue(cue(900_000, 90_000, 0));
    for _ in 0..110 {
        bench.step();
        bench.engine.pass_cues(Vec::new(), &encoder_programs());
    }
    let reply = bench.engine.cues.json();
    assert_eq!((bench.cues.len(), reply["dropped"].as_u64(), reply["passed"].as_u64()), (0, Some(1), Some(0)), "{reply}");
    // the clock of the encoder is always far from its pictures: the cue goes with the times of the pictures
    let mut bench = Bench::new(json!({}));
    for number in 0..120 {
        bench.picture(1_000_000 + number * 3600);
        if number == 5 {
            bench.cue(cue(1_000_000 + 110 * 3600 + 3600, 1_000_000 - 4 * 90_000, 0));
        }
        bench.step();
    }
    assert_eq!(bench.cues[0].contents.as_ref().unwrap().splice_time(), Some(bench.new_time(1_000_000 + 110 * 3600 + 3600)));
}

#[test]
fn damaged_and_foreign_cues_stay_out_and_the_pass_can_be_turned_off() {
    let mut bench = Bench::new(json!({}));
    bench.picture(180_000);
    let mut damaged = cue(900_000, 170_000, 0);
    damaged.section[8] ^= 1;
    damaged.contents = SpliceInformationSection::decode(&damaged.section);
    bench.cue(damaged);
    bench.cue(Cue { programs: vec![5], ..cue(900_000, 170_000, 0) });
    bench.step();
    assert_eq!((bench.cues.len(), bench.engine.cues.json()["dropped"].as_u64()), (0, Some(2)));
    let mut bench = Bench::new(json!({"pass_cues": false}));
    bench.picture(180_000);
    bench.cue(cue(900_000, 170_000, 0));
    for _ in 0..10 {
        bench.step();
    }
    assert!(bench.cues.is_empty() && bench.demultiplexer.programs()[0].streams.iter().all(|stream| !stream.cues));
}

#[test]
fn a_cue_is_inserted_only_on_request() {
    let request = Insertion::read(&json!({"command": "splice_insert", "event_identifier": 7, "direction": "out", "in_milliseconds": 5000, "break_milliseconds": 30000})).unwrap();
    let mut bench = Bench::new(json!({}));
    bench.step();
    assert!(bench.engine.insert_cue(&request).is_err(), "it is not turned on");
    let mut bench = Bench::new(json!({"insert_cues": true}));
    for _ in 0..50 {
        bench.step();
    }
    let program = bench.demultiplexer.programs().remove(0);
    assert!(program.cue_registration && program.streams.iter().any(|stream| stream.cues && stream.packet_identifier == CUE_PACKET_IDENTIFIER));
    assert!(bench.cues.is_empty(), "nothing goes by itself");
    let reply = bench.engine.insert_cue(&request).unwrap();
    let soon = Insertion::read(&json!({"command": "splice_insert", "event_identifier": 8, "direction": "out", "in_milliseconds": 1000})).unwrap();
    assert_eq!((reply["warning"].as_str(), bench.engine.insert_cue(&soon).unwrap()["warning"].as_str().unwrap().is_empty()), (Some(""), false));
    for _ in 0..25 {
        bench.step();
    }
    assert_eq!(bench.cues.len(), 2);
    // two seconds of the run, the delay of half a second, five seconds
    let splice_time = bench.cues[0].contents.as_ref().unwrap().splice_time().unwrap();
    assert!(splice_time.abs_diff(90_000 * 15 / 2) < 200, "{splice_time}");
    assert_eq!(reply["splice_time"], splice_time);
    bench.check_stream();
}

/// The clock of the output passes 2^33 too, after 26.5 hours on the air.
#[test]
fn a_cue_goes_past_the_wrap_of_the_output() {
    let streams = vec![StreamSetup { packet_identifier: 0x101, coding: AudioCoding::Mpeg, language: None }];
    let program = ProgramSetup { number: 1, map_packet_identifier: 0x1000, clock_packet_identifier: 0x100, streams };
    let mut multiplexer = Multiplexer::new(&Setup { transport_stream_identifier: 1, bits_per_second: 170_000, programs: vec![program] }).unwrap();
    while multiplexer.clock() < TIME_MASK - 2 * 90_000 {
        multiplexer.packet();
    }
    let mut pass = CuePass::new(1);
    pass.announce(&mut multiplexer).unwrap();
    let wanted = multiplexer.clock() + 45_000;
    let timing = Timing { shift: Some(wanted.wrapping_sub(700_000) & TIME_MASK), wanted };
    pass.take(cue(700_000 + 5 * 90_000, 700_000 - 45_000, 0), &encoder_programs(), timing, &mut multiplexer);
    let request = Insertion::read(&json!({"command": "splice_insert", "event_identifier": 7, "direction": "out", "in_milliseconds": 5000})).unwrap();
    pass.insert(&request, 45_000, &mut multiplexer).unwrap();
    let mut demultiplexer = Demultiplexer::new();
    demultiplexer.collect_cues();
    for _ in 0..500 {
        demultiplexer.push(&multiplexer.packet());
    }
    let times: Vec<u64> = demultiplexer.take_cues().iter().map(|cue| cue.contents.as_ref().unwrap().splice_time().unwrap()).collect();
    assert_eq!(times, [wanted + 5 * 90_000 - (TIME_MASK + 1); 2]);
}
