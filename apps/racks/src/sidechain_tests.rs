// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the sidechain equaliser (sidechain.rs): the response of its filters, what it takes, and that it changes
//! the detector and never the audio.

use super::{Setting, Sidechain};
use crate::Module;
use serde_json::{json, Map};
use wbs_rackio::Buffers;

const RATE: u32 = 48_000;

/// Gives one second of a sine of `frequency` hertz with a peak of 0.5.
fn sine(frequency: f32) -> Vec<f32> {
    (0..RATE).map(|sample| 0.5 * (std::f32::consts::TAU * frequency * sample as f32 / RATE as f32).sin()).collect()
}

/// Gives the decibels that `sidechain` adds to a sine of `frequency` hertz, after it has settled.
fn gain_at(sidechain: &mut Sidechain, frequency: f32) -> f32 {
    let program = vec![sine(frequency)];
    let mut buffer = Buffers::new(1);
    let heard = sidechain.feed(RATE, 0.0, &[], &program, &mut buffer);
    let peak = heard[0][RATE as usize / 2..].iter().fold(0.0f32, |most, sample| most.max(sample.abs()));
    20.0 * (peak / 0.5).log10()
}

/// Gives a sidechain that is IN with one band.
fn with_band(shape: &str, frequency: f32, gain: f32) -> Sidechain {
    let mut sidechain = Sidechain::default();
    let off = json!({"shape": "off", "frequency_hz": 100, "gain_db": 0, "q": 0.707});
    sidechain.take(&json!({"on": true, "bands": [{"shape": shape, "frequency_hz": frequency, "gain_db": gain, "q": 0.707}, off]})).expect("a setting");
    sidechain
}

#[test]
fn each_shape_filters_as_it_says() {
    let near = |got: f32, want: f32| assert!((got - want).abs() < 0.5, "{got} dB, not {want} dB");
    near(gain_at(&mut with_band("low_cut", 1000.0, 0.0), 1000.0), -3.0);
    assert!(gain_at(&mut with_band("low_cut", 1000.0, 0.0), 100.0) < -35.0);
    near(gain_at(&mut with_band("low_cut", 1000.0, 0.0), 10_000.0), 0.0);
    near(gain_at(&mut with_band("high_cut", 1000.0, 0.0), 1000.0), -3.0);
    near(gain_at(&mut with_band("bell", 1000.0, 12.0), 1000.0), 12.0);
    near(gain_at(&mut with_band("low_shelf", 1000.0, -12.0), 40.0), -12.0);
    near(gain_at(&mut with_band("high_shelf", 1000.0, 9.0), 15_000.0), 9.0);
    near(gain_at(&mut with_band("off", 1000.0, 9.0), 1000.0), 0.0);
}

#[test]
fn own_programme_goes_through_the_input_stage_and_a_key_flow_does_not() {
    let mut sidechain = with_band("off", 100.0, 0.0);
    sidechain.heed(&json!({"pre_gain_db": 6.0, "pre_drive": 0.0}));
    let program = vec![vec![0.25f32; 8]];
    let mut buffer = Buffers::new(1);
    let own = sidechain.feed(RATE, 0.0, &[], &program, &mut buffer)[0][0];
    assert!((own - 0.25 * 1.995_262).abs() < 1e-4, "{own}");
    let key = vec![vec![0.1f32; 8]];
    let heard = sidechain.feed(RATE, 6.0, &key, &program, &mut buffer)[0][0];
    assert!((heard - 0.1 * 1.995_262).abs() < 1e-4, "{heard}");
}

#[test]
fn numbers_are_kept_in_range_and_a_wrong_setting_is_refused() {
    let band = json!({"shape": "bell", "frequency_hz": 1.0e9, "gain_db": 99, "q": 0});
    let setting = Setting::read(&json!({"on": true, "bands": [band, band]})).expect("a setting");
    assert_eq!((setting.bands[0].frequency_hertz, setting.bands[0].gain_decibels, setting.bands[0].quality), (20_000.0, 18.0, 0.1));
    assert!(Setting::read(&json!({"on": true, "bands": [band]})).is_err());
    assert!(Setting::read(&json!({"on": "yes"})).is_err());
}

/// The programme behind the module is the same with and without the sidechain while the module takes nothing off, and the
/// filter decides what the detector sees: a low cut takes a low tone away from the compressor.
#[test]
fn the_sidechain_changes_the_detector_and_never_the_audio() {
    let run = |level: f32, sidechain: Option<serde_json::Value>| {
        let settings = json!({"comp_thld_db": -20, "slope": 10});
        let mut module = Module::new("M466C.950").expect("a model");
        let mut fields = Map::new();
        fields.insert("settings".into(), settings.clone());
        module.insert.dsp.set(settings.as_object().expect("settings")).expect("taken");
        if let Some(sidechain) = sidechain {
            fields.insert("sidechain".into(), sidechain);
        }
        super::post(&mut module, "M466C.950", &fields).expect("taken");
        let program = vec![sine(100.0).into_iter().map(|sample| sample * level).collect::<Vec<_>>()];
        let mut buffer = Buffers::new(1);
        let keyed: Vec<Vec<f32>> = if module.sidechain.setting.on { module.sidechain.feed(RATE, 0.0, &[], &program, &mut buffer).to_vec() } else { Vec::new() };
        let mut audio = program[0].clone();
        let keys: Vec<&[f32]> = keyed.iter().map(Vec::as_slice).collect();
        module.insert.dsp.process_keyed(RATE, &mut [&mut audio], &keys);
        (audio, module.insert.dsp.meters()["comp_gr_db"].as_f64().expect("a meter"))
    };
    let low_cut = json!({"on": true, "bands": [{"shape": "low_cut", "frequency_hz": 2000, "gain_db": 0, "q": 0.7}, {"shape": "off", "frequency_hz": 100, "gain_db": 0, "q": 0.7}]});
    let (_, without) = run(1.0, None);
    let (_, filtered) = run(1.0, Some(low_cut.clone()));
    assert!(without > 6.0 && filtered < 0.5, "gain reduction {without} dB without, {filtered} dB with the low cut");
    // a level under the threshold: the module takes nothing off, so the audio is the programme either way
    let (plain, _) = run(0.01, None);
    let (with_cut, _) = run(0.01, Some(low_cut));
    assert_eq!(plain, with_cut, "the audio does not pass through the sidechain filters");
}

#[test]
fn a_module_with_no_key_has_no_sidechain() {
    let mut module = Module::new("M406B.950").expect("a model");
    let mut fields = Map::new();
    fields.insert("sidechain".into(), json!(Setting::default()));
    assert!(super::post(&mut module, "M406B.950", &fields).is_err());
}
