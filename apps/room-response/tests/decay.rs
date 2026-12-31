// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The decay times of a room that is known in advance come back from the measurement (issue 346 of the XTM (Ward-Beck XTM
//! console)). The room is made in the time domain, one resonator for each resonance, so it shares no arithmetic with the
//! division of the spectra that is under test.

use wbs_room_response::response::{impulse_response, measure, sweep, Measurement, BANDS, BASS_RANGE, FULL_RANGE, RATE, SLICE_STEP};

/// One resonance: its frequency in hertz, the seconds in which it falls by 60 decibels, and its strength.
type Resonance = (f64, f64, f64);
const ROOM: [Resonance; 4] = [(63.0, 1.2, 0.002), (250.0, 0.8, 0.003), (1000.0, 0.5, 0.004), (4000.0, 0.35, 0.006)];
const DIRECT: f64 = 0.5;
const DELAY: usize = 1200;

/// What a microphone hears of `played` in the room: the direct sound and each resonance, late by `DELAY` samples, with
/// noise of its own about 90 decibels below full scale.
fn hear(played: &[f32], direct: f64, room: &[Resonance], mut seed: u64) -> Vec<f32> {
    let mut heard: Vec<f64> = vec![0.0; DELAY + played.len() + 2 * RATE];
    let input = |position: usize| position.checked_sub(DELAY).and_then(|place| played.get(place)).map_or(0.0, |&sample| f64::from(sample));
    for &(hertz, seconds, strength) in room {
        let angle = std::f64::consts::TAU * hertz / RATE as f64;
        let radius = 10f64.powf(-3.0 / (seconds * RATE as f64));
        let (mut last, mut before) = (0.0, 0.0);
        for (position, sum) in heard.iter_mut().enumerate() {
            let now = strength * angle.sin() * input(position) + 2.0 * radius * angle.cos() * last - radius * radius * before;
            (before, last) = (last, now);
            *sum += now;
        }
    }
    let mut noise = || {
        seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        ((seed >> 40) as f64 / (1u64 << 24) as f64 - 0.5) * 6e-5
    };
    heard.iter().enumerate().map(|(position, sum)| (direct * input(position) + sum + noise()) as f32).collect()
}

/// The slope of the points by least squares.
fn slope(points: &[(f64, f64)]) -> f64 {
    let count = points.len() as f64;
    let (middle_time, middle_level) = (points.iter().map(|point| point.0).sum::<f64>() / count, points.iter().map(|point| point.1).sum::<f64>() / count);
    let above: f64 = points.iter().map(|(time, level)| (time - middle_time) * (level - middle_level)).sum();
    above / points.iter().map(|(time, _)| (time - middle_time).powi(2)).sum::<f64>()
}

/// The decay time that the slices show at `hertz`: the slope of the band, from the slice after the direct sound to where
/// the noise is near.
fn decay_of_slices(slices: &[Vec<u8>], (lowest, highest): (f64, f64), hertz: f64) -> f64 {
    let band = (BANDS as f64 * (hertz / lowest).ln() / (highest / lowest).ln()) as usize;
    let levels = slices.iter().enumerate().skip(2).map(|(slice, bands)| ((slice * SLICE_STEP) as f64 / RATE as f64, f64::from(bands[band]) / 255.0 * 96.0 - 96.0));
    let points: Vec<(f64, f64)> = levels.take_while(|(_, level)| *level > -75.0).collect();
    assert!(points.len() >= 10, "{hertz} hertz: only {} slices", points.len());
    -60.0 / slope(&points)
}

fn decays(measured: &Measurement) -> Vec<f64> {
    ROOM.iter().map(|&(hertz, _, _)| if hertz < 200.0 { decay_of_slices(&measured.bass, BASS_RANGE, hertz) } else { decay_of_slices(&measured.full, FULL_RANGE, hertz) }).collect()
}

#[test]
fn the_slices_give_back_the_decay_times_of_the_room() {
    let played = sweep(5.0, -30.0);
    let measured = measure(&played, &hear(&played, DIRECT, &ROOM, 1)).unwrap();
    assert!((measured.delay_seconds - DELAY as f64 / RATE as f64).abs() < 1e-4, "{}", measured.delay_seconds);
    let found = decays(&measured);
    for (&(hertz, seconds, _), found) in ROOM.iter().zip(&found) {
        println!("{hertz} hertz: {seconds} seconds, found {found:.3}");
        assert!((found / seconds - 1.0).abs() < 0.05, "{hertz} hertz: {seconds} seconds, found {found}");
    }
}

/// Why: "two runs look the same" (the issue). The same recording gives the same bytes; another run, with other noise, the
/// same decay times.
#[test]
fn a_repeat_gives_the_same_result() {
    let played = sweep(5.0, -30.0);
    let first = measure(&played, &hear(&played, DIRECT, &ROOM, 1)).unwrap();
    assert_eq!(first, measure(&played, &hear(&played, DIRECT, &ROOM, 1)).unwrap());
    let second = measure(&played, &hear(&played, DIRECT, &ROOM, 77)).unwrap();
    assert_eq!(first.delay_seconds, second.delay_seconds);
    for (one, other) in decays(&first).iter().zip(decays(&second)) {
        println!("{one:.3} and {other:.3} seconds");
        assert!((one / other - 1.0).abs() < 0.01, "{one} and {other}");
    }
    // a byte is 0.38 decibels: within 1 decibel everywhere that stands above -60 decibels
    for (one, other) in first.full.iter().flatten().zip(second.full.iter().flatten()) {
        assert!(*one.max(other) < 96 || one.abs_diff(*other) <= 3, "{one} and {other}");
    }
}

/// The impulse response itself, by the backward integration of M. R. Schroeder (1965): one resonance, no direct sound.
#[test]
fn the_impulse_response_of_one_resonance_falls_in_its_time() {
    for seconds in [0.3, 0.8] {
        let played = sweep(3.0, -30.0);
        let response = impulse_response(&played, &hear(&played, 0.0, &[(500.0, seconds, 0.01)], 5));
        let mut left = 0.0;
        let mut energy: Vec<f64> = response[DELAY..DELAY + RATE].iter().rev().map(|&sample| { left += f64::from(sample).powi(2); left }).collect();
        energy.reverse();
        let levels = energy.iter().enumerate().map(|(position, value)| (position as f64 / RATE as f64, 10.0 * (value / energy[0]).log10()));
        let points: Vec<(f64, f64)> = levels.skip_while(|(_, level)| *level > -5.0).take_while(|(_, level)| *level > -25.0).collect();
        let found = -60.0 / slope(&points);
        println!("{seconds} seconds, found {found:.3}");
        assert!((found / seconds - 1.0).abs() < 0.03, "{seconds} seconds, found {found}");
    }
}
