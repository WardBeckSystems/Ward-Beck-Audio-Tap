// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The settings of the CONDITIONING bucket: two FRAME SYNCs, two COLOUR CORRECTs (each a channel of the
//! mxl-color-corrector), one FRAME RATE (the mxl-frame-rate-converter), and where those two functions answer.
//!
//! Why a separate file: the settings and their limits are one job, apart from the API (lib.rs) and from what is sent
//! (engine.rs). FRAME SYNC's controls are SPOG signal-conditioner's (bypass, reference, delay_ms, gain, black, sat,
//! hue); COLOUR CORRECT's and FRAME RATE's are the functions' own (their READMEs, 1.x).

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The FRAME SYNCs of the bucket. Why: 2 × 2 units, then 2 × 2 COLOUR CORRECT and the 2-unit FRAME RATE: ten wide.
pub const FS_UNITS: usize = 2;
/// The COLOUR CORRECTs of the bucket.
pub const CC_UNITS: usize = 2;

/// One number control: key, label, range, default, unit, step. Why: the parameters, the clamp and the face share it.
#[derive(Clone, Copy, Debug)]
pub struct Ctl {
    pub key: &'static str,
    pub label: &'static str,
    pub min: f64,
    pub max: f64,
    pub default: f64,
    pub unit: &'static str,
    pub step: f64,
}

/// FRAME SYNC's numbers (SPOG signal-conditioner's ranges). Why: one table for the parameters and the clamp.
pub const FS_CONTROLS: &[Ctl] = &[
    Ctl { key: "delay_ms", label: "DELAY", min: 0.0, max: 1000.0, default: 0.0, unit: "ms", step: 1.0 },
    Ctl { key: "gain", label: "GAIN", min: 50.0, max: 150.0, default: 100.0, unit: "%", step: 0.5 },
    Ctl { key: "black", label: "BLACK", min: -50.0, max: 50.0, default: 0.0, unit: "%", step: 0.5 },
    Ctl { key: "sat", label: "SAT", min: 0.0, max: 200.0, default: 100.0, unit: "%", step: 1.0 },
    Ctl { key: "hue", label: "HUE", min: -180.0, max: 180.0, default: 0.0, unit: "°", step: 1.0 },
];
/// COLOUR CORRECT's numbers (the corrector's `gain`, `pedestal`, `saturation` ranges).
pub const CC_CONTROLS: &[Ctl] = &[
    Ctl { key: "gain", label: "GAIN", min: 0.0, max: 200.0, default: 100.0, unit: "%", step: 0.5 },
    Ctl { key: "pedestal", label: "PEDESTAL", min: -100.0, max: 100.0, default: 0.0, unit: "%", step: 0.5 },
    Ctl { key: "saturation", label: "SATURATION", min: 0.0, max: 200.0, default: 100.0, unit: "%", step: 1.0 },
];
/// FRAME RATE's delay D (FRC_DELAY_MS, 40-200 ms, applies at the converter's restart).
pub const FRC_DELAY: Ctl = Ctl { key: "delay_ms", label: "DELAY", min: 40.0, max: 200.0, default: 50.0, unit: "ms", step: 1.0 };

/// FRAME SYNC's REFERENCE ring. Why: SPOG signal-conditioner's house / input / free-run.
pub const REFERENCES: &[&str] = &["house", "input", "freerun"];
/// The corrector's clip modes (`clip`).
pub const CLIPS: &[&str] = &["legal", "extended", "off"];
/// The corrector's CPU code (CC_SIMD, at its start).
pub const SIMDS: &[&str] = &["auto", "avx512", "avx512vl", "avx2", "scalar"];
/// The converter's output rates (FRC_OUTPUT_RATE, at its restart).
pub const RATES: &[&str] = &["23.98", "24", "25", "29.97", "30", "50", "59.94", "60"];
/// The converter's modes (FRC_MODE, at once).
pub const MODES: &[&str] = &["motion", "blend", "nearest"];

/// Gives the control `key` of `table`.
pub fn ctl(table: &'static [Ctl], key: &str) -> Option<&'static Ctl> {
    table.iter().find(|c| c.key == key)
}
/// Clamps `v` to control `c` (a non-number gives its default).
pub fn clamp(c: &Ctl, v: f64) -> f64 {
    if v.is_finite() { v.clamp(c.min, c.max) } else { c.default }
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
    pub delay_ms: f64,
    pub gain: f64,
    pub black: f64,
    pub sat: f64,
    pub hue: f64,
}

impl FrameSync {
    /// The FRAME SYNC on channel `ch`, everything at unity. Why: the defaults.
    pub fn on(ch: u32) -> FrameSync {
        FrameSync { name: String::new(), cc_channel: ch, bypass: false, reference: "house".into(), delay_ms: 0.0, gain: 100.0, black: 0.0, sat: 100.0, hue: 0.0 }
    }
    /// Sets number `key`, clamped. Gives false for an unknown key.
    pub fn set(&mut self, key: &str, v: f64) -> bool {
        let Some(c) = ctl(FS_CONTROLS, key) else { return false };
        let v = clamp(c, v);
        match key {
            "delay_ms" => self.delay_ms = v,
            "gain" => self.gain = v,
            "black" => self.black = v,
            "sat" => self.sat = v,
            _ => self.hue = v,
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
    /// RGB gamut clip
    pub gamut_clip: bool,
    /// legal | extended | off
    pub clip: String,
}

impl ColourCorrect {
    /// The COLOUR CORRECT on channel `ch`, at unity. Why: the defaults.
    pub fn on(ch: u32) -> ColourCorrect {
        ColourCorrect { name: String::new(), cc_channel: ch, bypass: false, gain: 100.0, pedestal: 0.0, saturation: 100.0, gamut_clip: false, clip: "legal".into() }
    }
    /// Sets number `key`, clamped. Gives false for an unknown key.
    pub fn set(&mut self, key: &str, v: f64) -> bool {
        let Some(c) = ctl(CC_CONTROLS, key) else { return false };
        let v = clamp(c, v);
        match key {
            "gain" => self.gain = v,
            "pedestal" => self.pedestal = v,
            _ => self.saturation = v,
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
    pub delay_ms: f64,
}
impl Default for FrameRate {
    fn default() -> Self {
        FrameRate { name: String::new(), rate: "50".into(), mode: "motion".into(), delay_ms: FRC_DELAY.default }
    }
}

/// Where the two functions answer, and what the corrector should start with.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, JsonSchema)]
pub struct Links {
    /// the corrector's base address (WEB_PORT 8140)
    pub cc: String,
    /// the converter's base address (WEB_PORT 8200)
    pub frc: String,
    /// CC_SIMD wanted at the corrector's next start
    pub simd: String,
}
impl Default for Links {
    fn default() -> Self {
        Links { cc: "http://127.0.0.1:8140".into(), frc: "http://127.0.0.1:8200".into(), simd: "auto".into() }
    }
}

/// The whole bucket's settings. Why: one state, saved in conditioning.json.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub fs: Vec<FrameSync>,
    pub cc: Vec<ColourCorrect>,
    pub frc: FrameRate,
    pub links: Links,
}
impl Default for Settings {
    fn default() -> Self {
        Settings {
            fs: (0..FS_UNITS).map(|i| FrameSync::on(i as u32 + 1)).collect(),
            cc: (0..CC_UNITS).map(|i| ColourCorrect::on((FS_UNITS + i) as u32 + 1)).collect(),
            frc: FrameRate::default(),
            links: Links::default(),
        }
    }
}

impl Settings {
    /// Makes a loaded state whole and in range. Why: an old or hand-edited file must not panic an index.
    pub fn mend(&mut self) {
        let d = Settings::default();
        self.fs.truncate(FS_UNITS);
        while self.fs.len() < FS_UNITS {
            self.fs.push(d.fs[self.fs.len()].clone());
        }
        self.cc.truncate(CC_UNITS);
        while self.cc.len() < CC_UNITS {
            self.cc.push(d.cc[self.cc.len()].clone());
        }
        for f in &mut self.fs {
            for c in FS_CONTROLS {
                let v = match c.key { "delay_ms" => f.delay_ms, "gain" => f.gain, "black" => f.black, "sat" => f.sat, _ => f.hue };
                f.set(c.key, v);
            }
            if !REFERENCES.contains(&f.reference.as_str()) {
                f.reference = "house".into();
            }
            f.cc_channel = f.cc_channel.clamp(1, 16);
            f.name = clean_name(&f.name);
        }
        for u in &mut self.cc {
            for c in CC_CONTROLS {
                let v = match c.key { "gain" => u.gain, "pedestal" => u.pedestal, _ => u.saturation };
                u.set(c.key, v);
            }
            if !CLIPS.contains(&u.clip.as_str()) {
                u.clip = "legal".into();
            }
            u.cc_channel = u.cc_channel.clamp(1, 16);
            u.name = clean_name(&u.name);
        }
        if !RATES.contains(&self.frc.rate.as_str()) {
            self.frc.rate = "50".into();
        }
        if !MODES.contains(&self.frc.mode.as_str()) {
            self.frc.mode = "motion".into();
        }
        self.frc.delay_ms = clamp(&FRC_DELAY, self.frc.delay_ms);
        if !SIMDS.contains(&self.links.simd.as_str()) {
            self.links.simd = "auto".into();
        }
    }
}

/// Gives a user label as the yellow screen shows it: capitals, 8 characters.
pub fn clean_name(s: &str) -> String {
    s.trim().to_uppercase().chars().take(8).collect()
}

/// Gives the corrector's whole-grain read offset for `delay_ms` at `rate` frames a second (at least 1: its default).
///
/// Why: FRAME SYNC's DELAY is "MXL read offset in grains (TAI)" (issue #200); the corrector takes it as
/// CC_READ_OFFSET_GRAINS at its start.
pub fn grains(delay_ms: f64, rate: f64) -> u32 {
    let rate = if rate > 0.0 { rate } else { 50.0 };
    ((delay_ms.max(0.0) * rate / 1000.0).ceil() as u32).max(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bad file is made whole and in range.
    #[test]
    fn mend_fixes_a_bad_state() {
        let mut s = Settings { fs: vec![FrameSync { gain: 900.0, reference: "x".into(), ..FrameSync::on(40) }], cc: vec![], ..Settings::default() };
        s.frc.rate = "99".into();
        s.mend();
        assert_eq!(s.fs.len(), FS_UNITS);
        assert_eq!(s.cc.len(), CC_UNITS);
        assert_eq!(s.fs[0].gain, 150.0);
        assert_eq!(s.fs[0].reference, "house");
        assert_eq!(s.fs[0].cc_channel, 16);
        assert_eq!(s.cc[1].cc_channel, 4);
        assert_eq!(s.frc.rate, "50");
    }

    /// The delay as whole grains: 0 ms is the corrector's 1, 33 ms at 59.94 is 2.
    #[test]
    fn delay_in_grains() {
        assert_eq!(grains(0.0, 50.0), 1);
        assert_eq!(grains(33.0, 59.94), 2);
        assert_eq!(grains(100.0, 50.0), 5);
    }
}
