// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The settings of the MXL (Media eXchange Layer) signal generators as parameters of the registry of the plugin
//! contract: the M446 OT157 oscillator, the two Shepard generators, the arpeggio with its tracks, the Bit Spitters with
//! their pairs, and the POD-33 low tone. (The Bit Spitter batch belongs to the AES67 application, which has its route.)
//!
//! Why: the control protocols, LOGIC and the MIDI (Musical Instrument Digital Interface) 2.0 profiles offer only what
//! the registry declares (WardBeckSystems/XTM.WBSps.ca#260).
//!
//! The ranges are those that each POST route holds its value to. A switch is `on_air`: a routed generator that stops
//! takes signal off air.

use wbs_generators::arpeggio::{Wave, PITCHES, TRACKS};
use wbs_generators::shepard::{LEVEL_RANGE, OCTAVE_SECONDS_RANGE};
use wbs_generators::spitter8::{pairs_for, SIZES};
use wbs_plugin::params::Parameter;

use crate::ot157::{FREQUENCIES, LEVELS};
use crate::spitters::{FAULTS, PAIR_LEVELS, PAIR_TONES, PATTERNS, SECOND_CHANNEL_MODES, VARIANTS};

/// The module name of these parameters: the plugin's name. Why: a parameter belongs to a device.
const MODULE: &str = "mxl";

/// Gives every parameter of the generators. Why: `plug` declares them.
pub(crate) fn params() -> Vec<Parameter> {
    const OSCILLATOR: &str = "/api/mxl/ot157";
    const SHEPARD: &str = "/api/shepard";
    // GET /api/shepard gives a running generator its ring, and the registry reads on its own.
    const SHEPARD_SETTINGS: &str = "/api/shepard/settings";
    const ARPEGGIO: &str = "/api/arpeggio";
    let mut parameters = vec![
        Parameter::boolean(MODULE, "mxl/ot157/on", "M446 · OSCILLATOR ON").read(OSCILLATOR, "/on").write(OSCILLATOR, r#"{"on": $v}"#).on_air(),
        Parameter::number(MODULE, "mxl/ot157/frequency", "M446 · FREQUENCY", FREQUENCIES.0, FREQUENCIES.1, "Hz", 1.0).read(OSCILLATOR, "/freq").write(OSCILLATOR, r#"{"freq": $v}"#),
        Parameter::number(MODULE, "mxl/ot157/level", "M446 · LEVEL", LEVELS.0, LEVELS.1, "dBFS", 0.1).read(OSCILLATOR, "/level_db").write(OSCILLATOR, r#"{"level_db": $v}"#),
    ];
    for (direction, name) in [("up", "SHEPARD UP"), ("down", "SHEPARD DOWN")] {
        let body = |key: &str| format!(r#"{{"dir": "{direction}", "{key}": $v}}"#);
        parameters.push(Parameter::boolean(MODULE, format!("mxl/shepard/{direction}/active"), format!("{name} · ON")).read(SHEPARD_SETTINGS, format!("/{direction}/active")).write(SHEPARD, body("active")).on_air());
        parameters.push(Parameter::number(MODULE, format!("mxl/shepard/{direction}/level"), format!("{name} · LEVEL"), LEVEL_RANGE.0, LEVEL_RANGE.1, "dBFS", 0.5).read(SHEPARD_SETTINGS, format!("/{direction}/level_db")).write(SHEPARD, body("level_db")));
        parameters.push(Parameter::number(MODULE, format!("mxl/shepard/{direction}/octave_time"), format!("{name} · OCTAVE TIME"), OCTAVE_SECONDS_RANGE.0, OCTAVE_SECONDS_RANGE.1, "s", 0.5).read(SHEPARD_SETTINGS, format!("/{direction}/octave_s")).write(SHEPARD, body("octave_s")));
    }
    parameters.push(Parameter::boolean(MODULE, "mxl/arpeggio/active", "ARPEGGIO · PLAY").read(ARPEGGIO, "/active").write(ARPEGGIO, r#"{"active": $v}"#).on_air());
    parameters.push(Parameter::number(MODULE, "mxl/arpeggio/tempo", "ARPEGGIO · TEMPO", 20.0, 300.0, "BPM", 1.0).read(ARPEGGIO, "/bpm").write(ARPEGGIO, r#"{"bpm": $v}"#));
    parameters.push(Parameter::number(MODULE, "mxl/arpeggio/base_note", "ARPEGGIO · BASE NOTE", 12.0, (127 - PITCHES) as f64, "", 1.0).read(ARPEGGIO, "/base_midi").write(ARPEGGIO, r#"{"base_midi": $v}"#));
    for (key, name, _) in spitters() {
        let route = format!("/api/bitspitter/{key}");
        parameters.push(Parameter::boolean(MODULE, format!("mxl/bitspitter/{key}/active"), format!("BIT SPITTER {name} · ON")).read(&route, "/active").write(&route, r#"{"active": $v}"#).on_air());
    }
    parameters.push(Parameter::options(MODULE, "mxl/low_tone/frequency", "POD-33 · LOW TONE Hz", &["400", "100"]).read("/api/mxl/low_tone", "/hz").write("/api/mxl/low_tone", r#"{"hz": $v}"#));
    // The numbered controls come last.
    parameters.extend((0..TRACKS).flat_map(track_parameters));
    parameters.extend(spitters().into_iter().flat_map(|(key, name, channel_count)| (0..pairs_for(channel_count)).flat_map(move |pair_index| pair_parameters(&key, &name, pair_index)).collect::<Vec<_>>()));
    parameters
}

/// Gives (key, name, channels) of each Bit Spitter: the sizes, then the odd rates.
fn spitters() -> Vec<(String, String, usize)> {
    let sizes = SIZES.iter().map(|&channel_count| (channel_count.to_string(), format!("{channel_count} CHANNELS"), channel_count));
    sizes.chain(VARIANTS.iter().map(|&(key, channel_count, rate)| (key.to_string(), format!("{channel_count} CHANNELS {rate} Hz"), channel_count))).collect()
}

/// Gives the body that sets field `key` of entry `index` of the list `list`; null leaves the entries before it as they are.
fn body_of_entry(list: &str, index: usize, key: &str) -> String {
    format!(r#"{{"{list}": [{}{{"{key}": $v}}]}}"#, "null, ".repeat(index))
}

/// Gives the parameters of one arpeggio track. A muted track has no level to read; a level that is set is heard.
/// The tune and the decay of a drum are not here: their range is that of the drum which the track plays now.
fn track_parameters(track_index: usize) -> Vec<Parameter> {
    const ARPEGGIO: &str = "/api/arpeggio";
    let number = track_index + 1;
    let waves = Wave::ALL.map(|wave| wave.name());
    vec![
        Parameter::number(MODULE, format!("mxl/arpeggio/track/{number}/level"), format!("ARPEGGIO TRACK {number} · LEVEL"), -60.0, 0.0, "dBFS", 0.5)
            .read(ARPEGGIO, format!("/tracks/{track_index}/level_db"))
            .write(ARPEGGIO, body_of_entry("tracks", track_index, "level_db")),
        Parameter::options(MODULE, format!("mxl/arpeggio/track/{number}/wave"), format!("ARPEGGIO TRACK {number} · WAVE"), &waves)
            .read(ARPEGGIO, format!("/tracks/{track_index}/wave"))
            .write(ARPEGGIO, body_of_entry("tracks", track_index, "wave")),
    ]
}

/// Gives the parameters of one pair of the Bit Spitter `key`. A pair whose level is OFF has no level to read; a level
/// that is set is heard.
fn pair_parameters(key: &str, name: &str, pair_index: usize) -> Vec<Parameter> {
    let number = pair_index + 1;
    let route = format!("/api/bitspitter/{key}");
    let path = |word: &str| format!("mxl/bitspitter/{key}/pair/{number}/{word}");
    let label = |word: &str| format!("BIT SPITTER {name} PAIR {number} · {word}");
    let joined = |parameter: Parameter, field: &str| parameter.read(&route, format!("/pairs/{pair_index}/{field}")).write(&route, body_of_entry("pairs", pair_index, field));
    vec![
        joined(Parameter::number(MODULE, path("level"), label("LEVEL"), PAIR_LEVELS.0, PAIR_LEVELS.1, "dBFS", 0.5), "level_db"),
        joined(Parameter::number(MODULE, path("tone"), label("TONE"), PAIR_TONES.0, PAIR_TONES.1, "Hz", 1.0), "tone_hz"),
        joined(Parameter::options(MODULE, path("source"), label("SOURCE"), &PATTERNS), "pattern"),
        joined(Parameter::options(MODULE, path("second_channel"), label("CHANNEL B"), &SECOND_CHANNEL_MODES), "ch_b"),
        joined(Parameter::options(MODULE, path("fault"), label("LINE FAULT"), &FAULTS), "fault"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::shepard::{settings_json, ShepardSettings};
    use serde_json::{json, Map, Value};
    use wbs_generators::arpeggio::Song;
    use wbs_plugin::params::Kind;
    use wbs_plugin::Plugin;

    /// Gives the values a parameter offers at its ends: both switch states, or the minimum and the maximum.
    /// Why: each declared end must be taken as it is.
    fn ends(parameter: &Parameter) -> Vec<Value> {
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
            Kind::Enum(options) => options.iter().map(|option| json!(option)).collect(),
            _ => panic!("{}: a kind this test does not know", parameter.path),
        }
    }

    /// Gives the request of a write with `value`. Why: the same substitution as the registry makes.
    fn request(parameter: &Parameter, value: &Value) -> Map<String, Value> {
        let (_, body) = parameter.set.as_ref().expect("every parameter here can be set");
        let request: Value = serde_json::from_str(&body.replace("$v", &value.to_string())).unwrap_or_else(|error| panic!("{}: {error}", parameter.path));
        request.as_object().expect("an object").clone()
    }

    /// Gives the values to post for one end: the end itself, and for a number one step beyond it.
    /// Why: the route must hold the value beyond to the same end, so the declared range is not narrower than its own.
    fn posts(parameter: &Parameter, end: &Value) -> Vec<Value> {
        let Some((minimum, maximum)) = parameter.kind.range() else {
            // A switch and a list have no value beyond their ends.
            return vec![end.clone()];
        };
        let number = end.as_f64().expect("a number");
        let beyond = if number == minimum { minimum - 1.0 } else { maximum + 1.0 };
        let beyond = if end.is_u64() { json!(beyond as u64) } else { json!(beyond) };
        vec![end.clone(), beyond]
    }

    /// Checks that each path is declared one time, that each switch is `on_air`, and that the Shepard and arpeggio
    /// routes take the ends of each declared range unchanged, hold a value beyond to that end, and answer at the
    /// declared pointer. The oscillator's round trip is in the test of ot157.rs.
    ///
    /// Why: a range that is not the route's would show a control that does not do what it says.
    #[test]
    fn every_parameter_is_taken_as_declared() {
        let mut seen = std::collections::HashSet::new();
        for parameter in params() {
            assert!(seen.insert(parameter.path.clone()), "{} twice", parameter.path);
            let (read_route, pointer) = parameter.get.clone().expect("every parameter here can be read");
            let (route, _) = parameter.set.clone().expect("every parameter here can be set");
            assert_eq!(parameter.kind == Kind::Bool, parameter.on_air, "{}: a switch is on air", parameter.path);
            if route == "/api/shepard" {
                assert_eq!(read_route, "/api/shepard/settings", "{}: a read must give no ring", parameter.path);
                let Some(Ok(answer)) = crate::plugin::Mxl.get(&read_route, "") else { panic!("{read_route} is not answered") };
                let answer = wbs_plugin::params::reply_value(&Ok(answer)).expect("JSON");
                assert!(answer.pointer(&pointer).is_some(), "{} reads nothing at {pointer}", parameter.path);
            } else {
                assert_eq!(read_route, route, "{}", parameter.path);
            }
            // The spitters' route starts workers, so only the shape of its request is checked.
            for (end, value) in ends(&parameter).into_iter().flat_map(|end| posts(&parameter, &end).into_iter().map(move |value| (end.clone(), value)).collect::<Vec<_>>()) {
                let request = request(&parameter, &value);
                let answer = match route.as_str() {
                    "/api/shepard" => {
                        let direction = request["dir"].as_str().expect("a direction").to_string();
                        let mut pair = [ShepardSettings::default(); 2];
                        let generator_index = usize::from(direction == "down");
                        pair[generator_index] = pair[generator_index].merge(&request).unwrap();
                        settings_json(pair)
                    }
                    "/api/arpeggio" => {
                        let mut song = Song::default();
                        crate::arpeggio::merge(&mut song, &request).unwrap();
                        let mut answer = crate::arpeggio::song_json(&song);
                        // `active` is kept beside the song, not in it.
                        answer["active"] = request.get("active").cloned().unwrap_or(json!(false));
                        answer
                    }
                    // Their state is one for the process: the test of ot157.rs and tests/registry.rs post to them.
                    "/api/mxl/ot157" | "/api/mxl/low_tone" => continue,
                    _ if request.contains_key("pairs") => crate::spitters::pairs_after(16, &request),
                    spitter => {
                        assert!(crate::spitters::devices().iter().any(|device| device.endpoints.iter().any(|endpoint| endpoint == spitter)), "no spitter at {spitter}");
                        assert_eq!((pointer.as_str(), request.get("active")), ("/active", Some(&value)), "{}", parameter.path);
                        continue;
                    }
                };
                let read = answer.pointer(&pointer).unwrap_or_else(|| panic!("{} reads nothing at {pointer}", parameter.path));
                assert_eq!(parameter.coerce(read), parameter.coerce(&end), "{} posted {value}", parameter.path);
            }
        }
        // The oscillator 3, the Shepard generators 6, the arpeggio 3, the low tone 1, two for each track, one switch for
        // each Bit Spitter and five for each of its pairs.
        let pair_count: usize = spitters().iter().map(|(_, _, channel_count)| pairs_for(*channel_count)).sum();
        assert_eq!(seen.len(), 3 + 6 + 3 + 1 + 2 * TRACKS + spitters().len() + 5 * pair_count);
    }
}
