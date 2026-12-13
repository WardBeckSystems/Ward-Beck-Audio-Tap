// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Golden files of the router's sum (`mix_block`): fixed routes, test signals in, the outputs compared to the ones
//! stored in `tests/golden/<case>.json` (XTM #24, "Test depth"). The measures and tolerances are wbs-golden's.
//!
//! The cases:
//! - `two-to-one`: two mono inputs onto one output, the second 6 dB down;
//! - `surround-plus-stereo`: a 5.1 input (each channel lower than the one before) and a stereo input onto one output.
//!   The output is 6 channels wide (its widest input); the stereo adds on channels 1 and 2. The router does not fold.
//!
//! A meant change of the sound: `WBS_GOLDEN_BLESS=1 cargo test -p wbs-router --test golden`, then commit the files.

use serde_json::{json, Value};
use std::path::PathBuf;
use wbs_golden::{check, impulse, impulse_report, in_blocks, staircase, steps_report};
use wbs_router::mix_block;

/// One input of a case: the gain of each of its channels (its width is the number of gains).
type Input = Vec<f64>;

/// Gives the routes of each case. Why: one list for the golden test and the check that each case is different.
fn cases() -> Vec<(&'static str, Vec<Input>)> {
    vec![
        ("two-to-one", vec![vec![1.0], vec![0.5]]),
        ("surround-plus-stereo", vec![vec![1.0, 0.8, 0.6, 0.4, 0.3, 0.2], vec![0.5, 0.25]]),
    ]
}

/// Runs `x` through the router in 256-frame blocks, each input channel `x` times its gain. Why: one case, one signal.
fn run(inputs: &[Input], x: &[f64]) -> Vec<Vec<f64>> {
    let width = inputs.iter().map(Vec::len).max().unwrap_or(1);
    let mut out = vec![Vec::with_capacity(x.len()); width];
    in_blocks(x.len(), |a, b| {
        let blocks: Vec<Vec<Vec<f32>>> = inputs.iter().map(|g| g.iter().map(|k| x[a..b].iter().map(|v| (v * k) as f32).collect()).collect()).collect();
        for (o, c) in out.iter_mut().zip(mix_block(&blocks, width, b - a)) {
            o.extend(c);
        }
    });
    out
}

/// Gives the report of one case: its routes, its impulse response and its steps.
fn report(inputs: &[Input]) -> Value {
    let width = inputs.iter().map(Vec::len).max().unwrap_or(1);
    let names: Vec<String> = (1..=width).map(|c| format!("ch{c}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    json!({"inputs": inputs, "impulse": impulse_report(&run(inputs, &impulse()), &names), "steps": steps_report(&run(inputs, &staircase()))})
}

/// Checks each case against its golden file.
#[test]
fn every_route_matches_its_golden_file() {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/golden");
    let mut failures = Vec::new();
    for (name, inputs) in cases() {
        failures.extend(check(&dir, name, &report(&inputs), &report(&inputs), "wbs-router"));
    }
    assert!(failures.is_empty(), "golden files:\n  {}", failures.join("\n  "));
}

/// Checks the sum itself, apart from the files: a narrow input on the first channels, the sum at unity.
#[test]
fn the_sum_is_at_unity_on_the_first_channels() {
    let out = mix_block(&[vec![vec![0.25; 4], vec![0.5; 4]], vec![vec![0.5; 4]]], 2, 4);
    assert_eq!(out, vec![vec![0.75; 4], vec![0.5; 4]]);
    assert_eq!(mix_block(&[], 3, 2), vec![vec![0.0; 2]; 3], "no input: silence, as wide as asked");
}
