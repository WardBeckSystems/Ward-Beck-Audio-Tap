// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The microphones: the speech gates of the A566 automatic mixer (GET /api/a566) and the console's faders
//! (GET /api/faders).
//!
//! Why a separate file: only this file knows the keys of the two replies.

use crate::director::MICROPHONES;
use serde_json::Value;

/// The number of faders of the console (the Tap's FADERS rack).
pub const FADERS: u64 = 128;
/// A fader at this level or below is closed (the FADERS rack's OFF), decibels.
const FADER_CLOSED: f64 = -80.0;
/// The level that the A566 gives for silence, decibels below full scale.
const SILENCE: f64 = -120.0;

/// One microphone as the Tap tells it.
#[derive(Clone, Debug, PartialEq)]
pub struct Reading {
    pub name: String,
    /// a flow is assigned to the A566 input
    pub connected: bool,
    pub level: f64,
    /// DIALOG, the speech gate
    pub talking: bool,
    pub open: bool,
}

impl Reading {
    /// Signal on: the A566 does not say silence.
    pub fn signal_on(&self) -> bool {
        self.connected && self.level > SILENCE
    }
}

/// Reads the eight microphones. `faders`: the fader channel of each (0: none). None: an answer is missing. Why: a
/// microphone whose fader is not known must not take a shot.
pub fn read(automixer: &Value, console: Option<&Value>, faders: &[u64; MICROPHONES]) -> Option<[Reading; MICROPHONES]> {
    let channels = automixer["channels"].as_array()?;
    let readings: Option<Vec<Reading>> = faders.iter().enumerate().map(|(place, fader)| {
        let channel = channels.get(place)?;
        let fader_open = match fader {
            0 => true,
            number => {
                let strip = console?["channels"].get(*number as usize - 1)?;
                strip["on"].as_bool()? && strip["level_db"].as_f64()? > FADER_CLOSED
            }
        };
        Some(Reading {
            name: channel["name"].as_str().unwrap_or("").to_string(),
            connected: !channel["flow"].as_str()?.is_empty(),
            level: channel["dbfs"].as_f64()?,
            talking: channel["dialog"].as_bool()?,
            open: fader_open && !channel["mute"].as_bool()?,
        })
    }).collect();
    readings?.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn gates_and_faders_are_read() {
        let mut channels = vec![json!({"name": "HOST", "flow": "wbs-test", "dbfs": -20.5, "dialog": true, "mute": false}); MICROPHONES];
        channels[1]["mute"] = json!(true);
        channels[2]["flow"] = json!("");
        let automixer = json!({"channels": channels});
        let console = json!({"channels": [{"on": true, "level_db": -80.0}, {"on": true, "level_db": 0.0}, {"on": false, "level_db": 0.0}]});
        let readings = read(&automixer, Some(&console), &[2, 0, 0, 1, 3, 0, 0, 0]).unwrap();
        assert!(readings[0].open && readings[0].talking && readings[0].signal_on());
        assert!(!readings[1].open, "muted");
        assert!(!readings[2].signal_on(), "no flow");
        assert!(!readings[3].open, "the fader is at the bottom");
        assert!(!readings[4].open, "the channel is off");
        assert!(read(&automixer, None, &[2, 0, 0, 0, 0, 0, 0, 0]).is_none(), "the faders do not answer");
        assert!(read(&automixer, None, &[0; MICROPHONES]).is_some(), "no fader is needed");
        assert!(read(&json!({"error": "gone"}), None, &[0; MICROPHONES]).is_none());
    }
}
