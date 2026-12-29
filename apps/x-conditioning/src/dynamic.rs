// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! DYNAMIC RANGE 1-2: conversion between SDR (Standard Dynamic Range) and HDR (High Dynamic Range) of an MXL (Media
//! eXchange Layer) video flow (XTM.WBSps.ca#273).
//!
//! Each unit is one child program (converter.rs, watched by pipeline.rs). dynamic_range.rs says whether an input is
//! converted or passed untouched with a warning; tables.rs makes the look-up tables.
//!
//! API (Application Programming Interface):
//! - GET  /api/conditioning/dynamic_range: the units, the presets, the sources and the alignment figure
//! - POST /api/conditioning/dynamic_range: {"unit": "dr1", "set": {…}} | {"unit": "dr1", "store": 1} |
//!   {"unit": "dr1", "recall": 1}
//!
//! `alignment_milliseconds` is what GANGED DELAY's ALIGNMENT 3 follows (XTM.WBSps.ca#274): the measured latency of the
//! engaged units that convert; 0 when none does; null before any unit has a source. The settings are saved in
//! dynamic_range.json beside the Tap log.

use crate::converter::{Job, TableJob};
use crate::dynamic_range::{alignment_milliseconds, decide, Action, Direction, TransferFunction, Warning};
use crate::pipeline::{self, Flow, Runner};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

/// The number of converter units.
pub const UNITS: usize = 2;
/// The number of presets, shared by the units.
pub const PRESETS: usize = 6;
/// The direction keys: what comes in and what goes out.
pub const DIRECTIONS: &[&str] = &["HDR>SDR", "SDR>PQ", "SDR>HLG"];
/// The table ring, by the report of the ITU (International Telecommunication Union) each follows.
pub const TABLES: &[&str] = &["BT.2390", "BT.2408"];
/// The output flow of each unit.
pub const OUTPUT_FLOWS: [&str; UNITS] = ["57425343-4452-4000-8000-000000000001", "57425343-4452-4000-8000-000000000002"];
/// The ranges of the controls: gain in decibels, the knee, and the peak of an HDR input in cd/m².
pub const GAIN: (f64, f64) = (-12.0, 12.0);
pub const KNEE: (f64, f64) = (0.5, 2.0);
pub const PEAK: (f64, f64) = (400.0, 4000.0);

/// What a unit does to its picture. Why: a preset stores exactly this.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Choice {
    pub direction: String,
    pub table: String,
    pub gain: f64,
    pub knee: f64,
    pub peak: f64,
}

impl Default for Choice {
    fn default() -> Self {
        Choice { direction: "HDR>SDR".into(), table: "BT.2390".into(), gain: 0.0, knee: 0.5, peak: 1000.0 }
    }
}

/// One unit's settings.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Unit {
    /// The identifier of the input flow; empty when none is chosen.
    pub input: String,
    pub engaged: bool,
    pub choice: Choice,
}

/// What is saved.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub units: Vec<Unit>,
    pub presets: Vec<Option<Choice>>,
}

impl Default for Settings {
    fn default() -> Self {
        Settings { units: vec![Unit::default(); UNITS], presets: vec![None; PRESETS] }
    }
}

/// The controls a POST may set.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UnitSet {
    pub input: Option<String>,
    pub engaged: Option<bool>,
    pub direction: Option<String>,
    pub table: Option<String>,
    pub gain: Option<f64>,
    pub knee: Option<f64>,
    pub peak: Option<f64>,
}

/// The body of a POST.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DynamicPost {
    pub unit: String,
    pub set: Option<UnitSet>,
    pub store: Option<usize>,
    pub recall: Option<usize>,
}

/// Reads a POST body whole, before anything changes; gives the unit's position too. Errors: the field that is wrong.
pub fn parse(body: &Value) -> Result<(DynamicPost, usize), String> {
    let body: DynamicPost = serde_json::from_value(body.clone()).map_err(|error| error.to_string())?;
    let position = (0..UNITS).find(|position| body.unit == format!("dr{}", position + 1)).ok_or(format!("unit: {} is not dr1 | dr2", body.unit))?;
    for (name, number) in [("store", body.store), ("recall", body.recall)] {
        if number.is_some_and(|number| !(1..=PRESETS).contains(&number)) {
            return Err(format!("{name}: not a preset from 1 to {PRESETS}"));
        }
    }
    if let Some(set) = &body.set {
        for (name, picked, list) in [("direction", &set.direction, DIRECTIONS), ("table", &set.table, TABLES)] {
            if let Some(picked) = picked.as_deref().filter(|picked| !list.contains(picked)) {
                return Err(format!("{name}: {picked} is not {}", list.join(" | ")));
            }
        }
    }
    Ok((body, position))
}

/// Sets the controls of one unit, each held in its range.
fn set_choice(choice: &mut Choice, set: &UnitSet) {
    let held = |value: Option<f64>, range: (f64, f64), now: f64| value.filter(|value| value.is_finite()).map_or(now, |value| value.clamp(range.0, range.1));
    if let Some(direction) = &set.direction {
        choice.direction = direction.clone();
    }
    if let Some(table) = &set.table {
        choice.table = table.clone();
    }
    choice.gain = held(set.gain, GAIN, choice.gain);
    choice.knee = held(set.knee, KNEE, choice.knee);
    choice.peak = held(set.peak, PEAK, choice.peak);
}

fn direction_of(name: &str) -> Direction {
    match name {
        "SDR>PQ" => Direction::StandardToPerceptualQuantizer,
        "SDR>HLG" => Direction::StandardToHybridLogGamma,
        _ => Direction::HighToStandard,
    }
}

fn name_of(coding: TransferFunction) -> &'static str {
    match coding {
        TransferFunction::Sdr => "SDR",
        TransferFunction::Pq => "PQ",
        TransferFunction::Hlg => "HLG",
    }
}

/// What a warning says on the face.
fn words(warning: Warning) -> &'static str {
    match warning {
        Warning::AlreadyConverted => "ALREADY CONVERTED: PASSED UNTOUCHED",
        Warning::OtherHighDynamicRange => "OTHER HDR CODING: PASSED UNTOUCHED",
        Warning::UnknownInput => "UNKNOWN INPUT: PASSED UNTOUCHED",
    }
}

/// The job of one unit's converter. Errors: why this source cannot be taken.
pub fn job(position: usize, unit: &Unit, source: &Flow) -> Result<Job, String> {
    source.check_picture()?;
    let input = TransferFunction::from_name(&source.transfer_characteristic);
    let direction = direction_of(&unit.choice.direction);
    let converts = decide(input, direction).action == Action::Convert;
    // A bypassed picture keeps the name of its own coding.
    let output = if converts { name_of(direction.output()).to_string() } else { source.transfer_characteristic.clone() };
    let colorspace = if output == "SDR" { "BT709" } else { "BT2020" };
    let choice = &unit.choice;
    Ok(Job {
        domain: source.domain.display().to_string(),
        input_flow: source.flow_id.clone(),
        output_flow: OUTPUT_FLOWS[position].into(),
        label: format!("{} DYNAMIC RANGE {}", source.label, position + 1),
        transfer_characteristic: output.clone(),
        colorspace: colorspace.into(),
        table: converts.then(|| TableJob { input: source.transfer_characteristic.clone(), output, table: choice.table.clone(), gain: choice.gain, knee: choice.knee, peak: choice.peak }),
    })
}

/// The words the converter is started with.
fn arguments(job: &Job) -> Vec<String> {
    vec!["--convert-dynamic-range".into(), serde_json::to_string(job).unwrap_or_default()]
}

/// The running engine: the settings, one runner for each unit and the flows last seen.
struct Engine {
    settings: Settings,
    runners: Vec<Runner>,
    flows: Vec<Flow>,
}

fn state() -> MutexGuard<'static, Engine> {
    static ENGINE: OnceLock<Mutex<Engine>> = OnceLock::new();
    ENGINE
        .get_or_init(|| {
            let mut settings: Settings = pipeline::load("dynamic_range.json");
            settings.units.resize(UNITS, Unit::default());
            settings.presets.resize(PRESETS, None);
            let runners = (0..UNITS).map(|position| Runner::own_program(&format!("dynamic-range-dr{}", position + 1), OUTPUT_FLOWS[position])).collect();
            Mutex::new(Engine { settings, runners, flows: pipeline::flows() })
        })
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn source_of<'a>(flows: &'a [Flow], unit: &Unit) -> Option<&'a Flow> {
    flows.iter().find(|flow| flow.flow_id == unit.input)
}

/// The figure GANGED DELAY follows. Each unit: engaged, converting, and its measured latency.
fn alignment(any_source: bool, units: &[(bool, bool, Option<f64>)]) -> Option<f64> {
    any_source.then(|| {
        units.iter().filter(|unit| unit.0).map(|unit| alignment_milliseconds(if unit.1 { Action::Convert } else { Action::Bypass }, unit.2.unwrap_or(0.0))).fold(0.0, f64::max)
    })
}

fn reply(engine: &Engine) -> Value {
    let mut figures = Vec::new();
    let units: Vec<Value> = engine
        .settings
        .units
        .iter()
        .enumerate()
        .map(|(position, unit)| {
            let source = source_of(&engine.flows, unit);
            let runner = &engine.runners[position];
            let input = source.and_then(|source| TransferFunction::from_name(&source.transfer_characteristic));
            let decision = source.map(|_| decide(input, direction_of(&unit.choice.direction)));
            let converts = decision.is_some_and(|decision| decision.action == Action::Convert);
            let latency = runner.latency_milliseconds();
            figures.push((unit.engaged, converts, latency));
            let fault = match (unit.engaged, source) {
                (false, _) => String::new(),
                (true, None) => "NO SOURCE".into(),
                (true, Some(source)) => source.check_picture().err().unwrap_or_else(|| runner.fault()),
            };
            json!({
                "name": format!("DYNAMIC RANGE {}", position + 1),
                "input": unit.input,
                "engaged": unit.engaged,
                "direction": unit.choice.direction,
                "table": unit.choice.table,
                "gain": unit.choice.gain,
                "knee": unit.choice.knee,
                "peak": unit.choice.peak,
                "source": source.map(Flow::describe),
                "output_flow": OUTPUT_FLOWS[position],
                "converting": unit.engaged && converts,
                "warning": decision.and_then(|decision| decision.warning).map(words).unwrap_or(""),
                "running": runner.running(),
                "latency_milliseconds": latency,
                "fault": fault,
            })
        })
        .collect();
    json!({
        "units": units,
        "presets": engine.settings.presets,
        "sources": engine.flows.iter().filter(|flow| flow.check_picture().is_ok() && !crate::scaler::between_stages(&flow.flow_id)).map(Flow::describe).collect::<Vec<_>>(),
        "directions": DIRECTIONS,
        "tables": TABLES,
        "alignment_milliseconds": alignment(engine.settings.units.iter().any(|unit| !unit.input.is_empty()), &figures),
    })
}

/// Gives GET /api/conditioning/dynamic_range.
pub fn status() -> Value {
    reply(&state())
}

/// Applies POST /api/conditioning/dynamic_range, saves, gives the new GET reply.
pub fn post(body: &Value) -> Result<Value, String> {
    let (body, position) = parse(body)?;
    let flows = pipeline::flows();
    let mut engine = state();
    engine.flows = flows;
    if let Some(number) = body.recall {
        engine.settings.units[position].choice = engine.settings.presets[number - 1].clone().ok_or(format!("recall: preset {number} is empty"))?;
    }
    if let Some(set) = &body.set {
        if let Some(input) = &set.input {
            if input == OUTPUT_FLOWS[position] {
                return Err("input: a converter cannot read its own output".into());
            }
            engine.settings.units[position].input = input.clone();
        }
        let unit = &mut engine.settings.units[position];
        set_choice(&mut unit.choice, set);
        unit.engaged = set.engaged.unwrap_or(unit.engaged);
    }
    if let Some(number) = body.store {
        engine.settings.presets[number - 1] = Some(engine.settings.units[position].choice.clone());
    }
    pipeline::save("dynamic_range.json", &engine.settings);
    Ok(reply(&engine))
}

/// Starts the thread that runs the converters. A second call does nothing.
pub fn start() {
    static STARTED: OnceLock<()> = OnceLock::new();
    if STARTED.set(()).is_err() {
        return;
    }
    wbs_plugin::spawn_named("cond-range", || loop {
        let flows = pipeline::flows();
        {
            let mut engine = state();
            engine.flows = flows;
            for position in 0..UNITS {
                let unit = engine.settings.units[position].clone();
                let source = source_of(&engine.flows, &unit).filter(|_| unit.engaged).cloned();
                let wanted = source.as_ref().and_then(|source| job(position, &unit, source).ok()).map(|job| arguments(&job));
                engine.runners[position].tick(wanted, source.as_ref());
            }
        }
        std::thread::sleep(Duration::from_millis(500));
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crop::Raster;

    fn source(coding: &str) -> Flow {
        Flow { transfer_characteristic: coding.into(), ..Flow::test_picture("aaaaaaaa-0000-4000-8000-000000000000", Raster { width: 1920, height: 1080 }) }
    }

    #[test]
    fn a_fitting_input_gets_a_table_and_another_passes_untouched() {
        let unit = Unit { input: "x".into(), engaged: true, choice: Choice::default() };
        let down = job(0, &unit, &source("PQ")).expect("a job");
        assert_eq!((down.transfer_characteristic.as_str(), down.colorspace.as_str()), ("SDR", "BT709"));
        assert_eq!(down.table.map(|table| table.input), Some("PQ".into()));
        let passed = job(0, &unit, &source("SDR")).expect("a job");
        assert_eq!((passed.transfer_characteristic.as_str(), passed.table), ("SDR", None));
    }

    #[test]
    fn controls_stay_in_range_and_wrong_bodies_are_refused() {
        let mut choice = Choice::default();
        set_choice(&mut choice, &UnitSet { gain: Some(40.0), knee: Some(0.0), peak: Some(f64::NAN), ..Default::default() });
        assert_eq!((choice.gain, choice.knee, choice.peak), (12.0, 0.5, 1000.0));
        assert!(parse(&json!({"unit": "dr3"})).is_err());
        assert!(parse(&json!({"unit": "dr1", "set": {"direction": "HDR>HDR"}})).is_err());
        assert!(parse(&json!({"unit": "dr1", "store": 0})).is_err());
    }

    #[test]
    fn only_a_converting_unit_delays_the_audio() {
        assert_eq!(alignment(false, &[]), None);
        assert_eq!(alignment(true, &[(true, false, Some(30.0)), (false, true, Some(50.0))]), Some(0.0));
        assert_eq!(alignment(true, &[(true, true, Some(30.0))]), Some(30.0));
    }
}
