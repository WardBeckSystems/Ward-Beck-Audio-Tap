// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The settings: the switcher, the operator's map (microphone, fader, input), the wide shot, the slate and the times.
//!
//! Why a separate file: a saved file and a POST body go through the same checks.

use crate::director::{Rules, MICROPHONES};
use crate::microphones::FADERS;
use serde_json::{json, Map, Value};
use std::time::Duration;

/// The ranges of the times, seconds. Why public: the parameters have the same.
pub const MINIMUM_SHOT_RANGE: (f64, f64) = (0.5, 60.0);
pub const HOLD_RANGE: (f64, f64) = (0.0, 60.0);
pub const WIDE_EVERY_RANGE: (f64, f64) = (0.0, 600.0);
/// The devices of the BLACKMAGIC plugin.
pub const DEVICES: u64 = 8;
pub const MIX_EFFECTS: u64 = 4;

/// Which switcher the director cuts.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Mixer {
    /// an ATEM switcher of the BLACKMAGIC plugin: `device` and `mix_effect`
    #[default]
    Atem,
    /// the MXL (Media eXchange Layer) VISION MIXER: `mix_effect`
    VisionMixer,
}

/// The words of the two mixers in the file, the API (Application Programming Interface) and the parameter.
pub const MIXERS: [&str; 2] = ["atem", "vision-mixer"];

impl Mixer {
    pub fn word(self) -> &'static str {
        MIXERS[self as usize]
    }
}

/// One row of the map. 0: none.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Row {
    pub input: u16,
    pub fader: u64,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub mixer: Mixer,
    /// the device number in the BLACKMAGIC plugin (0: none)
    pub device: u64,
    pub mix_effect: u64,
    pub wide: u16,
    pub slate: u16,
    pub minimum_shot_seconds: f64,
    pub hold_seconds: f64,
    /// 0: never
    pub wide_every_seconds: f64,
    pub two_talkers_wide: bool,
    pub microphones: [Row; MICROPHONES],
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { mixer: Mixer::Atem, device: 0, mix_effect: 1, wide: 0, slate: 0, minimum_shot_seconds: 3.0, hold_seconds: 2.0, wide_every_seconds: 0.0, two_talkers_wide: true, microphones: Default::default() }
    }
}

/// Puts a number of `body` into `field` when it is there and in the range.
fn number(body: &Map<String, Value>, key: &str, (minimum, maximum): (f64, f64), field: &mut f64) -> Result<(), String> {
    if let Some(value) = body.get(key) {
        *field = value.as_f64().filter(|number| (minimum..=maximum).contains(number)).ok_or_else(|| format!("{key} is {minimum} … {maximum}"))?;
    }
    Ok(())
}

fn whole(body: &Map<String, Value>, key: &str, minimum: u64, maximum: u64, field: &mut u64) -> Result<(), String> {
    let mut value = *field as f64;
    number(body, key, (minimum as f64, maximum as f64), &mut value)?;
    if value.fract() != 0.0 {
        return Err(format!("{key} is a whole number"));
    }
    *field = value as u64;
    Ok(())
}

fn source(body: &Map<String, Value>, key: &str, field: &mut u16) -> Result<(), String> {
    let mut value = u64::from(*field);
    whole(body, key, 0, u64::from(u16::MAX), &mut value)?;
    *field = value as u16;
    Ok(())
}

impl Settings {
    /// Gives the settings with the changes of a POST body. An error changes nothing.
    pub fn changed(&self, body: &Map<String, Value>) -> Result<Settings, String> {
        let mut settings = self.clone();
        if body.contains_key("microphone") {
            let mut microphone = 0;
            whole(body, "microphone", 1, MICROPHONES as u64, &mut microphone)?;
            let row = &mut settings.microphones[microphone as usize - 1];
            source(body, "input", &mut row.input)?;
            whole(body, "fader", 0, FADERS, &mut row.fader)?;
            return Ok(settings);
        }
        const KEYS: [&str; 9] = ["mixer", "device", "mix_effect", "wide", "slate", "minimum_shot_seconds", "hold_seconds", "wide_every_seconds", "two_talkers_wide"];
        if !KEYS.iter().any(|key| body.contains_key(*key)) {
            return Err(format!("give auto, controller, microphone or a setting: {}", KEYS.join(", ")));
        }
        if let Some(value) = body.get("mixer") {
            settings.mixer = match value.as_str() {
                Some("atem") => Mixer::Atem,
                Some("vision-mixer") => Mixer::VisionMixer,
                _ => return Err(format!("mixer is one of: {}", MIXERS.join(", "))),
            };
        }
        whole(body, "device", 0, DEVICES, &mut settings.device)?;
        whole(body, "mix_effect", 1, MIX_EFFECTS, &mut settings.mix_effect)?;
        source(body, "wide", &mut settings.wide)?;
        source(body, "slate", &mut settings.slate)?;
        number(body, "minimum_shot_seconds", MINIMUM_SHOT_RANGE, &mut settings.minimum_shot_seconds)?;
        number(body, "hold_seconds", HOLD_RANGE, &mut settings.hold_seconds)?;
        number(body, "wide_every_seconds", WIDE_EVERY_RANGE, &mut settings.wide_every_seconds)?;
        if let Some(value) = body.get("two_talkers_wide") {
            settings.two_talkers_wide = value.as_bool().ok_or("two_talkers_wide is true or false")?;
        }
        Ok(settings)
    }

    /// Reads the saved file. A part that is not right keeps its default. AUTO is not in the file, and is not read.
    pub fn restored(saved: &Value) -> Settings {
        let mut settings = Settings::default();
        let rows = saved["microphones"].as_array().into_iter().flatten().filter_map(Value::as_object).cloned();
        let single = saved.as_object().into_iter().flatten().filter(|(key, _)| *key != "microphones").map(|(key, value)| Map::from_iter([(key.clone(), value.clone())]));
        for part in single.chain(rows) {
            settings = settings.changed(&part).unwrap_or(settings);
        }
        settings
    }

    /// The settings as the file and the reply hold them.
    pub fn json(&self) -> Value {
        json!({
            "mixer": self.mixer.word(), "device": self.device, "mix_effect": self.mix_effect, "wide": self.wide, "slate": self.slate,
            "minimum_shot_seconds": self.minimum_shot_seconds, "hold_seconds": self.hold_seconds,
            "wide_every_seconds": self.wide_every_seconds, "two_talkers_wide": self.two_talkers_wide,
            "microphones": self.microphones.iter().enumerate().map(|(place, row)| json!({"microphone": place + 1, "input": row.input, "fader": row.fader})).collect::<Vec<_>>(),
        })
    }

    /// A switcher is picked. Why: the round looks often only then.
    pub fn has_switcher(&self) -> bool {
        self.mixer == Mixer::VisionMixer || self.device != 0
    }

    pub fn rules(&self) -> Rules {
        Rules {
            wide: self.wide,
            slate: self.slate,
            minimum_shot: Duration::from_secs_f64(self.minimum_shot_seconds),
            hold: Duration::from_secs_f64(self.hold_seconds),
            wide_every: Duration::from_secs_f64(self.wide_every_seconds),
            two_talkers_wide: self.two_talkers_wide,
        }
    }
}
