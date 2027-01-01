// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The POD-33's four reference tones. Each reference tone is its own generator with its own flow: reference 1 is
//! wbs-flow-ref-tone, references 2 … 4 are wbs-flow-ref-tone-2 … -4.
//!
//! Why: the user asked for it (user, 2026-12-09: "none of these should work in partnership with one another", "they
//! should start on").
//!
//! - Each reference tone plays its own setting. apps/patchbay's /api/test_tone {"ref": …} gives the setting through
//!   services::Mxl::set_reference_tone.
//! - A reference tone that is off is silent.
//! - All four start on: 1 kilohertz, −18 dBFS (decibels relative to full scale), stereo.
//! - The engine's tone worker (workers.rs) writes them on the MXL (Media eXchange Layer) clock: L on the odd channels (L C
//!   Ls), R on the even channels (R LFE (Low-Frequency Effects) Rs).

use serde_json::Value;
use std::sync::Mutex;
use wbs_generators::identity::{self, StereoIdentity};

/// The number of reference tones on the POD-33. Why: the flows, the switches and the tone worker count to it.
pub const REFERENCE_TONES: usize = 4;

/// Gives the flow id of reference tone `tone_index` (0 … 3). Why: the engine makes the flows with these ids.
pub fn flow_id(tone_index: usize) -> String {
    if tone_index == 0 { "wbs-flow-ref-tone".into() } else { format!("wbs-flow-ref-tone-{}", tone_index + 1) }
}

/// Gives the flow label of reference tone `tone_index` (0 … 3). Why: the router and the meters show it.
pub fn label(tone_index: usize) -> String {
    if tone_index == 0 { "Ward-Beck POD-33 Precision Tone Flow (Float32 5.1)".into() } else { format!("Ward-Beck POD-33 REF {} Tone Flow (Float32 5.1)", tone_index + 1) }
}

/// The setting of one reference tone, as /api/test_tone takes it. Why: each reference tone keeps its own setting.
#[derive(Clone, Debug, PartialEq)]
pub struct ToneSettings {
    pub frequency: f64,
    pub frequency_right: Option<f64>,
    pub level_decibels: f64,
    pub channel: String,
    pub beep_hertz: f64,
    pub beep_left: bool,
    pub pulses_per_second: f64,
    /// The stereo identity pattern (XTM (Ward-Beck XTM console) issue 434). With a pattern, the beeps and the pulses do nothing.
    pub identity: StereoIdentity,
}

impl Default for ToneSettings {
    /// Gives 1 kilohertz, −18 dBFS, stereo, no beep and no pulse. Why: each reference tone starts with this setting.
    fn default() -> Self {
        ToneSettings { frequency: 1000.0, frequency_right: None, level_decibels: -18.0, channel: "stereo".into(), beep_hertz: 0.0, beep_left: false, pulses_per_second: 0.0, identity: StereoIdentity::None }
    }
}

impl ToneSettings {
    /// Reads a setting from JSON (JavaScript Object Notation); the keys keep their wire names. A missing field takes its default. Why: /api/test_tone sends JSON.
    pub fn from_json(body: &Value) -> ToneSettings {
        let defaults = ToneSettings::default();
        let number_of = |key: &str| body.get(key).and_then(|value| value.as_f64());
        ToneSettings {
            frequency: number_of("freq").unwrap_or(defaults.frequency),
            frequency_right: number_of("freq_r").filter(|value| *value > 0.0),
            level_decibels: number_of("level_db").unwrap_or(defaults.level_decibels),
            channel: body.get("channel").and_then(|value| value.as_str()).unwrap_or("stereo").to_string(),
            beep_hertz: number_of("beep_hz").unwrap_or(0.0),
            beep_left: body.get("beep_left").and_then(|value| value.as_bool()).unwrap_or(false),
            pulses_per_second: number_of("pps").unwrap_or(0.0),
            identity: body.get("identity").and_then(|value| value.as_str()).and_then(StereoIdentity::from_word).unwrap_or_default(),
        }
    }
}

/// What each reference tone plays (None: off). Why: the API (Application Programming Interface) sets it, and the tone worker reads it.
static TONE_SETTINGS: Mutex<[Option<ToneSettings>; REFERENCE_TONES]> = Mutex::new([None, None, None, None]);
/// Sets all reference tones on at the first use. Why: "they should start on".
static STARTED: std::sync::Once = std::sync::Once::new();

/// Gives the settings of the reference tones, all on (default) at the first call. Why: the only access to
/// `TONE_SETTINGS`.
fn tone_settings() -> std::sync::MutexGuard<'static, [Option<ToneSettings>; REFERENCE_TONES]> {
    STARTED.call_once(|| {
        let mut settings = TONE_SETTINGS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        for slot in settings.iter_mut() { *slot = Some(ToneSettings::default()); }
    });
    TONE_SETTINGS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Gives true when reference tone `tone_index` is set to play (not off). Why: the devices list shows it.
pub fn is_on(tone_index: usize) -> bool {
    tone_settings().get(tone_index).is_some_and(Option::is_some)
}

/// Sets reference tone `tone_index` on (with its setting) or off (None). Why: services::Mxl::set_reference_tone calls it.
pub fn set(tone_index: usize, settings_body: Option<Value>) {
    if tone_index < REFERENCE_TONES { tone_settings()[tone_index] = settings_body.as_ref().map(ToneSettings::from_json); }
}

/// Fills L / R with the tone of `settings` under its identity pattern, from `count` (the sample count since 1970), and
/// gives the count after the block. The count goes back on the clock (`now`) after 2 milliseconds of drift.
///
/// Why separate: under a pattern the phase and the gaps come from the clock alone (wbs_generators::identity), so two
/// Taps and the listening stream agree.
fn fill_identity(settings: &ToneSettings, count: u64, now: u64, left: &mut [f64], right: &mut [f64]) -> u64 {
    let cycle = settings.identity.cycle_milliseconds() * 48;
    let mut count = identity::locked_count(count, now, cycle, 96);
    let amplitude = if settings.level_decibels <= -90.0 { 0.0 } else { 10f64.powf(settings.level_decibels / 20.0) };
    let pitches = (settings.frequency, settings.frequency_right.unwrap_or(settings.frequency));
    for (left_sample, right_sample) in left.iter_mut().zip(right.iter_mut()) {
        let (left_now, right_now) = identity::stereo_pair(settings.identity, count, 48000, pitches, amplitude);
        (*left_sample, *right_sample) = match settings.channel.as_str() {
            "left" => (left_now, 0.0),
            "right" => (0.0, right_now),
            "invert" => (left_now, -right_now),
            _ => (left_now, right_now),
        };
        count += 1;
    }
    count
}

/// The synthesizer of one reference tone: its phases, and the sample count from the UTC (Coordinated Universal Time)
/// second (beeps and pulses on the clock). Why: the tone worker keeps one synthesizer for each reference tone.
pub struct ToneGenerator { phase_left: f64, phase_right: f64, sample_count: u64, settings: Option<ToneSettings> }

impl Default for ToneGenerator {
    /// Gives a new synthesizer. Why: the same as `ToneGenerator::new`.
    fn default() -> ToneGenerator { ToneGenerator::new() }
}

impl ToneGenerator {
    /// Makes a synthesizer with zero phases and no setting. Why: the tone worker makes one for each reference tone.
    pub fn new() -> ToneGenerator { ToneGenerator { phase_left: 0.0, phase_right: 0.0, sample_count: 0, settings: None } }

    /// Fills L / R with the tone of reference tone `tone_index` (silence while it is off). Beeps and pulses stay on the UTC second.
    ///
    /// Why: the tone worker writes these samples into the reference tone's flow.
    pub fn fill(&mut self, tone_index: usize, left: &mut [f64], right: &mut [f64]) {
        let now = tone_settings()[tone_index].clone();
        self.fill_with(now, left, right);
    }

    /// The pattern that plays now. Why: under a pattern only L and R of the six channels carry the tone.
    pub fn identity(&self) -> StereoIdentity { self.settings.as_ref().map(|settings| settings.identity).unwrap_or_default() }

    /// Fills L / R with the tone of `now` (silence while it is None).
    ///
    /// Why: the OT157's flow (ot157.rs) plays its own setting with the same synthesizer.
    pub fn fill_with(&mut self, now: Option<ToneSettings>, left: &mut [f64], right: &mut [f64]) {
        if now != self.settings { self.settings = now; }
        let Some(settings) = self.settings.as_ref() else {
            left.iter_mut().for_each(|sample| *sample = 0.0);
            right.iter_mut().for_each(|sample| *sample = 0.0);
            return;
        };
        if settings.identity != StereoIdentity::None {
            self.sample_count = fill_identity(settings, self.sample_count, identity::clock_sample(48000), left, right);
            return;
        }
        if settings.beep_hertz > 0.0 || settings.pulses_per_second > 0.0 {
            // on the second of the clock again after 2 milliseconds of drift
            self.sample_count = identity::locked_count(self.sample_count, identity::clock_sample(48000) % 48000, 48000, 96);
        }
        let full_turn = std::f64::consts::TAU;
        let amplitude = if settings.level_decibels <= -90.0 { 0.0 } else { 10f64.powf(settings.level_decibels / 20.0) };
        let (step_left, step_right) = (full_turn * settings.frequency / 48000.0, full_turn * settings.frequency_right.unwrap_or(settings.frequency) / 48000.0);
        for sample_index in 0..left.len().min(right.len()) {
            let (mut left_sample, mut right_sample) = if settings.frequency > 0.0 { (amplitude * self.phase_left.sin(), amplitude * self.phase_right.sin()) } else { (0.0, 0.0) };
            let seconds = self.sample_count as f64 / 48000.0;
            if settings.pulses_per_second > 0.0 {
                let square = if (seconds * 400.0).fract() < 0.5 { amplitude } else { -amplitude };
                left_sample = square;
                if !settings.beep_left { right_sample = square; }
            }
            let off = if settings.pulses_per_second > 0.0 { (seconds * settings.pulses_per_second).fract() >= 0.010 * settings.pulses_per_second } else if settings.beep_hertz > 0.0 { (seconds * settings.beep_hertz).fract() >= 0.5 } else { false };
            if off {
                left_sample = 0.0;
                if !settings.beep_left { right_sample = 0.0; }
            }
            match settings.channel.as_str() {
                "left" => right_sample = 0.0,
                "right" => left_sample = 0.0,
                "invert" => right_sample = -right_sample,
                _ => {}
            }
            left[sample_index] = left_sample;
            right[sample_index] = right_sample;
            self.sample_count += 1;
            self.phase_left = (self.phase_left + step_left) % full_turn;
            self.phase_right = (self.phase_right + step_right) % full_turn;
        }
    }
}

/// The tests that switch a reference tone hold this lock. Why: the tones are one state of the process, and the tests run
/// at the same time.
#[cfg(test)]
pub(crate) static ONE_TONE_TEST: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// Checks that each reference tone plays its own setting. Why: the reference tones must not work together.
    #[test]
    fn each_reference_tone_its_own() {
        let _one = ONE_TONE_TEST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        set(1, Some(json!({"freq": 400, "level_db": -20})));
        set(2, None);
        let (mut left, mut right) = (vec![0.0; 4800], vec![0.0; 4800]);
        let mut generator = ToneGenerator::new();
        generator.fill(2, &mut left, &mut right);
        assert!(left.iter().all(|sample| *sample == 0.0), "REF 3 off: silence");
        generator = ToneGenerator::new();
        generator.fill(1, &mut left, &mut right);
        let peak = left.iter().fold(0f64, |peak_so_far, sample| peak_so_far.max(sample.abs()));
        assert!((peak - 0.1).abs() < 0.002, "REF 2 at -20 dBFS: {peak}");
        let mut first_generator = ToneGenerator::new();
        first_generator.fill(0, &mut left, &mut right);
        let first_peak = left.iter().fold(0f64, |peak_so_far, sample| peak_so_far.max(sample.abs()));
        assert!((first_peak - 0.1259).abs() < 0.002, "REF 1 untouched by REF 2: {first_peak}");
        // as at the start, for the next test
        set(1, Some(json!({})));
        set(2, Some(json!({})));
    }

    /// Checks the flow under a pattern: the gaps of the table, on the clock, and an old body with no pattern.
    #[test]
    fn a_pattern_gates_the_flow_on_the_clock() {
        let glits = ToneSettings::from_json(&json!({"freq": 1000, "level_db": -18, "identity": "glits", "beep_hz": 2, "beep_left": true, "pps": 10}));
        assert_eq!(glits.identity, StereoIdentity::Glits);
        let start = 1_800_000_000u64 * 48000; // a whole number of patterns since 1970
        let (mut left, mut right) = (vec![0.0; 4 * 48000], vec![0.0; 4 * 48000]);
        // the generator was far from the clock: it jumps to it, and the block ends one pattern later
        assert_eq!(fill_identity(&glits, 50_000, start, &mut left, &mut right), start + 4 * 48000);
        let silent = |samples: &[f64], from: usize, until: usize| samples[from * 48..until * 48].iter().all(|sample| *sample == 0.0);
        let sounds = |samples: &[f64], from: usize, until: usize| samples[from * 48..until * 48].iter().any(|sample| sample.abs() > 0.1);
        assert!(silent(&left, 0, 250) && sounds(&left, 250, 300) && sounds(&left, 500, 750) && sounds(&left, 1000, 1250), "the left is off one time; the beeps and pulses do nothing");
        assert!(sounds(&right, 0, 250) && silent(&right, 500, 750) && sounds(&right, 750, 1000) && silent(&right, 1000, 1250) && sounds(&right, 1250, 4000));
        // a generator within 2 milliseconds of the clock goes on from its own count
        assert_eq!(fill_identity(&glits, start + 50, start, &mut left[..10], &mut right[..10]), start + 60);
        // the channel word still acts
        let left_only = ToneSettings { channel: "left".into(), ..glits.clone() };
        fill_identity(&left_only, start, start, &mut left, &mut right);
        assert!(right.iter().all(|sample| *sample == 0.0) && sounds(&left, 250, 500));
        // an old body, and an unknown word that got past the API: no pattern, the tone as before
        assert_eq!(ToneSettings::from_json(&json!({"freq": 1000, "beep_hz": 2})).identity, StereoIdentity::None);
        assert_eq!(ToneSettings::from_json(&json!({"identity": "spoken"})).identity, StereoIdentity::None);
        let mut generator = ToneGenerator::new();
        generator.fill_with(Some(ToneSettings::default()), &mut left[..480], &mut right[..480]);
        assert_eq!(generator.identity(), StereoIdentity::None);
        assert!((left[12] - 10f64.powf(-18.0 / 20.0)).abs() < 1e-9, "1 kilohertz from phase 0: the peak at sample 12");
        generator.fill_with(Some(glits), &mut left[..480], &mut right[..480]);
        assert_eq!(generator.identity(), StereoIdentity::Glits);
    }
}
