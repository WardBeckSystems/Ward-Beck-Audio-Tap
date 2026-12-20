// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Golden files for the Tap's own audio engines (the router, the FADERS, the A566, the STAGE): the test signals,
//! the measures, the compare and the bless switch (XTM (Ward-Beck XTM console) #24, "Test depth").
//!
//! The measures and the tolerances are the same as in Plugin-Core `inserts/tests/golden.rs`, so "golden" means the
//! same thing in both repositories:
//! - an impulse (0.5 at sample 0, 16384 frames): the first 64 samples of each output channel, its magnitude at 31
//!   third-octave frequencies (20 hertz … 20 kilohertz), its energy, the energy of its last quarter (the tail) and the time
//!   centre of its energy;
//! - a 1 kilohertz sine stepped from −60 to 0 dBFS (decibels relative to Full Scale) in 6 decibel steps of 0.25 seconds:
//!   the level of each step once settled (its last 0.1 seconds), on each output channel.
//!
//! A value passes when it is within its tolerance of the stored one: samples 1e-4, levels 0.1 decibels, times 0.1
//! milliseconds. Anything under −120 decibels counts as −120.
//!
//! Each engine's `tests/golden.rs` runs its fixed setups in 256-frame blocks and calls `check`. A change to the sound
//! is meant to fail. When it is meant, write the files again and commit them with the change:
//! `WBS_GOLDEN_BLESS=1 cargo test -p <crate> --test golden`.
//!
//! Why a separate crate: four engines in four repositories use the same measures. Only their tests use it (a dev-dependency),
//! so the Tap binary does not carry it.

use serde_json::{json, Map, Value};
use std::path::Path;

/// The sample rate of every engine and of the test signals, hertz.
pub const RATE: u32 = 48_000;
/// The block size, in frames, that the tests give an engine (the way a host gives them).
pub const BLOCK: usize = 256;
/// The length of the impulse signal, in frames.
pub const IMPULSE_FRAMES: usize = 16_384;
/// The height of the impulse. Why: the measures of an impulse are against this height.
pub const IMPULSE_HEIGHT: f64 = 0.5;
/// The bottom of every level, decibels.
pub const FLOOR_DECIBELS: f64 = -120.0;
/// The tolerance of a stored sample.
pub const SAMPLE_TOLERANCE: f64 = 1e-4;
/// The tolerance of a stored level (decibels) or time (milliseconds).
pub const LEVEL_TOLERANCE: f64 = 0.1;
/// The length of one step of the staircase, in frames (0.25 seconds).
const STEP: usize = RATE as usize / 4;
/// The settled part of each step that is measured, in frames (0.1 seconds).
const SETTLED: usize = RATE as usize / 10;

/// The 31 third-octave frequencies, hertz. Why: the magnitude of an impulse response is stored at each.
const THIRD_OCTAVES: [f64; 31] = [
    20.0, 25.0, 31.5, 40.0, 50.0, 63.0, 80.0, 100.0, 125.0, 160.0, 200.0, 250.0, 315.0, 400.0, 500.0, 630.0, 800.0, 1000.0, 1250.0,
    1600.0, 2000.0, 2500.0, 3150.0, 4000.0, 5000.0, 6300.0, 8000.0, 10000.0, 12500.0, 16000.0, 20000.0,
];

/// Gives the impulse signal: `IMPULSE_HEIGHT` at sample 0, then silence. Why: the response of an engine to it.
pub fn impulse() -> Vec<f64> {
    let mut signal = vec![0.0; IMPULSE_FRAMES];
    signal[0] = IMPULSE_HEIGHT;
    signal
}

/// Gives the levels of the staircase, dBFS: −60 … 0 in 6 decibel steps. Why: `staircase` and `steps_report` use them.
pub fn step_levels() -> Vec<f64> {
    (0..=10).map(|step_index| -60.0 + 6.0 * step_index as f64).collect()
}

/// Gives the staircase signal: a 1 kilohertz sine at each of `step_levels`, 0.25 seconds each.
///
/// Why: the settled level of each step shows an engine's gain law (and a mixer's dynamics).
pub fn staircase() -> Vec<f64> {
    staircase_at(1000.0)
}

/// Gives the staircase at `frequency` hertz instead of 1 kilohertz. Why: a second talker or a ducker input in another band.
pub fn staircase_at(frequency: f64) -> Vec<f64> {
    let levels = step_levels();
    let mut signal = Vec::with_capacity(STEP * levels.len());
    for (step_index, &level) in levels.iter().enumerate() {
        let amplitude = 10f64.powf(level / 20.0);
        for frame_in_step in 0..STEP {
            let frame = step_index * STEP + frame_in_step;
            signal.push(amplitude * (2.0 * std::f64::consts::PI * frequency * frame as f64 / RATE as f64).sin());
        }
    }
    signal
}

/// Gives a steady sine of `frame_count` frames at `frequency` hertz and `level` dBFS. Why: a constant input beside the
/// signal under test.
pub fn tone(frame_count: usize, frequency: f64, level: f64) -> Vec<f64> {
    let amplitude = 10f64.powf(level / 20.0);
    (0..frame_count).map(|frame| amplitude * (2.0 * std::f64::consts::PI * frequency * frame as f64 / RATE as f64).sin()).collect()
}

/// Calls `run_block` with each block of `frame_count` frames: (start, end), `BLOCK` frames at a time.
///
/// Why: every engine runs in host-sized blocks, so a state that carries from block to block is tested the same way.
pub fn in_blocks(frame_count: usize, mut run_block: impl FnMut(usize, usize)) {
    let mut start = 0;
    while start < frame_count {
        let end = (start + BLOCK).min(frame_count);
        run_block(start, end);
        start = end;
    }
}

/// Gives a level in decibels, with `FLOOR_DECIBELS` at the bottom. Why: every stored level uses the same floor.
pub fn decibels(amplitude: f64) -> f64 {
    if amplitude > 0.0 { (20.0 * amplitude.log10()).max(FLOOR_DECIBELS) } else { FLOOR_DECIBELS }
}
/// Rounds to 6 decimals. Why: the stored samples stay short and stable.
fn round_six_decimals(value: f64) -> f64 {
    (value * 1e6).round() / 1e6
}
/// Rounds to 3 decimals. Why: the stored levels and times stay short and stable.
fn round_three_decimals(value: f64) -> f64 {
    (value * 1e3).round() / 1e3
}

/// Gives the magnitude of the response `response` at `frequency` hertz (a single-frequency DFT (Discrete Fourier
/// Transform)), against the impulse's height. Why: the third-octave bands.
fn magnitude(response: &[f64], frequency: f64) -> f64 {
    let (mut real, mut imaginary) = (0.0f64, 0.0f64);
    for (frame, &sample) in response.iter().enumerate() {
        let phase = 2.0 * std::f64::consts::PI * frequency * frame as f64 / RATE as f64;
        real += sample * phase.cos();
        imaginary -= sample * phase.sin();
    }
    (real * real + imaginary * imaginary).sqrt() / IMPULSE_HEIGHT
}

/// Gives when the response arrives: the time centre of its energy, milliseconds. Why: a delay, which the bands do not
/// show.
fn centre_milliseconds(response: &[f64]) -> f64 {
    let (mut total_energy, mut time_weighted_energy) = (0.0f64, 0.0f64);
    for (frame, &sample) in response.iter().enumerate() {
        total_energy += sample * sample;
        time_weighted_energy += sample * sample * frame as f64;
    }
    if total_energy > 0.0 { 1000.0 * time_weighted_energy / total_energy / RATE as f64 } else { 0.0 }
}

/// Gives the root of the energy of `samples`. Why: the energy and the tail of a response.
fn energy(samples: &[f64]) -> f64 {
    samples.iter().map(|sample| sample * sample).sum::<f64>().sqrt()
}

/// Gives the measures of an engine's response to `impulse()`: one entry for each output channel, named by `names`.
///
/// Why: the first samples, the bands, the energy, the tail and the centre are what a golden file stores.
pub fn impulse_report(out: &[Vec<f64>], names: &[&str]) -> Value {
    let mut report = Map::new();
    for (response, name) in out.iter().zip(names) {
        let tail = &response[3 * response.len() / 4..];
        report.insert(
            (*name).into(),
            json!({
                "first": response.iter().take(64).map(|&sample| round_six_decimals(sample)).collect::<Vec<_>>(),
                "bands_db": THIRD_OCTAVES.iter().map(|&frequency| round_three_decimals(decibels(magnitude(response, frequency)))).collect::<Vec<_>>(),
                "energy_db": round_three_decimals(decibels(energy(response) / IMPULSE_HEIGHT)),
                "tail_db": round_three_decimals(decibels(energy(tail) / IMPULSE_HEIGHT)),
                "centre_ms": round_three_decimals(centre_milliseconds(response)),
            }),
        );
    }
    Value::Object(report)
}

/// Gives the settled level of each step of `staircase()` on each output channel: [input dBFS, channel 1 decibels, …].
///
/// Why: the gain law of an engine, step by step (and a mixer's dynamics).
pub fn steps_report(out: &[Vec<f64>]) -> Value {
    let rms_level = |samples: &[f64]| decibels((samples.iter().map(|sample| sample * sample).sum::<f64>() / samples.len() as f64).sqrt() * std::f64::consts::SQRT_2);
    Value::Array(
        step_levels()
            .iter()
            .enumerate()
            .map(|(step_index, &level)| {
                let (settled_start, step_end) = ((step_index + 1) * STEP - SETTLED, (step_index + 1) * STEP);
                let mut row = vec![json!(level)];
                row.extend(out.iter().map(|channel| json!(round_three_decimals(rms_level(&channel[settled_start..step_end])))));
                Value::Array(row)
            })
            .collect(),
    )
}

/// Adds to `out` every difference between `got` and `want` beyond the tolerances, as a line with the path, the value got and the value wanted.
///
/// Why: a failure names the field that moved (for example `faders.pan-left.impulse.L.bands_db[7]`, 2.91 got
/// where 3.41 was wanted).
pub fn compare(path: &str, got: &Value, want: &Value, out: &mut Vec<String>) {
    match (got, want) {
        (Value::Object(got_object), Value::Object(want_object)) => {
            for (key, want_value) in want_object {
                match got_object.get(key) {
                    Some(got_value) => compare(&format!("{path}.{key}"), got_value, want_value, out),
                    None => out.push(format!("{path}.{key}: missing")),
                }
            }
            for key in got_object.keys().filter(|key| !want_object.contains_key(*key)) {
                out.push(format!("{path}.{key}: not in the golden file"));
            }
        }
        (Value::Array(got_array), Value::Array(want_array)) => {
            if got_array.len() != want_array.len() {
                out.push(format!("{path}: {} values vs {}", got_array.len(), want_array.len()));
                return;
            }
            for (position, (got_value, want_value)) in got_array.iter().zip(want_array).enumerate() {
                compare(&format!("{path}[{position}]"), got_value, want_value, out);
            }
        }
        (Value::Number(got_number), Value::Number(want_number)) => {
            let (got_number, want_number) = (got_number.as_f64().unwrap_or(f64::NAN), want_number.as_f64().unwrap_or(f64::NAN));
            let tolerance = if path.contains(".first") { SAMPLE_TOLERANCE } else { LEVEL_TOLERANCE };
            // A NaN (not a number) on either side is not within: it fails.
            let within = (got_number - want_number).abs() <= tolerance;
            if !within {
                out.push(format!("{path}: {got_number} vs {want_number}"));
            }
        }
        _ => {
            if got != want {
                out.push(format!("{path}: {got} vs {want}"));
            }
        }
    }
}

/// Tells if the switch `WBS_GOLDEN_BLESS=1` is set. Why: then `check` writes the files instead of comparing.
pub fn blessing() -> bool {
    std::env::var("WBS_GOLDEN_BLESS").map(|value| value == "1").unwrap_or(false)
}

/// Checks one case against its golden file `<folder>/<name>.json`, or writes the file when blessing.
///
/// - `got` and `again`: the report of two fresh runs. An engine that does not give the same answer twice fails.
/// - `crate_name`: for the bless line in the message of a missing file.
///
/// Gives a description of each failure (empty: it passes). Why: each engine's test collects the failures of all its
/// cases, then fails once with all of them.
pub fn check(folder: &Path, name: &str, got: &Value, again: &Value, crate_name: &str) -> Vec<String> {
    let mut drift = Vec::new();
    compare(name, again, got, &mut drift);
    if !drift.is_empty() {
        return vec![format!("{name}: not the same twice ({} values, first {})", drift.len(), drift[0])];
    }
    let file = folder.join(format!("{name}.json"));
    if blessing() {
        std::fs::create_dir_all(folder).unwrap_or_else(|create_error| panic!("{}: {create_error}", folder.display()));
        std::fs::write(&file, serde_json::to_string_pretty(got).unwrap_or_default() + "\n").unwrap_or_else(|write_error| panic!("{}: {write_error}", file.display()));
        return Vec::new();
    }
    let Ok(text) = std::fs::read_to_string(&file) else {
        return vec![format!("{name}: no golden file {} (WBS_GOLDEN_BLESS=1 cargo test -p {crate_name} --test golden)", file.display())];
    };
    let want: Value = match serde_json::from_str(&text) {
        Ok(stored) => stored,
        Err(parse_error) => return vec![format!("{}: {parse_error}", file.display())],
    };
    let mut diffs = Vec::new();
    compare(name, got, &want, &mut diffs);
    if diffs.is_empty() {
        return Vec::new();
    }
    let shown: Vec<&String> = diffs.iter().take(6).collect();
    vec![format!("{name}: {} value(s) off: {:?}{}", diffs.len(), shown, if diffs.len() > 6 { " …" } else { "" })]
}

/// Tells if two reports differ anywhere beyond the tolerances. Why: a test checks that each setup changes the sound.
pub fn differs(first: &Value, second: &Value) -> bool {
    let mut differences = Vec::new();
    compare("", first, second, &mut differences);
    !differences.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks the measures of a straight wire: unity bands, 0 decibel energy, the steps at their own level.
    #[test]
    fn a_wire_measures_unity() {
        let report = impulse_report(&[impulse()], &["ch1"]);
        let bands = report["ch1"]["bands_db"].as_array().unwrap();
        assert!(bands.iter().all(|band| band.as_f64().unwrap().abs() < 1e-6), "flat at 0 dB: {bands:?}");
        assert_eq!(report["ch1"]["energy_db"], json!(0.0));
        assert_eq!(report["ch1"]["tail_db"], json!(FLOOR_DECIBELS));
        let steps = steps_report(&[staircase()]);
        for row in steps.as_array().unwrap() {
            assert!((row[0].as_f64().unwrap() - row[1].as_f64().unwrap()).abs() < 0.01, "each step at its level: {row}");
        }
    }

    /// Checks that a value moved by 0.5 decibels fails and names its field, and that 0.05 decibels passes.
    #[test]
    fn a_moved_value_fails_with_its_name() {
        let want = json!({"L": {"bands_db": [0.0, 3.41]}});
        let mut differences = Vec::new();
        compare("case", &json!({"L": {"bands_db": [0.0, 2.91]}}), &want, &mut differences);
        assert_eq!(differences, vec!["case.L.bands_db[1]: 2.91 vs 3.41".to_string()]);
        differences.clear();
        compare("case", &json!({"L": {"bands_db": [0.0, 3.36]}}), &want, &mut differences);
        assert!(differences.is_empty(), "within 0.1 dB: {differences:?}");
    }
}
