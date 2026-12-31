// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The minimum requirements of an EBU (European Broadcasting Union) mode meter, made by formula: Tech 3341 (2023) table 1
//! and Tech 3342 (2023) table 1. Not here: 3341 tests 7 and 8 and 3342 tests 5 and 6, which are recordings.

mod common;

use common::*;
use wbs_audio_profile::{Options, Profile};

const RATES: [u32; 6] = [44_100, 48_000, 88_200, 96_000, 176_400, 192_000];
const SILENCE: f64 = f64::NEG_INFINITY;

fn stereo(rate: u32, parts: &[(f64, f64)]) -> Profile {
    let channel = tones(rate, parts);
    profile_of(&[channel.clone(), channel], rate, None, &Options::default())
}

#[track_caller]
fn near(profile: &Profile, name: &str, expected: f64, tolerance: f64, what: &str) {
    let actual = value(profile, name);
    assert!((actual - expected).abs() <= tolerance, "{what}: {name} is {actual}, not {expected} ±{tolerance}");
}

#[test]
fn tech_3341_tests_1_to_5_at_every_rate() {
    for rate in RATES {
        for level in [-23.0, -33.0] {
            let profile = stereo(rate, &[(20.0, level)]);
            for name in ["integrated_loudness", "maximum_momentary", "maximum_short_term"] {
                near(&profile, name, level, 0.1, &format!("1 and 2 at {rate}"));
            }
        }
        let cases: [&[(f64, f64)]; 3] = [
            &[(10.0, -36.0), (60.0, -23.0), (10.0, -36.0)],
            &[(10.0, -72.0), (10.0, -36.0), (60.0, -23.0), (10.0, -36.0), (10.0, -72.0)],
            &[(20.0, -26.0), (20.1, -20.0), (20.0, -26.0)],
        ];
        for (index, parts) in cases.iter().enumerate() {
            near(&stereo(rate, parts), "integrated_loudness", -23.0, 0.1, &format!("{} at {rate}", index + 3));
        }
    }
}

#[test]
fn tech_3341_test_6_five_channels() {
    let channels: Vec<Vec<f64>> = [-28.0, -28.0, -24.0, -30.0, -30.0].iter().map(|level| tones(48_000, &[(20.0, *level)])).collect();
    near(&profile_of(&channels, 48_000, Some(0x37), &Options::default()), "integrated_loudness", -23.0, 0.1, "6");
    // The same with a loud low-frequency effects channel, which does not count.
    let mut with_effects = channels.clone();
    with_effects.insert(3, tones(48_000, &[(20.0, -6.0)]));
    near(&profile_of(&with_effects, 48_000, Some(0x3F), &Options::default()), "integrated_loudness", -23.0, 0.1, "6 as 5.1");
}

#[test]
fn tech_3341_tests_9_to_14_the_sliding_windows() {
    for rate in [44_100, 48_000, 96_000] {
        near(&stereo(rate, &[(1.34, -20.0), (1.66, -30.0)].repeat(5)), "maximum_short_term", -23.0, 0.1, "9");
        near(&stereo(rate, &[(0.18, -20.0), (0.22, -30.0)].repeat(25)), "maximum_momentary", -23.0, 0.1, "12");
        for index in 0..20 {
            let shift = f64::from(index);
            near(&stereo(rate, &[(shift * 0.15, SILENCE), (3.0, -23.0), (1.0, SILENCE)]), "maximum_short_term", -23.0, 0.1, &format!("10, {index}, {rate}"));
            near(&stereo(rate, &[(shift * 0.02, SILENCE), (0.4, -23.0), (1.0, SILENCE)]), "maximum_momentary", -23.0, 0.1, &format!("13, {index}, {rate}"));
        }
        // Tests 11 and 14 are for live meters. A file has one maximum: that of the last and loudest tone.
        let steps = |tone: f64, step: f64| (0..20).flat_map(|index| [(f64::from(index) * step, SILENCE), (tone, f64::from(index) - 38.0), (tone - f64::from(index) * step, SILENCE)]).collect::<Vec<_>>();
        near(&stereo(rate, &steps(3.0, 0.15)), "maximum_short_term", -19.0, 0.1, "11");
        near(&stereo(rate, &steps(0.4, 0.02)), "maximum_momentary", -19.0, 0.1, "14");
    }
}

/// A sine of `divisor` samples a period with a fade of 10 milliseconds at both ends.
fn faded(rate: u32, divisor: f64, amplitude: f64, degrees: f64) -> Vec<f64> {
    let (sample_count, fade) = (rate as usize / 2, f64::from(rate) / 100.0);
    (0..sample_count)
        .map(|index| {
            let gain = (index as f64 / fade).min((sample_count - 1 - index) as f64 / fade).min(1.0);
            gain * amplitude * (TURN * (index as f64 / divisor + degrees / 360.0)).sin()
        })
        .collect()
}

#[track_caller]
fn true_peak(channel: Vec<f64>, rate: u32, expected: f64, what: &str) {
    let actual = value(&profile_of(&[channel.clone(), channel], rate, None, &Options::default()), "true_peak");
    assert!(actual <= expected + 0.2 && actual >= expected - 0.4, "{what} at {rate}: {actual}, not {expected} +0.2/-0.4");
}

#[test]
fn tech_3341_tests_15_to_19_true_peak() {
    for rate in RATES {
        for (test, divisor, amplitude, degrees, expected) in [(15, 4.0, 0.5, 0.0, -6.0), (16, 4.0, 0.5, 45.0, -6.0), (17, 6.0, 0.5, 60.0, -6.0), (18, 8.0, 0.5, 67.5, -6.0), (19, 4.0, 1.41, 45.0, 3.0)] {
            true_peak(faded(rate, divisor, amplitude, degrees), rate, expected, &format!("{test}"));
        }
    }
}

/// Tests 20 to 23: made at four times the rate, filtered, and one of four samples taken from offset `offset`.
fn one_loud_period(offset: usize) -> Vec<f64> {
    let long_period = 24; // one sixth of the rate, at four times the rate
    let before = long_period * 1_000;
    let mut fast: Vec<f64> = (0..before).map(|index| 0.5 * (TURN * index as f64 / 24.0).sin()).collect();
    fast.extend((0..16).map(|index| (TURN * f64::from(index) / 16.0).sin()));
    fast.extend((0..before).map(|index| 0.5 * (TURN * index as f64 / 24.0).sin()));
    let (last, fade) = (fast.len() - 1, 1_920.0);
    for (index, sample) in fast.iter_mut().enumerate() {
        *sample *= (index as f64 / fade).min((last - index) as f64 / fade).min(1.0);
    }
    // A low-pass at half the final rate: a sinc under a Hann window.
    let half = 256i32;
    let taps: Vec<f64> = (-half..=half)
        .map(|tap| {
            let place = f64::from(tap) / 4.0;
            let sinc = if tap == 0 { 1.0 } else { (std::f64::consts::PI * place).sin() / (std::f64::consts::PI * place) };
            sinc / 4.0 * (0.5 + 0.5 * (std::f64::consts::PI * f64::from(tap) / f64::from(half + 1)).cos())
        })
        .collect();
    (offset..fast.len() - taps.len()).step_by(4).map(|start| taps.iter().zip(&fast[start..]).map(|(tap, sample)| tap * sample).sum()).collect()
}

#[test]
fn tech_3341_tests_20_to_23_true_peak_between_samples() {
    for offset in 0..4 {
        true_peak(one_loud_period(offset), 48_000, 0.0, &format!("{}", 20 + offset));
    }
}

#[test]
fn tech_3342_tests_1_to_4_loudness_range() {
    let cases: [(&[f64], f64); 4] = [(&[-20.0, -30.0], 10.0), (&[-20.0, -15.0], 5.0), (&[-40.0, -20.0], 20.0), (&[-50.0, -35.0, -20.0, -35.0, -50.0], 15.0)];
    for rate in [44_100, 48_000, 192_000] {
        for (levels, expected) in cases {
            let parts: Vec<(f64, f64)> = levels.iter().map(|level| (20.0, *level)).collect();
            near(&stereo(rate, &parts), "loudness_range", expected, 1.0, &format!("{levels:?} at {rate}"));
            near(&stereo(rate, &parts.repeat(2)), "loudness_range", expected, 1.0, &format!("{levels:?} twice at {rate}"));
        }
    }
}

/// ITU-R BS.1770-4: a 997 hertz sine at full scale in one channel reads -3.01 LKFS (Loudness, K-weighted, relative to
/// Full Scale).
#[test]
fn a_full_scale_sine_in_one_channel_reads_minus_3_01() {
    for rate in RATES {
        let sine: Vec<f64> = (0..rate * 5).map(|index| (TURN * 997.0 * f64::from(index) / f64::from(rate)).sin()).collect();
        let silent = vec![0.0; sine.len()];
        // 0.03: the high-pass of the shared weighting keeps the numerator of the 48 kilohertz table at every rate, so 192
        // kilohertz reads 0.03 LU low. Other meters do the same.
        near(&profile_of(std::slice::from_ref(&sine), rate, None, &Options::default()), "integrated_loudness", -3.01, 0.03, "mono");
        near(&profile_of(&[sine, silent], rate, None, &Options::default()), "integrated_loudness", -3.01, 0.03, "left only");
    }
}
