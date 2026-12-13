// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Golden files for the Tap's own audio engines (the router, the FADERS, the A566, the STAGE): the test signals,
//! the measures, the compare and the bless switch (XTM #24, "Test depth").
//!
//! The measures and the tolerances are the same as in Plugin-Core `inserts/tests/golden.rs`, so "golden" means the
//! same thing in both repos:
//! - an impulse (0.5 at sample 0, 16384 frames): the first 64 samples of each output channel, its magnitude at 31
//!   third-octave frequencies (20 Hz … 20 kHz), its energy, the energy of its last quarter (the tail) and the time
//!   centre of its energy;
//! - a 1 kHz sine stepped from −60 to 0 dBFS in 6 dB steps of 0.25 s: the level of each step once settled (its last
//!   0.1 s), on each output channel.
//!
//! A value passes when it is within its tolerance of the stored one: samples 1e-4, levels 0.1 dB, times 0.1 ms.
//! Anything under −120 dB counts as −120.
//!
//! Each engine's `tests/golden.rs` runs its fixed setups in 256-frame blocks and calls `check`. A change to the sound
//! is meant to fail. When it is meant, write the files again and commit them with the change:
//! `WBS_GOLDEN_BLESS=1 cargo test -p <crate> --test golden`.
//!
//! Why a separate crate: four engines in four repos use the same measures. Only their tests use it (a dev-dependency),
//! so the Tap binary does not carry it.

use serde_json::{json, Map, Value};
use std::path::Path;

/// The sample rate of every engine and of the test signals, Hz.
pub const RATE: u32 = 48_000;
/// The block size, in frames, that the tests give an engine (the way a host gives them).
pub const BLOCK: usize = 256;
/// The length of the impulse signal, in frames.
pub const IMPULSE_FRAMES: usize = 16_384;
/// The height of the impulse. Why: the measures of an impulse are against this height.
pub const IMPULSE_HEIGHT: f64 = 0.5;
/// The bottom of every level, dB.
pub const FLOOR_DB: f64 = -120.0;
/// The tolerance of a stored sample.
pub const TOL_SAMPLE: f64 = 1e-4;
/// The tolerance of a stored level (dB) or time (ms).
pub const TOL_DB: f64 = 0.1;
/// The length of one step of the staircase, in frames (0.25 s).
const STEP: usize = RATE as usize / 4;
/// The settled part of each step that is measured, in frames (0.1 s).
const SETTLED: usize = RATE as usize / 10;

/// The 31 third-octave frequencies, Hz. Why: the magnitude of an impulse response is stored at each.
const THIRD_OCTAVES: [f64; 31] = [
    20.0, 25.0, 31.5, 40.0, 50.0, 63.0, 80.0, 100.0, 125.0, 160.0, 200.0, 250.0, 315.0, 400.0, 500.0, 630.0, 800.0, 1000.0, 1250.0,
    1600.0, 2000.0, 2500.0, 3150.0, 4000.0, 5000.0, 6300.0, 8000.0, 10000.0, 12500.0, 16000.0, 20000.0,
];

/// Gives the impulse signal: `IMPULSE_HEIGHT` at sample 0, then silence. Why: the response of an engine to it.
pub fn impulse() -> Vec<f64> {
    let mut x = vec![0.0; IMPULSE_FRAMES];
    x[0] = IMPULSE_HEIGHT;
    x
}

/// Gives the levels of the staircase, dBFS: −60 … 0 in 6 dB steps. Why: `staircase` and `steps_report` use them.
pub fn step_levels() -> Vec<f64> {
    (0..=10).map(|k| -60.0 + 6.0 * k as f64).collect()
}

/// Gives the staircase signal: a 1 kHz sine at each of `step_levels`, 0.25 s each.
///
/// Why: the settled level of each step shows an engine's gain law (and a mixer's dynamics).
pub fn staircase() -> Vec<f64> {
    staircase_at(1000.0)
}

/// Gives the staircase at `hz` instead of 1 kHz. Why: a second talker or a ducker input in another band.
pub fn staircase_at(hz: f64) -> Vec<f64> {
    let levels = step_levels();
    let mut x = Vec::with_capacity(STEP * levels.len());
    for (k, &l) in levels.iter().enumerate() {
        let a = 10f64.powf(l / 20.0);
        for i in 0..STEP {
            let n = k * STEP + i;
            x.push(a * (2.0 * std::f64::consts::PI * hz * n as f64 / RATE as f64).sin());
        }
    }
    x
}

/// Gives a steady sine of `n` frames at `hz` and `db` dBFS. Why: a constant input beside the signal under test.
pub fn tone(n: usize, hz: f64, db: f64) -> Vec<f64> {
    let a = 10f64.powf(db / 20.0);
    (0..n).map(|i| a * (2.0 * std::f64::consts::PI * hz * i as f64 / RATE as f64).sin()).collect()
}

/// Calls `f` with each block of `n` frames: (start, end), `BLOCK` frames at a time.
///
/// Why: every engine runs in host-sized blocks, so a state that carries from block to block is tested the same way.
pub fn in_blocks(n: usize, mut f: impl FnMut(usize, usize)) {
    let mut i = 0;
    while i < n {
        let end = (i + BLOCK).min(n);
        f(i, end);
        i = end;
    }
}

/// Gives a level in dB, with `FLOOR_DB` at the bottom. Why: every stored level uses the same floor.
pub fn db(x: f64) -> f64 {
    if x > 0.0 { (20.0 * x.log10()).max(FLOOR_DB) } else { FLOOR_DB }
}
/// Rounds to 6 decimals. Why: the stored samples stay short and stable.
fn r6(x: f64) -> f64 {
    (x * 1e6).round() / 1e6
}
/// Rounds to 3 decimals. Why: the stored levels and times stay short and stable.
fn r3(x: f64) -> f64 {
    (x * 1e3).round() / 1e3
}

/// Gives |H(f)| of `h` at `f` (a single-frequency DFT), against the impulse's height. Why: the third-octave bands.
fn magnitude(h: &[f64], f: f64) -> f64 {
    let (mut re, mut im) = (0.0f64, 0.0f64);
    for (k, &x) in h.iter().enumerate() {
        let w = 2.0 * std::f64::consts::PI * f * k as f64 / RATE as f64;
        re += x * w.cos();
        im -= x * w.sin();
    }
    (re * re + im * im).sqrt() / IMPULSE_HEIGHT
}

/// Gives when the response arrives: the time centre of its energy, ms. Why: a delay, which the bands do not show.
fn centre_ms(h: &[f64]) -> f64 {
    let (mut e, mut te) = (0.0f64, 0.0f64);
    for (k, &x) in h.iter().enumerate() {
        e += x * x;
        te += x * x * k as f64;
    }
    if e > 0.0 { 1000.0 * te / e / RATE as f64 } else { 0.0 }
}

/// Gives the root of the energy of `x`. Why: the energy and the tail of a response.
fn energy(x: &[f64]) -> f64 {
    x.iter().map(|v| v * v).sum::<f64>().sqrt()
}

/// Gives the measures of an engine's response to `impulse()`: one entry for each output channel, named by `names`.
///
/// Why: the first samples, the bands, the energy, the tail and the centre are what a golden file stores.
pub fn impulse_report(out: &[Vec<f64>], names: &[&str]) -> Value {
    let mut o = Map::new();
    for (h, name) in out.iter().zip(names) {
        let tail = &h[3 * h.len() / 4..];
        o.insert(
            (*name).into(),
            json!({
                "first": h.iter().take(64).map(|&v| r6(v)).collect::<Vec<_>>(),
                "bands_db": THIRD_OCTAVES.iter().map(|&f| r3(db(magnitude(h, f)))).collect::<Vec<_>>(),
                "energy_db": r3(db(energy(h) / IMPULSE_HEIGHT)),
                "tail_db": r3(db(energy(tail) / IMPULSE_HEIGHT)),
                "centre_ms": r3(centre_ms(h)),
            }),
        );
    }
    Value::Object(o)
}

/// Gives the settled level of each step of `staircase()` on each output channel: [input dBFS, channel 1 dB, …].
///
/// Why: the gain law of an engine, step by step (and a mixer's dynamics).
pub fn steps_report(out: &[Vec<f64>]) -> Value {
    let rms = |v: &[f64]| db((v.iter().map(|s| s * s).sum::<f64>() / v.len() as f64).sqrt() * std::f64::consts::SQRT_2);
    Value::Array(
        step_levels()
            .iter()
            .enumerate()
            .map(|(k, &l)| {
                let (a, b) = ((k + 1) * STEP - SETTLED, (k + 1) * STEP);
                let mut row = vec![json!(l)];
                row.extend(out.iter().map(|c| json!(r3(rms(&c[a..b])))));
                Value::Array(row)
            })
            .collect(),
    )
}

/// Adds to `out` every difference between `got` and `want` beyond the tolerances, as "path: got vs want".
///
/// Why: a failure names the field that moved (e.g. `faders.pan-left.impulse.L.bands_db[7]: 2.91 vs 3.41`).
pub fn compare(path: &str, got: &Value, want: &Value, out: &mut Vec<String>) {
    match (got, want) {
        (Value::Object(g), Value::Object(w)) => {
            for (k, wv) in w {
                match g.get(k) {
                    Some(gv) => compare(&format!("{path}.{k}"), gv, wv, out),
                    None => out.push(format!("{path}.{k}: missing")),
                }
            }
            for k in g.keys().filter(|k| !w.contains_key(*k)) {
                out.push(format!("{path}.{k}: not in the golden file"));
            }
        }
        (Value::Array(g), Value::Array(w)) => {
            if g.len() != w.len() {
                out.push(format!("{path}: {} values vs {}", g.len(), w.len()));
                return;
            }
            for (i, (gv, wv)) in g.iter().zip(w).enumerate() {
                compare(&format!("{path}[{i}]"), gv, wv, out);
            }
        }
        (Value::Number(g), Value::Number(w)) => {
            let (g, w) = (g.as_f64().unwrap_or(f64::NAN), w.as_f64().unwrap_or(f64::NAN));
            let tol = if path.contains(".first") { TOL_SAMPLE } else { TOL_DB };
            // A NaN on either side is not within: it fails.
            let within = (g - w).abs() <= tol;
            if !within {
                out.push(format!("{path}: {g} vs {w}"));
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
    std::env::var("WBS_GOLDEN_BLESS").map(|v| v == "1").unwrap_or(false)
}

/// Checks one case against its golden file `<dir>/<name>.json`, or writes the file when blessing.
///
/// - `got` and `again`: the report of two fresh runs. An engine that does not give the same answer twice fails.
/// - `crate_name`: for the bless line in the message of a missing file.
///
/// Gives a description of each failure (empty: it passes). Why: each engine's test collects the failures of all its
/// cases, then fails once with all of them.
pub fn check(dir: &Path, name: &str, got: &Value, again: &Value, crate_name: &str) -> Vec<String> {
    let mut drift = Vec::new();
    compare(name, again, got, &mut drift);
    if !drift.is_empty() {
        return vec![format!("{name}: not the same twice ({} values, first {})", drift.len(), drift[0])];
    }
    let file = dir.join(format!("{name}.json"));
    if blessing() {
        std::fs::create_dir_all(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
        std::fs::write(&file, serde_json::to_string_pretty(got).unwrap_or_default() + "\n").unwrap_or_else(|e| panic!("{}: {e}", file.display()));
        return Vec::new();
    }
    let Ok(text) = std::fs::read_to_string(&file) else {
        return vec![format!("{name}: no golden file {} (WBS_GOLDEN_BLESS=1 cargo test -p {crate_name} --test golden)", file.display())];
    };
    let want: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => return vec![format!("{}: {e}", file.display())],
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
pub fn differs(a: &Value, b: &Value) -> bool {
    let mut d = Vec::new();
    compare("", a, b, &mut d);
    !d.is_empty()
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Checks the measures of a straight wire: unity bands, 0 dB energy, the steps at their own level.
    #[test]
    fn a_wire_measures_unity() {
        let i = impulse_report(&[impulse()], &["ch1"]);
        let bands = i["ch1"]["bands_db"].as_array().unwrap();
        assert!(bands.iter().all(|b| b.as_f64().unwrap().abs() < 1e-6), "flat at 0 dB: {bands:?}");
        assert_eq!(i["ch1"]["energy_db"], json!(0.0));
        assert_eq!(i["ch1"]["tail_db"], json!(FLOOR_DB));
        let s = steps_report(&[staircase()]);
        for row in s.as_array().unwrap() {
            assert!((row[0].as_f64().unwrap() - row[1].as_f64().unwrap()).abs() < 0.01, "each step at its level: {row}");
        }
    }

    /// Checks that a value moved by 0.5 dB fails and names its field, and that 0.05 dB passes.
    #[test]
    fn a_moved_value_fails_with_its_name() {
        let want = json!({"L": {"bands_db": [0.0, 3.41]}});
        let mut d = Vec::new();
        compare("case", &json!({"L": {"bands_db": [0.0, 2.91]}}), &want, &mut d);
        assert_eq!(d, vec!["case.L.bands_db[1]: 2.91 vs 3.41".to_string()]);
        d.clear();
        compare("case", &json!({"L": {"bands_db": [0.0, 3.36]}}), &want, &mut d);
        assert!(d.is_empty(), "within 0.1 dB: {d:?}");
    }
}
