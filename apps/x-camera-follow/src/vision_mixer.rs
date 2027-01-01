// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MXL (Media eXchange Layer) VISION MIXER as a switcher of the director (WardBeckSystems/WBSps.ca-Site-building-tools#197).
//!
//! Why: the owner's question "ATEM only, or also the MXL video mixer?" is answered with "both": the same rules (minimum
//! shot, a manual cut ends AUTO, the log) then hold for both. Why no mixer code here: the VISION MIXER plugin
//! (apps/x-vmix) keeps the one connection; this file asks it over its API (Application Programming Interface).
//!
//! Its own follow, X737 AUDIO FOLLOW, cuts the same mixer by other rules. Two directors on one mixer fight, so this
//! one does not see the mixer while the AUTO-FOLLOW of X737 is on.

use crate::director::Buses;
use crate::switcher::{Input, Seen, Switcher};
use serde_json::{json, Value};

/// A mix effect of the VISION MIXER plugin.
pub struct VisionMixer {
    /// from 1
    pub mix_effect: u64,
}

const ROUTE: &str = "/api/vmix";

impl VisionMixer {
    fn order(&self, key: &str, value: Value) -> Result<(), String> {
        let body = json!({"me": self.mix_effect, key: value}).to_string();
        match wbs_plugin::route_post(ROUTE, &body) {
            Some(result) => result.map(|_| ()),
            None => Err("NO VISION MIXER PLUGIN".into()),
        }
    }

    /// Reads the mixer from the GET reply of the plugin.
    pub(crate) fn read(&self, reply: &Value) -> Result<Seen, String> {
        if reply["enabled"] != true {
            return Err("THE VISION MIXER LINK IS OFF".into());
        }
        if reply["online"] != true {
            return Err(reply["error"].as_str().filter(|error| !error.is_empty()).unwrap_or("THE VISION MIXER DOES NOT ANSWER").to_string());
        }
        if reply["follow"]["auto_follow"] == true {
            return Err("X737 AUDIO FOLLOW HAS THE MIXER: SWITCH ITS AUTO-FOLLOW OFF".into());
        }
        let bank = reply["mix_effects"].as_array().into_iter().flatten().find(|bank| bank["n"] == self.mix_effect).ok_or("NO SUCH MIX EFFECT")?;
        let source = |value: &Value| value.as_u64().and_then(|number| u16::try_from(number).ok());
        let text = |value: &Value| value.as_str().unwrap_or("").to_string();
        Ok(Seen {
            name: format!("VISION MIXER ME {}", self.mix_effect),
            inputs: reply["sources"].as_array().into_iter().flatten()
                .filter_map(|input| Some(Input { source: source(&input["n"])?, name: text(&input["name"]), short: text(&input["name"]) })).collect(),
            buses: Buses {
                program: source(&bank["pgm"]).ok_or("NO PROGRAMME")?,
                preview: source(&bank["pvw"]).ok_or("NO PREVIEW")?,
                in_transition: bank["in_transition"] == true,
            },
        })
    }
}

impl Switcher for VisionMixer {
    fn seen(&self) -> Result<Seen, String> {
        self.read(&crate::ask(ROUTE).ok_or("NO VISION MIXER PLUGIN")?)
    }

    fn preview(&self, source: u16) -> Result<(), String> {
        self.order("pvw", json!(source))
    }

    fn cut(&self) -> Result<(), String> {
        self.order("cut", json!(true))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reply() -> Value {
        json!({"enabled": true, "online": true, "error": "", "follow": {"auto_follow": false},
            "sources": [{"n": 1, "name": "CAMERA ONE"}, {"n": 2, "name": "CAMERA TWO"}],
            "mix_effects": [{"n": 1, "pgm": 1, "pvw": 2, "in_transition": false}, {"n": 2, "pgm": 0, "pvw": 0, "in_transition": true}]})
    }

    #[test]
    fn a_reply_is_read() {
        let seen = VisionMixer { mix_effect: 1 }.read(&reply()).unwrap();
        assert_eq!(seen.buses, Buses { program: 1, preview: 2, in_transition: false });
        assert_eq!(seen.inputs[1], Input { source: 2, name: "CAMERA TWO".into(), short: "CAMERA TWO".into() });
        assert!(VisionMixer { mix_effect: 2 }.read(&reply()).unwrap().buses.in_transition);
        assert!(VisionMixer { mix_effect: 5 }.read(&reply()).is_err(), "no such mix effect");
    }

    #[test]
    fn a_mixer_that_is_off_not_there_or_taken_is_not_seen() {
        let mixer = VisionMixer { mix_effect: 1 };
        for (pointer, value, words) in [("/enabled", json!(false), "THE VISION MIXER LINK IS OFF"), ("/online", json!(false), "THE VISION MIXER DOES NOT ANSWER"),
            ("/follow/auto_follow", json!(true), "X737 AUDIO FOLLOW HAS THE MIXER: SWITCH ITS AUTO-FOLLOW OFF")] {
            let mut changed = reply();
            *changed.pointer_mut(pointer).unwrap() = value;
            assert_eq!(mixer.read(&changed), Err(words.into()));
        }
    }
}
