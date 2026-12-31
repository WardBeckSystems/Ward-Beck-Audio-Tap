// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The arithmetic of a room measurement (XTM.WBSps.ca#346), with no flow or thread, so that it is tested on numbers
//! alone: the logarithmic sine sweep (A. Farina, 2000), the impulse response by division of the spectra, and the decay
//! slices: the spectrum of what is left of the response from each later moment on.

use rustfft::{num_complex::Complex, FftPlanner};

/// The sample rate of the flows, in hertz.
pub const RATE: usize = 48_000;
/// The level of the sweep's peak, in decibels relative to full scale: the least, the usual and the most.
pub const LEVELS: (f64, f64, f64) = (-60.0, -30.0, -12.0);
/// A sample from here up is clipping.
pub const CLIPPING: f32 = 0.99;
/// What the operator reads when the microphone clips. Why: the recording stops with it, and `measure` refuses with it.
pub const CLIPS: &str = "the input clips: turn the microphone gain or the level down";
/// What the operator reads when the input is broken. Why: as `CLIPS`.
pub const NOT_NUMBERS: &str = "the input gives samples that are not numbers";
/// The lowest and highest frequency of the sweep, in hertz.
const SWEEP_LOWEST: f64 = 20.0;
const SWEEP_HIGHEST: f64 = 20_000.0;
/// The bands of one slice: the spectrum bands of CM-6 WATERFALL in the XTM (Ward-Beck XTM console), web/engine.ts.
pub const BANDS: usize = 120;
/// The two ranges of those bands, in hertz.
pub const FULL_RANGE: (f64, f64) = (30.0, 16_000.0);
pub const BASS_RANGE: (f64, f64) = (20.0, 250.0);
/// The number of slices and the time from one to the next, in samples (10 milliseconds).
pub const SLICES: usize = 64;
pub const SLICE_STEP: usize = RATE / 100;
/// The samples of the response that one slice looks at (171 milliseconds), and the length of its transform.
const WINDOW: usize = 8192;
const TRANSFORM: usize = 16_384;
/// The level that a byte of 0 means, in decibels, as in CM-6.
const DECIBEL_FLOOR: f64 = -96.0;
/// Where the loudest band of the first slice is put, in decibels.
const LOUDEST_DECIBELS: f64 = -6.0;
/// A response whose peak stands less than this above its mean level was not the sweep, in decibels.
const HEARD_DECIBELS: f64 = 30.0;

/// The sweep: `seconds` long, its peak at `level_decibels`, faded in over 50 and out over 10 milliseconds.
///
/// The level is held inside `LEVELS` here too, whatever the caller asks (what is not a number is the least level). Why:
/// every sample that this module plays is made here, so no other path can pass the limit.
pub fn sweep(seconds: f64, level_decibels: f64) -> Vec<f32> {
    let count = (seconds * RATE as f64) as usize;
    let span = (SWEEP_HIGHEST / SWEEP_LOWEST).ln();
    let level_decibels = if level_decibels.is_nan() { LEVELS.0 } else { level_decibels.clamp(LEVELS.0, LEVELS.2) };
    let amplitude = 10f64.powf(level_decibels / 20.0);
    let (fade_in, fade_out) = (RATE / 20, RATE / 100);
    (0..count)
        .map(|position| {
            let time = position as f64 / RATE as f64;
            let turn = std::f64::consts::TAU * SWEEP_LOWEST * seconds / span * ((time / seconds * span).exp() - 1.0);
            let fade = (position as f64 / fade_in as f64).min((count - position) as f64 / fade_out as f64).min(1.0);
            (amplitude * fade * turn.sin()) as f32
        })
        .collect()
}

fn transform(planner: &mut FftPlanner<f64>, samples: &[f32], length: usize) -> Vec<Complex<f64>> {
    let mut values: Vec<Complex<f64>> = samples.iter().map(|&sample| Complex::new(f64::from(sample), 0.0)).collect();
    values.resize(length, Complex::new(0.0, 0.0));
    planner.plan_fft_forward(length).process(&mut values);
    values
}

/// The impulse response: the spectrum of what was recorded divided by the spectrum of what was played. Outside the
/// band of the sweep the division is held back, so that noise there does not grow.
pub fn impulse_response(played: &[f32], recorded: &[f32]) -> Vec<f32> {
    let length = (played.len() + recorded.len()).next_power_of_two();
    let mut planner = FftPlanner::new();
    let (input, output) = (transform(&mut planner, played, length), transform(&mut planner, recorded, length));
    let largest = input.iter().map(Complex::norm_sqr).fold(0.0, f64::max);
    let mut response: Vec<Complex<f64>> = input
        .iter()
        .zip(&output)
        .enumerate()
        .map(|(bin, (input, output))| {
            let hertz = bin.min(length - bin) as f64 * RATE as f64 / length as f64;
            let guard = if (SWEEP_LOWEST..=SWEEP_HIGHEST).contains(&hertz) { largest * 1e-9 } else { largest };
            output * input.conj() / (input.norm_sqr() + guard)
        })
        .collect();
    planner.plan_fft_inverse(length).process(&mut response);
    response.iter().map(|value| (value.re / length as f64) as f32).collect()
}

/// What a measurement found.
#[derive(Debug, Clone, PartialEq)]
pub struct Measurement {
    /// the time from the start of the sweep to the direct sound, in seconds: the play and record chain and the air
    pub delay_seconds: f64,
    /// slices from the direct sound on, each `BANDS` bytes: 0 is −96 decibels, 255 is 0
    pub full: Vec<Vec<u8>>,
    pub bass: Vec<Vec<u8>>,
}

/// Finds the direct sound and takes the slices. An error says why the recording is not a measurement.
pub fn measure(played: &[f32], recorded: &[f32]) -> Result<Measurement, String> {
    if recorded.iter().any(|sample| !sample.is_finite()) {
        return Err(NOT_NUMBERS.into());
    }
    let peak = recorded.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs()));
    if peak >= CLIPPING {
        return Err(CLIPS.into());
    }
    if peak < 3e-4 {
        return Err("nothing was heard: send wbs-room-sweep to an output and check the microphone".into());
    }
    let response = impulse_response(played, recorded);
    // the direct sound can only be where the recording is: the later half of the transform is what came "before" it
    let searched = &response[..recorded.len().min(response.len())];
    let (direct, loudest) = searched.iter().enumerate().fold((0, 0.0f32), |best, (position, sample)| if sample.abs() > best.1 { (position, sample.abs()) } else { best });
    let mean_square = searched.iter().map(|&sample| f64::from(sample).powi(2)).sum::<f64>() / searched.len().max(1) as f64;
    if f64::from(loudest).powi(2) < mean_square * 10f64.powf(HEARD_DECIBELS / 10.0) {
        return Err("the sweep was not heard in the recording: check the input, the output and the room noise".into());
    }
    // a millisecond before the peak keeps the start of the direct sound; the response is a circle, so what comes
    // before time zero is at its end
    let start = (direct + response.len() - RATE / 1000) % response.len();
    let mut planner = FftPlanner::new();
    let fade_in = RATE / 2000;
    let spectra: Vec<Vec<f64>> = (0..SLICES)
        .map(|slice| {
            let from = start + slice * SLICE_STEP;
            let samples: Vec<f32> = (0..WINDOW)
                .map(|position| {
                    let rising = (position as f64 / fade_in as f64).min(1.0);
                    let falling = if position < WINDOW / 2 { 1.0 } else { 0.5 + 0.5 * (std::f64::consts::PI * (position - WINDOW / 2) as f64 / (WINDOW / 2) as f64).cos() };
                    (f64::from(response[(from + position) % response.len()]) * rising * falling) as f32
                })
                .collect();
            transform(&mut planner, &samples, TRANSFORM)[..TRANSFORM / 2].iter().map(|value| value.norm()).collect()
        })
        .collect();
    let full_first = bands(&spectra[0], FULL_RANGE);
    let reference = full_first.iter().copied().fold(1e-12, f64::max);
    let bytes = |range: (f64, f64)| -> Vec<Vec<u8>> {
        spectra
            .iter()
            .map(|spectrum| {
                bands(spectrum, range)
                    .into_iter()
                    .map(|magnitude| {
                        let decibels = 20.0 * (magnitude.max(1e-12) / reference).log10() + LOUDEST_DECIBELS;
                        (((decibels - DECIBEL_FLOOR) / -DECIBEL_FLOOR * 255.0).clamp(0.0, 255.0)).round() as u8
                    })
                    .collect()
            })
            .collect()
    };
    Ok(Measurement { delay_seconds: direct as f64 / RATE as f64, full: bytes(FULL_RANGE), bass: bytes(BASS_RANGE) })
}

/// The loudest bin of each logarithmic band of a range; a band narrower than a bin takes the bin at its centre.
fn bands(spectrum: &[f64], (lowest, highest): (f64, f64)) -> Vec<f64> {
    let per_hertz = TRANSFORM as f64 / RATE as f64;
    let ratio = highest / lowest;
    (0..BANDS)
        .map(|band| {
            let edge = |number: f64| lowest * ratio.powf(number / BANDS as f64) * per_hertz;
            let (first, end) = (edge(band as f64).ceil() as usize, edge(band as f64 + 1.0).ceil() as usize);
            if first < end {
                spectrum[first..end.min(spectrum.len())].iter().copied().fold(0.0, f64::max)
            } else {
                spectrum[(edge(band as f64 + 0.5).round() as usize).min(spectrum.len() - 1)]
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pretend room: the direct sound, one reflection, and one resonance at 100 hertz that takes long to die.
    fn room() -> Vec<f32> {
        let mut response = vec![0.0f32; RATE];
        response[0] = 0.8;
        response[337] = 0.3;
        for (position, value) in response.iter_mut().enumerate() {
            let time = position as f64 / RATE as f64;
            *value += (0.004 * (-time / 0.25).exp() * (std::f64::consts::TAU * 100.0 * time).sin()) as f32;
        }
        response
    }

    /// What the microphone hears of `played` in that room, `delay` samples late, with a little noise of its own.
    fn hear(played: &[f32], delay: usize, mut seed: u64) -> Vec<f32> {
        let room = room();
        let length = (played.len() + room.len()).next_power_of_two();
        let mut planner = FftPlanner::new();
        let (sound, response) = (transform(&mut planner, played, length), transform(&mut planner, &room, length));
        let mut heard: Vec<Complex<f64>> = sound.iter().zip(&response).map(|(sound, response)| sound * response).collect();
        planner.plan_fft_inverse(length).process(&mut heard);
        let mut recorded = vec![0.0f32; delay + played.len() + RATE];
        for (position, value) in recorded.iter_mut().enumerate() {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            let noise = ((seed >> 40) as f64 / (1u64 << 24) as f64 - 0.5) * 2e-5;
            let sound = position.checked_sub(delay).and_then(|place| heard.get(place)).map_or(0.0, |value| value.re / length as f64);
            *value = (sound + noise) as f32;
        }
        recorded
    }

    fn band_of(hertz: f64) -> usize {
        (BANDS as f64 * (hertz / FULL_RANGE.0).ln() / (FULL_RANGE.1 / FULL_RANGE.0).ln()) as usize
    }

    #[test]
    fn a_resonance_is_a_long_ridge_and_two_runs_look_the_same() {
        let played = sweep(3.0, -24.0);
        let first = measure(&played, &hear(&played, 2400, 1)).unwrap();
        assert!((first.delay_seconds - 0.05).abs() < 0.001, "{}", first.delay_seconds);
        assert_eq!((first.full.len(), first.full[0].len(), first.bass.len()), (SLICES, BANDS, SLICES));
        // 300 milliseconds on, the resonance stands far above the rest (a byte is 0.38 decibels)
        let later = &first.full[30];
        let (ridge, elsewhere) = (later[band_of(100.0)], later[band_of(1000.0)]);
        assert!(ridge > elsewhere + 50, "{ridge} and {elsewhere}");
        assert!(first.full[0][band_of(1000.0)] > elsewhere + 100, "the direct sound is gone by then");
        let second = measure(&played, &hear(&played, 2400, 2)).unwrap();
        // the same everywhere that stands above −60 decibels
        for (one, other) in first.full.iter().flatten().zip(second.full.iter().flatten()) {
            assert!(*one.max(other) < 96 || one.abs_diff(*other) <= 5, "{one} and {other}");
        }
    }

    /// Why: with no delay the direct sound is at time zero, and its start is at the end of the response.
    #[test]
    fn a_path_with_no_delay_is_flat() {
        let played = sweep(2.0, -24.0);
        let mut recorded: Vec<f32> = played.iter().map(|sample| 0.5 * sample).collect();
        recorded.resize(4 * RATE, 0.0);
        let measured = measure(&played, &recorded).unwrap();
        let (lowest, highest) = (*measured.full[0].iter().min().unwrap(), *measured.full[0].iter().max().unwrap());
        assert!(highest - lowest <= 10 && measured.delay_seconds == 0.0, "{lowest} to {highest}");
    }

    #[test]
    fn a_recording_without_the_sweep_is_refused() {
        let played = sweep(2.0, -24.0);
        assert!(measure(&played, &vec![0.0; 3 * RATE]).unwrap_err().contains("nothing was heard"));
        let noise: Vec<f32> = (0..3 * RATE).map(|position| ((position as u64).wrapping_mul(2_654_435_761) % 1000) as f32 / 10_000.0 - 0.05).collect();
        assert!(measure(&played, &noise).unwrap_err().contains("not heard"));
        assert!(measure(&played, &vec![1.0; 3 * RATE]).unwrap_err().contains("clips"));
        // why: a sample that is not a number would make a picture of nothing, and no comparison would refuse it
        let mut broken = played.clone();
        broken[RATE] = f32::NAN;
        assert!(measure(&played, &broken).unwrap_err().contains("not numbers"));
    }

    #[test]
    fn the_sweep_keeps_under_its_level() {
        let played = sweep(2.0, -30.0);
        assert_eq!(played.len(), 2 * RATE);
        let peak = played.iter().fold(0.0f32, |peak, sample| peak.max(sample.abs()));
        assert!((0.030..=0.0317).contains(&peak), "{peak}");
        assert_eq!(played[0], 0.0);
    }

    /// Why: a loudspeaker and ears are at the other end. A caller inside the Tap could ask for more.
    #[test]
    fn no_level_passes_the_limit() {
        let most = 10f32.powf(LEVELS.2 as f32 / 20.0) * 1.0001;
        for asked in [-12.0, -6.0, 0.0, 40.0, f64::INFINITY, f64::NAN] {
            let peak = sweep(2.0, asked).iter().fold(0.0f32, |peak, sample| peak.max(sample.abs()));
            assert!(peak > 0.0 && peak <= most, "{asked} decibels gave {peak}");
        }
    }
}
