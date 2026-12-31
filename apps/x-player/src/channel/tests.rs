// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of one output (channel.rs), frame by frame, with clips whose pictures and samples carry their numbers.

use super::*;
use crate::timeline::format_named;
use wbs_fault_detectors::matched::Levels;

const START: u64 = 40_000_000_000;

/// A clip of `frames` frames at 25 a second: the first byte of each picture is `mark` plus its offset, and each left
/// sample is its own number plus `mark` times 100000.
fn clip(name: &str, mark: u8, frames: u64) -> Clip {
    let pictures = (0..frames).map(|offset| Picture::new(vec![mark + offset as u8])).collect();
    let sound = (0..frames * 1920).flat_map(|sample| [(u64::from(mark) * 100_000 + sample) as f32, 0.0]).collect();
    Clip::in_memory(name, pictures, sound)
}

fn channel() -> Channel {
    let mut channel = Channel::new(format_named("640x360p25").expect("format"));
    channel.match_loudness = false;
    channel
}

/// The first picture byte and the first left sample of a frame.
fn marks(frame: &Frame) -> (u8, f32) {
    (frame.picture[0], frame.sound[0])
}

#[test]
fn a_take_starts_picture_and_sound_on_one_frame() {
    let mut channel = channel();
    channel.cued = Some(clip("a", 10, 3));
    assert!(channel.tick(START).sound.iter().all(|sample| *sample == 0.0), "a cued clip is silent");
    channel.take = true;
    let first = channel.tick(START + 1);
    assert_eq!((first.event, marks(&first), first.sound.len()), (Some(Event::Started), (10, 1_000_000.0), 3840));
    assert_eq!(marks(&channel.tick(START + 2)), (11, 1_001_920.0));
}

#[test]
fn the_end_without_a_follower_is_black_and_silent() {
    let mut channel = channel();
    channel.cued = Some(clip("a", 10, 2));
    channel.take = true;
    channel.tick(START);
    channel.tick(START + 1);
    let after = channel.tick(START + 2);
    assert_eq!(after.event, Some(Event::Finished));
    assert!(!channel.on_air() && after.sound.iter().all(|sample| *sample == 0.0));
}

#[test]
fn a_follower_starts_on_the_frame_after_the_last_one() {
    let mut channel = channel();
    channel.cued = Some(clip("a", 10, 2));
    channel.take = true;
    channel.follow_on = true;
    channel.tick(START);
    channel.cued = Some(clip("b", 20, 2));
    let last = channel.tick(START + 1);
    assert_eq!(marks(&last), (11, 1_001_920.0));
    assert_eq!(*last.sound.last().expect("sample"), 0.0);
    assert_eq!(last.sound[last.sound.len() - 2], 1_003_839.0, "the last sample of the first clip");
    let next = channel.tick(START + 2);
    assert_eq!((next.event, marks(&next)), (Some(Event::Started), (20, 2_000_000.0)));
}

#[test]
fn a_loop_in_memory_has_no_gap() {
    let mut channel = channel();
    channel.cued = Some(clip("a", 10, 3));
    channel.take = true;
    channel.looping = true;
    let shown: Vec<(u8, f32)> = (0..7).map(|step| marks(&channel.tick(START + step))).collect();
    let pictures: Vec<u8> = shown.iter().map(|mark| mark.0).collect();
    assert_eq!(pictures, [10, 11, 12, 10, 11, 12, 10]);
    assert_eq!((shown[3].1, shown[4].1), (1_000_000.0, 1_001_920.0));
}

#[test]
fn skipped_frames_keep_picture_and_sound_together() {
    let mut channel = channel();
    channel.cued = Some(clip("a", 10, 10));
    channel.take = true;
    channel.tick(START);
    assert_eq!(marks(&channel.tick(START + 4)), (14, 1_007_680.0));
}

#[test]
fn match_sets_the_gain_at_the_take() {
    let mut channel = channel();
    let mut loud = clip("a", 0, 2);
    loud.sound = std::sync::Arc::new(vec![0.5; 7680]);
    loud.levels = Ok(Levels { loudness: -3.0, true_peak: 0.0 });
    channel.match_loudness = true;
    channel.cued = Some(loud);
    channel.take = true;
    assert!((channel.tick(START).sound[0] - 0.05).abs() < 1e-6);
    channel.match_loudness = false;
    assert!((channel.tick(START + 1).sound[0] - 0.05).abs() < 1e-6, "a sound that plays keeps its level");
    assert_eq!(channel.gain_on_air(), Some(-20.0));
}

#[test]
fn a_clip_that_is_not_measured_plays_as_it_is() {
    let mut channel = channel();
    let mut short = clip("a", 0, 2);
    short.sound = std::sync::Arc::new(vec![0.5; 7680]);
    assert!(short.matched().is_err());
    channel.match_loudness = true;
    channel.cued = Some(short);
    channel.take = true;
    assert_eq!((channel.tick(START).sound[0], channel.gain_on_air()), (0.5, None));
}
