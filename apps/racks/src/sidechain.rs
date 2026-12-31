// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The sidechain equaliser of a keyed module: two filter bands before its detector. The audio that passes through the
//! module never goes through them; they change only what the detector hears.
//!
//! The bands work on the KEY: the KEY flow, or, when the module keys from itself, a copy of its own programme with the
//! GAIN and DRIVE IN of the input stage, as the module's detector would have had it. They are RBJ (Robert
//! Bristow-Johnson) cookbook filters. A module without a KEY input has none.
//!
//! Why a separate file: the filters and their setting are one job, apart from the API (Application Programming
//! Interface) (lib.rs) and the audio thread (worker.rs). The XTM (Ward-Beck XTM console) draws the same filters
//! (src/modules/dynamics/sidechain.ts).

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::f64::consts::PI;
use wbs_rackio::{Buffers, MAXIMUM_CHANNELS};

/// The number of filter bands.
const BANDS: usize = 2;

/// The shape of one band.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Shape {
    #[default]
    Off,
    LowCut,
    LowShelf,
    Bell,
    HighShelf,
    HighCut,
}

/// One band as GET /api/racks shows it and racks.json keeps it.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Band {
    shape: Shape,
    #[serde(rename = "frequency_hz")]
    frequency_hertz: f32,
    #[serde(rename = "gain_db")]
    gain_decibels: f32,
    #[serde(rename = "q")]
    quality: f32,
}

/// The sidechain equaliser of a module: IN or OUT, and its bands.
#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Setting {
    pub(crate) on: bool,
    bands: [Band; BANDS],
}

impl Default for Setting {
    fn default() -> Setting {
        let band = |frequency_hertz| Band { shape: Shape::Off, frequency_hertz, gain_decibels: 0.0, quality: 0.7 };
        Setting { on: false, bands: [band(100.0), band(5000.0)] }
    }
}

impl Setting {
    /// Reads a setting and keeps its numbers inside their ranges.
    fn read(requested: &Value) -> Result<Setting, String> {
        let mut setting: Setting = serde_json::from_value(requested.clone()).map_err(|error| format!("sidechain: {error}"))?;
        for band in &mut setting.bands {
            band.frequency_hertz = band.frequency_hertz.clamp(20.0, 20_000.0);
            band.gain_decibels = band.gain_decibels.clamp(-18.0, 18.0);
            band.quality = band.quality.clamp(0.1, 10.0);
        }
        Ok(setting)
    }
}

/// A second-order filter: feed-forward and feed-back coefficients, the first feed-back one divided out.
#[derive(Clone, Copy)]
struct Filter {
    forward: [f32; 3],
    back: [f32; 2],
}

/// Gives the filter of `band` at `rate` samples each second; None for a band that is off.
fn design(band: Band, rate: u32) -> Option<Filter> {
    if band.shape == Shape::Off {
        return None;
    }
    let rate = f64::from(rate.max(1));
    let angle = 2.0 * PI * f64::from(band.frequency_hertz).min(rate * 0.45) / rate;
    let (cosine, alpha) = (angle.cos(), angle.sin() / (2.0 * f64::from(band.quality)));
    let amplitude = 10f64.powf(f64::from(band.gain_decibels) / 40.0);
    let slope = 2.0 * amplitude.sqrt() * alpha;
    let (more, less) = (amplitude + 1.0, amplitude - 1.0);
    let (forward, back) = match band.shape {
        Shape::Off => return None,
        Shape::LowCut => ([(1.0 + cosine) / 2.0, -(1.0 + cosine), (1.0 + cosine) / 2.0], [1.0 + alpha, -2.0 * cosine, 1.0 - alpha]),
        Shape::HighCut => ([(1.0 - cosine) / 2.0, 1.0 - cosine, (1.0 - cosine) / 2.0], [1.0 + alpha, -2.0 * cosine, 1.0 - alpha]),
        Shape::Bell => ([1.0 + alpha * amplitude, -2.0 * cosine, 1.0 - alpha * amplitude], [1.0 + alpha / amplitude, -2.0 * cosine, 1.0 - alpha / amplitude]),
        Shape::LowShelf => (
            [amplitude * (more - less * cosine + slope), 2.0 * amplitude * (less - more * cosine), amplitude * (more - less * cosine - slope)],
            [more + less * cosine + slope, -2.0 * (less + more * cosine), more + less * cosine - slope],
        ),
        Shape::HighShelf => (
            [amplitude * (more + less * cosine + slope), -2.0 * amplitude * (less + more * cosine), amplitude * (more + less * cosine - slope)],
            [more - less * cosine + slope, 2.0 * (less - more * cosine), more - less * cosine - slope],
        ),
    };
    Some(Filter { forward: forward.map(|term| (term / back[0]) as f32), back: [(back[1] / back[0]) as f32, (back[2] / back[0]) as f32] })
}

impl Filter {
    /// Filters one channel in place; `state` carries on to the next block.
    fn run(&self, samples: &mut [f32], state: &mut [f32; 2]) {
        for sample in samples {
            let input = *sample;
            let output = self.forward[0] * input + state[0];
            state[0] = self.forward[1] * input - self.back[0] * output + state[1];
            state[1] = self.forward[2] * input - self.back[1] * output;
            *sample = output;
        }
    }
}

/// The sidechain of one module: the setting, what the input stage does in front of the detector, and the filters.
///
/// Why: the audio thread must allocate nothing, so all of it is kept here from pass to pass.
pub(crate) struct Sidechain {
    pub(crate) setting: Setting,
    /// GAIN of the input stage, as a factor, and DRIVE IN as the steepness of its soft clip (0: none).
    front_gain: f32,
    front_steepness: f32,
    /// The setting and rate that `filters` were made for.
    made_for: Option<(Setting, u32)>,
    filters: [Option<Filter>; BANDS],
    states: [[[f32; 2]; BANDS]; MAXIMUM_CHANNELS],
}

impl Default for Sidechain {
    fn default() -> Sidechain {
        Sidechain { setting: Setting::default(), front_gain: 1.0, front_steepness: 0.0, made_for: None, filters: [None; BANDS], states: [[[0.0; 2]; BANDS]; MAXIMUM_CHANNELS] }
    }
}

impl Sidechain {
    /// Notes the input stage of the module's settings (pre_gain_db, pre_drive), as the input stage itself does it.
    pub(crate) fn heed(&mut self, settings: &Value) {
        let number = |key: &str| settings[key].as_f64().unwrap_or(0.0) as f32;
        self.front_gain = 10f32.powf(number("pre_gain_db") / 20.0);
        self.front_steepness = number("pre_drive") / 10.0;
    }

    /// Takes a saved or posted setting.
    pub(crate) fn take(&mut self, requested: &Value) -> Result<(), String> {
        self.setting = Setting::read(requested)?;
        Ok(())
    }

    /// Gives what the detector hears, in `buffer`: the KEY flow `keyed` or, with none, the programme behind the input
    /// stage; then the KEY level `key_decibels`; then the bands.
    pub(crate) fn feed<'buffer>(&mut self, rate: u32, key_decibels: f32, keyed: &[Vec<f32>], program: &[Vec<f32>], buffer: &'buffer mut Buffers<f32>) -> &'buffer [Vec<f32>] {
        if self.made_for != Some((self.setting, rate)) {
            self.filters = self.setting.bands.map(|band| design(band, rate));
            self.states = [[[0.0; 2]; BANDS]; MAXIMUM_CHANNELS];
            self.made_for = Some((self.setting, rate));
        }
        let is_own = keyed.is_empty();
        let heard = if is_own { program } else { keyed };
        let level = 10f32.powf(key_decibels / 20.0);
        let copies = buffer.silent(heard.len(), heard.first().map_or(0, Vec::len));
        for ((copy, channel), states) in copies.iter_mut().zip(heard).zip(&mut self.states) {
            copy.copy_from_slice(channel);
            if is_own {
                soft_clip(copy, self.front_gain, self.front_steepness);
            }
            copy.iter_mut().for_each(|sample| *sample *= level);
            for (filter, state) in self.filters.iter().zip(states) {
                if let Some(filter) = filter {
                    filter.run(copy, state);
                }
            }
        }
        copies
    }
}

/// The soft clip of DRIVE IN: tanh(k·x) / tanh(k), after GAIN (wbs-insert-dsp, the input stage of every insert).
fn soft_clip(samples: &mut [f32], gain: f32, steepness: f32) {
    let normaliser = if steepness > 0.0 { 1.0 / steepness.tanh() } else { 1.0 };
    for sample in samples {
        let gained = *sample * gain;
        *sample = if steepness > 0.0 { (steepness * gained).tanh() * normaliser } else { gained };
    }
}

/// Does the sidechain part of one POST /api/racks: a new setting, and the input stage when the settings changed.
///
/// A module with no KEY input has no sidechain: it says so.
pub(crate) fn post(module: &mut crate::Module, id: &str, fields: &Map<String, Value>) -> Result<(), String> {
    if let Some(requested) = fields.get("sidechain") {
        if !module.insert.dsp.keyed() {
            return Err(format!("{id} has no KEY input, so no sidechain"));
        }
        module.sidechain.take(requested).map_err(|error| format!("{id}: {error}"))?;
    }
    if fields.contains_key("settings") {
        module.sidechain.heed(&module.insert.dsp.settings());
    }
    Ok(())
}

#[cfg(test)]
#[path = "sidechain_tests.rs"]
mod tests;
