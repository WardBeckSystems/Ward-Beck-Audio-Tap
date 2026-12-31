// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! How good the search by likeness is, on made-up sounds of twelve kinds. The numbers for the owner:
//!
//! ```sh
//! cargo test --release -p wbs-music-analysis -- --ignored --nocapture the_trial
//! ```

use super::*;
use crate::test_sounds::{noise, speech_like, Folder, Random, Song};
use std::f64::consts::TAU;

const RATE: u32 = 48_000;
const KINDS: [&str; 12] = ["footsteps", "rain", "wind", "bell", "engine", "bird", "siren", "speech", "music", "hum", "clicks", "door"];

/// A low pass filter of one pole.
fn low_pass(sound: &mut [f32], corner: f64) {
    let (share, mut state) = ((1.0 - (-TAU * corner / f64::from(RATE)).exp()) as f32, 0.0);
    for sample in sound {
        state += share * (*sample - state);
        *sample = state;
    }
}

/// Makes a sound from what it is at each second.
fn from_time(seconds: f64, mut at: impl FnMut(f64) -> f64) -> Vec<f32> {
    (0..(seconds * f64::from(RATE)) as usize).map(|sample| at(sample as f64 / f64::from(RATE)) as f32).collect()
}

/// Puts a decaying burst of filtered noise at each of the times that `next_gap` gives.
fn bursts(random: &mut Random, seconds: f64, fall: f64, corner: f64, mut next_gap: impl FnMut(&mut Random) -> f64) -> Vec<f32> {
    let (mut start, mut next) = (0.0, 0.1);
    let mut sound = from_time(seconds, |time| {
        if time >= next {
            start = next;
            next += next_gap(random);
        }
        if start > 0.0 { random.between(-1.0, 1.0) * (-(time - start) / fall).exp() } else { 0.0 }
    });
    low_pass(&mut sound, corner);
    sound
}

/// Gives one sound of a kind. Each has its own pitch, speed, colour and length.
fn sound_of(kind: usize, seed: u64) -> Vec<f32> {
    let mut random = Random::new(seed * 100 + kind as u64);
    let random = &mut random;
    let seconds = random.between(3.0, 12.0);
    let (pitch, speed) = (random.between(0.7, 1.4), random.between(0.75, 1.35));
    match KINDS[kind] {
        "footsteps" => bursts(random, seconds, 0.04, 900.0 * pitch, |random| 0.55 / speed * random.between(0.9, 1.1)),
        "rain" => {
            let mut sound = noise(seed, RATE, seconds);
            low_pass(&mut sound, 9_000.0 * pitch);
            let drops = bursts(random, seconds, 0.003, 9_000.0, |random| 0.03 * random.between(0.2, 2.0));
            sound.iter().zip(drops).map(|(steady, drop)| 0.5 * steady + 0.3 * drop).collect()
        }
        "wind" => {
            let mut sound = noise(seed, RATE, seconds);
            low_pass(&mut sound, 300.0 * pitch);
            low_pass(&mut sound, 500.0 * pitch);
            sound.iter().enumerate().map(|(sample, value)| value * (0.6 + 0.4 * (TAU * 0.25 * speed * sample as f64 / f64::from(RATE)).sin()) as f32).collect()
        }
        "bell" => from_time(seconds, |time| [1.0, 2.0, 2.4, 3.0, 4.5, 5.3].iter().map(|partial| (TAU * 420.0 * pitch * partial * time).sin() * (-time * partial / (3.0 * speed)).exp()).sum::<f64>() * 0.15),
        "engine" => from_time(seconds, |time| (1..=20).map(|overtone| (TAU * 45.0 * pitch * f64::from(overtone) * time).sin() / f64::from(overtone).sqrt()).sum::<f64>() * 0.08 + random.between(-0.02, 0.02)),
        "bird" => from_time(seconds, |time| {
            let call = (time * 3.0 * speed).fract();
            if call < 0.4 { (TAU * 3_500.0 * pitch * call / (3.0 * speed) * (1.0 + call)).sin() * (std::f64::consts::PI * call / 0.4).sin() * 0.4 } else { 0.0 }
        }),
        "siren" => {
            let mut phase = 0.0;
            from_time(seconds, |time| {
                phase += (900.0 * pitch + 350.0 * (TAU * 0.4 * speed * time).sin()) / f64::from(RATE);
                (1..=5).map(|overtone| (TAU * phase * f64::from(overtone)).sin() / f64::from(overtone)).sum::<f64>() * 0.2
            })
        }
        "speech" => speech_like(seed, RATE, seconds),
        "music" => Song { beats_per_minute: 115.0 * speed, tonic: seed as usize % 12, is_minor: seed.is_multiple_of(2), chords: seed as usize % 3, seed, ..Song::default() }.play(RATE, seconds),
        "hum" => from_time(seconds, |time| [1.0, 2.0, 3.0, 5.0].iter().map(|overtone| (TAU * 60.0 * overtone * time).sin() / overtone / pitch).sum::<f64>() * 0.2),
        "clicks" => bursts(random, seconds, 0.001, 15_000.0, |_| 0.25 / speed),
        _ => bursts(random, seconds, 0.12, 400.0 * pitch, |random| 2.5 * random.between(0.7, 1.3)),
    }
}

/// What another recording of the same sound can have.
const COPIES: [&str; 5] = ["at a third of the level", "with a dull microphone (6 kHz)", "with noise 50 dB below full scale", "with all three", "with all three, and only its first 70 %"];

/// Gives another recording of the same sound: `COPIES[number]`.
fn copy_of(sound: &[f32], number: usize, seed: u64) -> Vec<f32> {
    let mut copy: Vec<f32> = sound.iter().map(|sample| if [0, 3, 4].contains(&number) { sample * 0.3 } else { *sample }).collect();
    if [1, 3, 4].contains(&number) {
        low_pass(&mut copy, 6_000.0);
    }
    if [2, 3, 4].contains(&number) {
        let hiss = noise(seed + 900, RATE, sound.len() as f64 / f64::from(RATE) + 1.0);
        // The noise is from -0.3 to 0.3.
        copy.iter_mut().zip(hiss).for_each(|(sample, hiss)| *sample += 0.018 * hiss);
    }
    if number == 4 {
        copy.truncate(sound.len() * 7 / 10);
    }
    copy
}

fn listen(sound: &[f32]) -> Likeness {
    let mut listener = LikenessListener::new(RATE);
    sound.chunks(5_000).for_each(|block| listener.push(block));
    listener.finish(sound.len() as f64 / f64::from(RATE)).unwrap()
}

struct Quality {
    /// How often the first answer is of the same kind.
    first: f64,
    /// The mean average precision: 1 when all sounds of the kind come before all others.
    order: f64,
    /// For each of `COPIES`: how often it finds its own original first, and how often a sound of its kind.
    copies: [(f64, f64); 5],
    /// The first answers by kind: `[asked][answered]`.
    answers: Vec<[usize; 12]>,
}

fn measure(for_each_kind: u64) -> Quality {
    let sounds: Vec<(usize, Vec<f32>)> = (0..12).flat_map(|kind| (1..=for_each_kind).map(move |seed| (kind, sound_of(kind, seed)))).collect();
    let numbers: Vec<Likeness> = sounds.iter().map(|(_, sound)| listen(sound)).collect();
    let order_for = |asked: &Likeness, left_out: usize| {
        let mut others: Vec<usize> = (0..numbers.len()).filter(|other| *other != left_out).collect();
        others.sort_by(|one, two| asked.compare(&numbers[*two]).likeness.total_cmp(&asked.compare(&numbers[*one]).likeness));
        others
    };
    let (mut quality, count) = (Quality { first: 0.0, order: 0.0, copies: [(0.0, 0.0); 5], answers: vec![[0; 12]; 12] }, sounds.len() as f64);
    for (place, (kind, sound)) in sounds.iter().enumerate() {
        let order = order_for(&numbers[place], place);
        quality.answers[*kind][sounds[order[0]].0] += 1;
        quality.first += f64::from(sounds[order[0]].0 == *kind) / count;
        let places = order.iter().enumerate().filter(|(_, other)| sounds[**other].0 == *kind).map(|(place, _)| place + 1);
        quality.order += places.enumerate().map(|(found, place)| (found + 1) as f64 / place as f64).sum::<f64>() / (for_each_kind - 1) as f64 / count;
        for (number, copies) in quality.copies.iter_mut().enumerate() {
            let answer = order_for(&listen(&copy_of(sound, number, place as u64)), usize::MAX)[0];
            copies.0 += f64::from(answer == place) / count;
            copies.1 += f64::from(sounds[answer].0 == *kind) / count;
        }
    }
    quality
}

#[test]
fn sounds_of_one_kind_find_each_other() {
    let quality = measure(3);
    assert!(quality.first > 0.7, "{}", quality.first);
}

#[test]
fn the_level_does_not_count_and_the_reason_is_told() {
    let sound = sound_of(3, 1);
    let quiet: Vec<f32> = sound.iter().map(|sample| sample * 0.1).collect();
    assert!(listen(&sound).compare(&listen(&quiet)).likeness > 0.97);
    let comparison = listen(&sound).compare(&listen(&sound_of(1, 1)));
    assert!(comparison.likeness < 0.6 && SIDES.iter().any(|side| side.name == comparison.differ_in), "{comparison:?}");
    assert!(LikenessListener::new(RATE).finish(0.0).is_err());
    let mut silent = LikenessListener::new(RATE);
    silent.push(&[0.0; 48_000]);
    assert!(silent.finish(1.0).is_err());
}

#[test]
fn a_file_is_compared() {
    let folder = Folder::new("likeness");
    let sound = sound_of(5, 2);
    let path = folder.wave("bird.wav", RATE, &sound);
    let (likeness, heard) = likeness_of(&path, 600, &|| false).unwrap();
    assert!(heard.is_whole && likeness.compare(&listen(&sound)).likeness > 0.95);
}

#[test]
#[ignore = "it takes a minute, and prints the numbers of the trial"]
fn the_trial() {
    let for_each_kind = 20;
    let quality = measure(for_each_kind);
    let chance = (for_each_kind - 1) as f64 / (12 * for_each_kind - 1) as f64;
    println!("{} sounds of 12 kinds", 12 * for_each_kind);
    println!("first answer of the same kind: {:.1} % (by chance {:.1} %)", 100.0 * quality.first, 100.0 * chance);
    println!("mean average precision: {:.3} (by chance about {chance:.3})", quality.order);
    for (copy, (original, same_kind)) in COPIES.iter().zip(quality.copies) {
        println!("a copy {copy} finds its original first: {:.1} %, one of its kind: {:.1} %", 100.0 * original, 100.0 * same_kind);
    }
    for (kind, answers) in quality.answers.iter().enumerate() {
        let others: Vec<String> = answers.iter().enumerate().filter(|(other, count)| *other != kind && **count > 0).map(|(other, count)| format!("{} {count}", KINDS[other])).collect();
        println!("  {:9} {:2} of {for_each_kind}; taken for: {}", KINDS[kind], answers[kind], others.join(", "));
    }
    let minute = noise(1, RATE, 60.0);
    let started = std::time::Instant::now();
    let one = listen(&minute);
    println!("one minute of 48 kHz audio: {:.0} ms", started.elapsed().as_secs_f64() * 1_000.0);
    let many = vec![one; 100_000];
    let started = std::time::Instant::now();
    let sum: f32 = many.iter().map(|other| one.compare(other).likeness).sum();
    println!("one question to 100000 recordings: {:.0} ms ({} bytes of numbers each; {sum})", started.elapsed().as_secs_f64() * 1_000.0, COUNT * 4);
}
