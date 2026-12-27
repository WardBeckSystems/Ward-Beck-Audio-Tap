// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The settings of the MXL (Media eXchange Layer) signal generators as parameters of the registry of the plugin
//! contract: the M446 OT157 oscillator, the two Shepard generators, the arpeggio and the Bit Spitters.
//!
//! Why: the control protocols, LOGIC and the MIDI (Musical Instrument Digital Interface) 2.0 profiles offer only what
//! the registry declares (WardBeckSystems/XTM.WBSps.ca#260).
//!
//! The ranges are those that each POST route holds its value to. A switch is `on_air`: a routed generator that stops
//! takes signal off air.

use wbs_generators::arpeggio::PITCHES;
use wbs_generators::shepard::{LEVEL_RANGE, OCTAVE_S_RANGE};
use wbs_generators::spitter8::SIZES;
use wbs_plugin::params::Param;

use crate::ot157::{FREQUENCIES, LEVELS};

/// The module name of these parameters: the plugin's name. Why: a parameter belongs to a device.
const MODULE: &str = "mxl";

/// Gives every parameter of the generators. Why: `plug` declares them.
pub(crate) fn params() -> Vec<Param> {
    const OSCILLATOR: &str = "/api/mxl/ot157";
    const SHEPARD: &str = "/api/shepard";
    const ARPEGGIO: &str = "/api/arpeggio";
    let mut parameters = vec![
        Param::boolean(MODULE, "mxl/ot157/on", "M446 · OSCILLATOR ON").read(OSCILLATOR, "/on").write(OSCILLATOR, r#"{"on": $v}"#).on_air(),
        Param::number(MODULE, "mxl/ot157/frequency", "M446 · FREQUENCY", FREQUENCIES.0, FREQUENCIES.1, "Hz", 1.0).read(OSCILLATOR, "/freq").write(OSCILLATOR, r#"{"freq": $v}"#),
        Param::number(MODULE, "mxl/ot157/level", "M446 · LEVEL", LEVELS.0, LEVELS.1, "dBFS", 0.1).read(OSCILLATOR, "/level_db").write(OSCILLATOR, r#"{"level_db": $v}"#),
    ];
    for (direction, name) in [("up", "SHEPARD UP"), ("down", "SHEPARD DOWN")] {
        let body = |key: &str| format!(r#"{{"dir": "{direction}", "{key}": $v}}"#);
        parameters.push(Param::boolean(MODULE, format!("mxl/shepard/{direction}/active"), format!("{name} · ON")).read(SHEPARD, format!("/{direction}/active")).write(SHEPARD, body("active")).on_air());
        parameters.push(Param::number(MODULE, format!("mxl/shepard/{direction}/level"), format!("{name} · LEVEL"), LEVEL_RANGE.0, LEVEL_RANGE.1, "dBFS", 0.5).read(SHEPARD, format!("/{direction}/level_db")).write(SHEPARD, body("level_db")));
        parameters.push(Param::number(MODULE, format!("mxl/shepard/{direction}/octave_time"), format!("{name} · OCTAVE TIME"), OCTAVE_S_RANGE.0, OCTAVE_S_RANGE.1, "s", 0.5).read(SHEPARD, format!("/{direction}/octave_s")).write(SHEPARD, body("octave_s")));
    }
    parameters.push(Param::boolean(MODULE, "mxl/arpeggio/active", "ARPEGGIO · PLAY").read(ARPEGGIO, "/active").write(ARPEGGIO, r#"{"active": $v}"#).on_air());
    parameters.push(Param::number(MODULE, "mxl/arpeggio/tempo", "ARPEGGIO · TEMPO", 20.0, 300.0, "BPM", 1.0).read(ARPEGGIO, "/bpm").write(ARPEGGIO, r#"{"bpm": $v}"#));
    parameters.push(Param::number(MODULE, "mxl/arpeggio/base_note", "ARPEGGIO · BASE NOTE", 12.0, (127 - PITCHES) as f64, "", 1.0).read(ARPEGGIO, "/base_midi").write(ARPEGGIO, r#"{"base_midi": $v}"#));
    let sizes = SIZES.iter().map(|channel_count| (channel_count.to_string(), format!("{channel_count} CHANNELS")));
    let variants = crate::spitters::VARIANTS.iter().map(|&(key, channel_count, rate)| (key.to_string(), format!("{channel_count} CHANNELS {rate} Hz")));
    for (key, name) in sizes.chain(variants) {
        let route = format!("/api/bitspitter/{key}");
        parameters.push(Param::boolean(MODULE, format!("mxl/bitspitter/{key}/active"), format!("BIT SPITTER {name} · ON")).read(&route, "/active").write(&route, r#"{"active": $v}"#).on_air());
    }
    parameters
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shepard::ShepardSettings;
    use serde_json::{json, Map, Value};
    use wbs_generators::arpeggio::Song;
    use wbs_plugin::params::Kind;

    /// Gives the values a parameter offers at its ends: both switch states, or the minimum and the maximum.
    /// Why: each declared end must be taken as it is.
    fn ends(parameter: &Param) -> Vec<Value> {
        match &parameter.kind {
            Kind::Bool => vec![json!(true), json!(false)],
            // The arpeggio reads its base note as a whole number.
            Kind::Number { .. } => {
                let (minimum, maximum) = parameter.kind.range().expect("a number has a range");
                if parameter.path.ends_with("base_note") {
                    vec![json!(minimum as u64), json!(maximum as u64)]
                } else {
                    vec![json!(minimum), json!(maximum)]
                }
            }
            _ => panic!("{}: a kind this test does not know", parameter.path),
        }
    }

    /// Gives the request of a write with `value`. Why: the same substitution as the registry makes.
    fn request(parameter: &Param, value: &Value) -> Map<String, Value> {
        let (_, body) = parameter.set.as_ref().expect("every parameter here can be set");
        let request: Value = serde_json::from_str(&body.replace("$v", &value.to_string())).unwrap_or_else(|error| panic!("{}: {error}", parameter.path));
        request.as_object().expect("an object").clone()
    }

    /// Checks that each path is declared one time, reads the route it writes, and that each route takes the ends of the
    /// declared range unchanged and answers them at the declared pointer.
    ///
    /// Why: a range wider than the route's would show a control whose ends do nothing.
    #[test]
    fn every_parameter_is_taken_as_declared() {
        let mut seen = std::collections::HashSet::new();
        for parameter in params() {
            assert!(seen.insert(parameter.path.clone()), "{} twice", parameter.path);
            let (route, pointer) = parameter.get.clone().expect("every parameter here can be read");
            assert_eq!(Some(&route), parameter.set.as_ref().map(|(route, _)| route), "{}", parameter.path);
            // The spitters' route starts workers, so only the shape of its request is checked.
            for value in ends(&parameter) {
                let request = request(&parameter, &value);
                let answer = match route.as_str() {
                    "/api/shepard" => {
                        let direction = request["dir"].as_str().expect("a direction").to_string();
                        json!({ direction: ShepardSettings::default().merge(&request).unwrap().json() })
                    }
                    "/api/arpeggio" => {
                        let mut song = Song::default();
                        crate::arpeggio::merge(&mut song, &request).unwrap();
                        let mut answer = crate::arpeggio::song_json(&song);
                        // `active` is kept beside the song, not in it.
                        answer["active"] = request.get("active").cloned().unwrap_or(json!(false));
                        answer
                    }
                    // Its state is one for the process and ot157.rs tests it: only the pointers here. Its ranges are
                    // the constants that its route clamps to.
                    "/api/mxl/ot157" => {
                        assert!(crate::ot157::state().pointer(&pointer).is_some(), "{} reads nothing at {pointer}", parameter.path);
                        continue;
                    }
                    spitter => {
                        assert!(spitter.starts_with("/api/bitspitter/"), "{spitter}");
                        assert_eq!((pointer.as_str(), request.get("active")), ("/active", Some(&value)), "{}", parameter.path);
                        continue;
                    }
                };
                let read = answer.pointer(&pointer).unwrap_or_else(|| panic!("{} reads nothing at {pointer}", parameter.path));
                assert_eq!(parameter.coerce(read), parameter.coerce(&value), "{}", parameter.path);
            }
        }
        for direction in ["up", "down"] {
            assert!(seen.contains(&format!("mxl/shepard/{direction}/active")));
        }
    }
}
