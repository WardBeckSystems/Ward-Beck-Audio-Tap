// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The settings of the CONDITIONING bucket: two FRAME SYNCs, two COLOUR CORRECTs (each a channel of the
//! mxl-color-corrector), one FRAME RATE (the mxl-frame-rate-converter), and where those two functions answer.
//!
//! Why a separate file: the settings and their limits are one job, apart from the API (Application Programming Interface) (lib.rs) and from what is sent
//! (engine.rs). FRAME SYNC's controls are SPOG (Like.audio SPOG) signal-conditioner's (bypass, reference, delay_ms, gain, black, sat,
//! hue); COLOUR CORRECT's and FRAME RATE's are the functions' own (their READMEs, 1.x).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The FRAME SYNCs of the bucket. Why: 2 × 2 units, then 2 × 2 COLOUR CORRECT and the 2-unit FRAME RATE: ten wide.
pub const FRAME_SYNC_UNITS: usize = 2;
/// The COLOUR CORRECTs of the bucket.
pub const CC_UNITS: usize = 2;

/// One number control: key, label, range, default, unit, step. Why: the parameters, the clamp and the face share it.
#[derive(Clone, Copy, Debug)]
pub struct Control {
    pub key: &'static str,
    pub label: &'static str,
    pub minimum: f64,
    pub maximum: f64,
    pub default: f64,
    pub unit: &'static str,
    pub step: f64,
}

/// FRAME SYNC's numbers (SPOG signal-conditioner's ranges). Why: one table for the parameters and the clamp.
pub const FRAME_SYNC_CONTROLS: &[Control] = &[
    Control { key: "delay_ms", label: "DELAY", minimum: 0.0, maximum: 1000.0, default: 0.0, unit: "ms", step: 1.0 },
    Control { key: "gain", label: "GAIN", minimum: 50.0, maximum: 150.0, default: 100.0, unit: "%", step: 0.5 },
    Control { key: "black", label: "BLACK", minimum: -50.0, maximum: 50.0, default: 0.0, unit: "%", step: 0.5 },
    Control { key: "sat", label: "SAT", minimum: 0.0, maximum: 200.0, default: 100.0, unit: "%", step: 1.0 },
    Control { key: "hue", label: "HUE", minimum: -180.0, maximum: 180.0, default: 0.0, unit: "°", step: 1.0 },
];
/// COLOUR CORRECT's numbers (the corrector's `gain`, `pedestal`, `saturation` ranges).
pub const CC_CONTROLS: &[Control] = &[
    Control { key: "gain", label: "GAIN", minimum: 0.0, maximum: 200.0, default: 100.0, unit: "%", step: 0.5 },
    Control { key: "pedestal", label: "PEDESTAL", minimum: -100.0, maximum: 100.0, default: 0.0, unit: "%", step: 0.5 },
    Control { key: "saturation", label: "SATURATION", minimum: 0.0, maximum: 200.0, default: 100.0, unit: "%", step: 1.0 },
];
/// FRAME RATE's delay D (FRC_DELAY_MS, 40-200 milliseconds, applies at the converter's restart).
pub const FRAME_RATE_CONVERTER_DELAY: Control = Control { key: "delay_ms", label: "DELAY", minimum: 40.0, maximum: 200.0, default: 50.0, unit: "ms", step: 1.0 };

/// FRAME SYNC's REFERENCE ring. Why: SPOG signal-conditioner's house / input / free-run.
pub const REFERENCES: &[&str] = &["house", "input", "freerun"];
/// The corrector's clip modes (`clip`).
pub const CLIPS: &[&str] = &["legal", "extended", "off"];
/// The corrector's CPU (Central Processing Unit) code (CC_SIMD, at its start).
pub const SIMDS: &[&str] = &["auto", "avx512", "avx512vl", "avx2", "scalar"];
/// The converter's output rates (FRC_OUTPUT_RATE, at its restart).
pub const RATES: &[&str] = &["23.98", "24", "25", "29.97", "30", "50", "59.94", "60"];
/// The converter's modes (FRC_MODE, at once).
pub const MODES: &[&str] = &["motion", "blend", "nearest"];

/// Gives the control `key` of `table`.
pub fn control(table: &'static [Control], key: &str) -> Option<&'static Control> {
    table.iter().find(|control| control.key == key)
}
/// Clamps `value` to control `control` (a non-number gives its default).
pub fn clamp(control: &Control, value: f64) -> f64 {
    if value.is_finite() { value.clamp(control.minimum, control.maximum) } else { control.default }
}

/// One FRAME SYNC. Why: it conditions one remote feed on one corrector channel.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FrameSync {
    /// the yellow user label (8 characters)
    pub name: String,
    /// the corrector's channel (1-16)
    pub cc_channel: u32,
    pub bypass: bool,
    /// house | input | freerun
    pub reference: String,
    #[serde(rename = "delay_ms")]
    pub delay_milliseconds: f64,
    pub gain: f64,
    pub black: f64,
    pub sat: f64,
    pub hue: f64,
}

impl FrameSync {
    /// The FRAME SYNC on channel `channel`, everything at unity. Why: the defaults.
    pub fn on(channel: u32) -> FrameSync {
        FrameSync { name: String::new(), cc_channel: channel, bypass: false, reference: "house".into(), delay_milliseconds: 0.0, gain: 100.0, black: 0.0, sat: 100.0, hue: 0.0 }
    }
    /// Sets number `key`, clamped. Gives false for an unknown key.
    pub fn set(&mut self, key: &str, value: f64) -> bool {
        let Some(control) = control(FRAME_SYNC_CONTROLS, key) else { return false };
        let value = clamp(control, value);
        match key {
            "delay_ms" => self.delay_milliseconds = value,
            "gain" => self.gain = value,
            "black" => self.black = value,
            "sat" => self.sat = value,
            _ => self.hue = value,
        }
        true
    }
}
impl Default for FrameSync {
    fn default() -> Self {
        FrameSync::on(1)
    }
}

/// One COLOUR CORRECT. Why: the corrector's own controls on one channel.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct ColourCorrect {
    pub name: String,
    pub cc_channel: u32,
    pub bypass: bool,
    pub gain: f64,
    pub pedestal: f64,
    pub saturation: f64,
    /// RED gamut clip
    pub gamut_clip: bool,
    /// legal | extended | off
    pub clip: String,
}

impl ColourCorrect {
    /// The COLOUR CORRECT on channel `channel`, at unity. Why: the defaults.
    pub fn on(channel: u32) -> ColourCorrect {
        ColourCorrect { name: String::new(), cc_channel: channel, bypass: false, gain: 100.0, pedestal: 0.0, saturation: 100.0, gamut_clip: false, clip: "legal".into() }
    }
    /// Sets number `key`, clamped. Gives false for an unknown key.
    pub fn set(&mut self, key: &str, value: f64) -> bool {
        let Some(control) = control(CC_CONTROLS, key) else { return false };
        let value = clamp(control, value);
        match key {
            "gain" => self.gain = value,
            "pedestal" => self.pedestal = value,
            _ => self.saturation = value,
        }
        true
    }
}
impl Default for ColourCorrect {
    fn default() -> Self {
        ColourCorrect::on(3)
    }
}

/// The FRAME RATE. Why: the converter's three settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct FrameRate {
    pub name: String,
    /// FRC_OUTPUT_RATE (restart)
    pub rate: String,
    /// FRC_MODE (at once)
    pub mode: String,
    /// FRC_DELAY_MS (restart)
    #[serde(rename = "delay_ms")]
    pub delay_milliseconds: f64,
}
impl Default for FrameRate {
    fn default() -> Self {
        FrameRate { name: String::new(), rate: "50".into(), mode: "motion".into(), delay_milliseconds: FRAME_RATE_CONVERTER_DELAY.default }
    }
}

/// Where the two functions answer, and what the corrector should start with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Links {
    /// the corrector's base address (WEB_PORT 8140)
    pub cc: String,
    /// the converter's base address (WEB_PORT 8200)
    #[serde(rename = "frc")]
    pub frame_rate_converter: String,
    /// CC_SIMD wanted at the corrector's next start
    pub simd: String,
}
impl Default for Links {
    fn default() -> Self {
        Links { cc: "http://127.0.0.1:8140".into(), frame_rate_converter: "http://127.0.0.1:8200".into(), simd: "auto".into() }
    }
}

/// The whole bucket's settings. Why: one state, saved in conditioning.json.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    #[serde(rename = "fs")]
    pub frame_syncs: Vec<FrameSync>,
    pub cc: Vec<ColourCorrect>,
    #[serde(rename = "frc")]
    pub frame_rate_converter: FrameRate,
    pub links: Links,
}
impl Default for Settings {
    fn default() -> Self {
        Settings {
            frame_syncs: (0..FRAME_SYNC_UNITS).map(|index| FrameSync::on(index as u32 + 1)).collect(),
            cc: (0..CC_UNITS).map(|index| ColourCorrect::on((FRAME_SYNC_UNITS + index) as u32 + 1)).collect(),
            frame_rate_converter: FrameRate::default(),
            links: Links::default(),
        }
    }
}

impl Settings {
    /// Makes a loaded state whole and in range. Why: an old or hand-edited file must not panic an index.
    pub fn mend(&mut self) {
        let defaults = Settings::default();
        self.frame_syncs.truncate(FRAME_SYNC_UNITS);
        while self.frame_syncs.len() < FRAME_SYNC_UNITS {
            self.frame_syncs.push(defaults.frame_syncs[self.frame_syncs.len()].clone());
        }
        self.cc.truncate(CC_UNITS);
        while self.cc.len() < CC_UNITS {
            self.cc.push(defaults.cc[self.cc.len()].clone());
        }
        for frame_sync in &mut self.frame_syncs {
            for control in FRAME_SYNC_CONTROLS {
                let value = match control.key { "delay_ms" => frame_sync.delay_milliseconds, "gain" => frame_sync.gain, "black" => frame_sync.black, "sat" => frame_sync.sat, _ => frame_sync.hue };
                frame_sync.set(control.key, value);
            }
            if !REFERENCES.contains(&frame_sync.reference.as_str()) {
                frame_sync.reference = "house".into();
            }
            frame_sync.cc_channel = frame_sync.cc_channel.clamp(1, 16);
            frame_sync.name = clean_name(&frame_sync.name);
        }
        for colour_correct in &mut self.cc {
            for control in CC_CONTROLS {
                let value = match control.key { "gain" => colour_correct.gain, "pedestal" => colour_correct.pedestal, _ => colour_correct.saturation };
                colour_correct.set(control.key, value);
            }
            if !CLIPS.contains(&colour_correct.clip.as_str()) {
                colour_correct.clip = "legal".into();
            }
            colour_correct.cc_channel = colour_correct.cc_channel.clamp(1, 16);
            colour_correct.name = clean_name(&colour_correct.name);
        }
        if !RATES.contains(&self.frame_rate_converter.rate.as_str()) {
            self.frame_rate_converter.rate = "50".into();
        }
        if !MODES.contains(&self.frame_rate_converter.mode.as_str()) {
            self.frame_rate_converter.mode = "motion".into();
        }
        self.frame_rate_converter.delay_milliseconds = clamp(&FRAME_RATE_CONVERTER_DELAY, self.frame_rate_converter.delay_milliseconds);
        if !SIMDS.contains(&self.links.simd.as_str()) {
            self.links.simd = "auto".into();
        }
    }
}

/// Gives a user label as the yellow screen shows it: capitals, 8 characters.
pub fn clean_name(typed: &str) -> String {
    typed.trim().to_uppercase().chars().take(8).collect()
}

/// Gives the corrector's whole-grain read offset for `delay_milliseconds` at `rate` frames a second (at least 1: its default).
///
/// Why: FRAME SYNC's DELAY is "MXL read offset in grains (TAI)" (issue #200); the corrector takes it as
/// CC_READ_OFFSET_GRAINS at its start.
pub fn grains(delay_milliseconds: f64, rate: f64) -> u32 {
    let rate = if rate > 0.0 { rate } else { 50.0 };
    ((delay_milliseconds.max(0.0) * rate / 1000.0).ceil() as u32).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bad file is made whole and in range.
    #[test]
    fn mend_fixes_a_bad_state() {
        let mut settings = Settings { frame_syncs: vec![FrameSync { gain: 900.0, reference: "x".into(), ..FrameSync::on(40) }], cc: vec![], ..Settings::default() };
        settings.frame_rate_converter.rate = "99".into();
        settings.mend();
        assert_eq!(settings.frame_syncs.len(), FRAME_SYNC_UNITS);
        assert_eq!(settings.cc.len(), CC_UNITS);
        assert_eq!(settings.frame_syncs[0].gain, 150.0);
        assert_eq!(settings.frame_syncs[0].reference, "house");
        assert_eq!(settings.frame_syncs[0].cc_channel, 16);
        assert_eq!(settings.cc[1].cc_channel, 4);
        assert_eq!(settings.frame_rate_converter.rate, "50");
    }

    /// The delay as whole grains: 0 milliseconds is the corrector's 1, 33 milliseconds at 59.94 is 2.
    #[test]
    fn delay_in_grains() {
        assert_eq!(grains(0.0, 50.0), 1);
        assert_eq!(grains(33.0, 59.94), 2);
        assert_eq!(grains(100.0, 50.0), 5);
    }
}
