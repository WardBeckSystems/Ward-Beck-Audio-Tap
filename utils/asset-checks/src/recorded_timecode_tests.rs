// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Made-up takes with a timecode track, through a real store: a jump is rejected, and what is in step goes in.

use super::*;
use crate::tests::{chunk, Place};
use crate::Limits;
use wbs_generators::ltc::{Ltc, Rate, RATES};
use wbs_ingest::State;

const SAMPLE_RATE: u64 = 48_000;

fn rate(key: &str) -> Rate {
    *RATES.iter().find(|rate| rate.key == key).unwrap()
}

/// Gives the sample of a time of day.
fn at(hours: u64, minutes: u64, seconds: u64) -> u64 {
    ((hours * 60 + minutes) * 60 + seconds) * SAMPLE_RATE
}

/// Gives `seconds` of timecode that starts at the sample `start` of the day.
fn timecode(rate: Rate, start: u64, seconds: u64) -> Vec<f64> {
    let mut samples = vec![0.0; (seconds * SAMPLE_RATE) as usize];
    Ltc::new(rate, SAMPLE_RATE as u32).fill(start, &mut samples);
    samples
}

/// Gives a take of two channels of 16 bits: silence on the first, `code` on the second, which the iXML chunk names `name`.
fn take(code: &[f64], name: &str) -> Vec<u8> {
    let audio: Vec<u8> = code.iter().flat_map(|sample| [[0, 0], ((sample * 32_767.0) as i16).to_le_bytes()].concat()).collect();
    let format = [&1u16.to_le_bytes()[..], &2u16.to_le_bytes(), &(SAMPLE_RATE as u32).to_le_bytes(), &(SAMPLE_RATE as u32 * 4).to_le_bytes(), &4u16.to_le_bytes(), &16u16.to_le_bytes()].concat();
    let tracks = format!("<BWFXML><TRACK_LIST><TRACK_COUNT>2</TRACK_COUNT><TRACK><INTERLEAVE_INDEX>1</INTERLEAVE_INDEX><NAME>Boom</NAME></TRACK>\
<TRACK><INTERLEAVE_INDEX>2</INTERLEAVE_INDEX><NAME>{name}</NAME></TRACK></TRACK_LIST></BWFXML>");
    let content = [b"WAVE".to_vec(), chunk(b"fmt ", &format), chunk(b"data", &audio), chunk(b"iXML", tracks.as_bytes())].concat();
    [b"RIFF".as_slice(), &(content.len() as u32).to_le_bytes(), &content].concat()
}

fn import(bytes: &[u8], limits: Limits) -> wbs_ingest::Record {
    let place = Place::new();
    place.import(&place.store(), bytes, limits)
}

/// The "Done when" of the issue for this fault: a made-up take whose recorded timecode jumps ten seconds is rejected.
#[test]
fn a_jump_in_the_recorded_timecode_sends_the_take_to_the_quarantine() {
    let code = [timecode(rate("25"), at(1, 0, 0), 2), timecode(rate("25"), at(1, 0, 10), 2)].concat();
    let record = import(&take(&code, "LTC"), Limits::default());
    assert_eq!((record.state, record.reasons.len()), (State::Quarantined, 1), "{:?}", record.reasons);
    assert!(record.reasons[0].starts_with("the timecode recorded on channel 2 jumps: from 01:00:0") && record.reasons[0].contains("to 01:00:1"), "{:?}", record.reasons);
    // A station that does not want the check has the take.
    let record = import(&take(&code, "LTC"), Limits { reads_recorded_timecode: false, ..Limits::default() });
    assert_eq!((record.state, record.warnings.len()), (State::Imported, 0));
    // A track with another name is not read.
    assert_eq!(import(&take(&code, "Lavalier"), Limits::default()).state, State::Imported);
}

#[test]
fn a_timecode_that_is_in_step_goes_in() {
    let takes = [
        ("25 frames", timecode(rate("25"), at(1, 0, 0), 4)),
        ("over midnight", timecode(rate("25"), at(23, 59, 58), 4)),
        ("labels that are dropped at the start of a minute", timecode(rate("29df"), at(0, 0, 58), 4)),
        ("no labels are dropped at a tenth minute", timecode(rate("29df"), at(0, 9, 58), 4)),
        ("pairs of frames in one label", timecode(rate("60"), at(10, 0, 0), 3)),
        ("24 frames", timecode(rate("24"), at(0, 59, 58), 4)),
    ];
    for (what, code) in takes {
        let record = import(&take(&code, "Timecode"), Limits::default());
        assert_eq!((record.state, &record.reasons, &record.warnings), (State::Imported, &vec![], &vec![]), "{what}");
    }
}

#[test]
fn what_cannot_be_read_only_warns() {
    // One second of the timecode is gone, and it goes on at the right time after it.
    let mut code = timecode(rate("25"), at(1, 0, 0), 4);
    code[2 * SAMPLE_RATE as usize..3 * SAMPLE_RATE as usize].fill(0.0);
    let record = import(&take(&code, "TC"), Limits::default());
    assert_eq!((record.state, record.warnings.len()), (State::Imported, 1), "{:?} {:?}", record.reasons, record.warnings);
    assert!(record.warnings[0].contains("could not be read, and goes on in step after it"), "{:?}", record.warnings);
    // A track that is named as timecode and is silent.
    let record = import(&take(&vec![0.0; SAMPLE_RATE as usize], "SMPTE time code"), Limits::default());
    assert_eq!((record.state, &record.warnings), (State::Imported, &vec!["channel 2 is named as timecode, and no timecode could be read from it".to_string()]));
}

#[test]
fn the_names_of_a_timecode_track() {
    for name in ["LTC", "ltc", "TC", "Timecode", "time code", "SMPTE", "TC 25", "Ltc-A", "LTC (generator)"] {
        assert!(names_timecode(name), "{name}");
    }
    for name in ["Boom", "ATC", "Tchaikovsky", "Stereo mix L", ""] {
        assert!(!names_timecode(name), "{name}");
    }
}

#[test]
fn the_number_of_a_label_with_dropped_labels() {
    let labels = Labels { nominal: 30, drops: true, frame_samples: 1601.6 };
    let label = |hours, minutes, seconds, frames| Tc { hours, minutes, seconds, frames };
    assert_eq!(labels.number(label(0, 1, 0, 2)) - labels.number(label(0, 0, 59, 29)), 1, "two labels are left out");
    assert_eq!(labels.number(label(0, 10, 0, 0)) - labels.number(label(0, 9, 59, 29)), 1, "none at a tenth minute");
    assert_eq!(labels.day(), 2_589_408, "the frames of a day at 29.97");
    assert_eq!(Labels { nominal: 25, drops: false, frame_samples: 1920.0 }.day(), 2_160_000);
}

/// One word that the reader got wrong is no jump when the words around it are in step.
#[test]
fn one_word_that_was_read_wrong_is_no_jump() {
    let mut decoder = Decoder::new(SAMPLE_RATE as u32);
    let narrow: Vec<f32> = timecode(rate("25"), at(1, 0, 0), 2).iter().map(|sample| *sample as f32).collect();
    let mut words = decoder.push(&narrow);
    assert!(words.len() > 40, "{}", words.len());
    words[20].tc.hours = 7;
    let labels = Labels::of(&words, SAMPLE_RATE as f64).unwrap();
    assert_eq!((labels.nominal, labels.drops), (25, false));
    let found = compare(&words, &labels);
    assert_eq!((found.jumps.len(), found.gaps.len(), found.misread), (0, 0, 1), "{:?}", found.jumps);
}
