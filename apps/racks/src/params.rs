// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The rack modules' controls as parameters of the Tap's registry: each one an object of the racks' NMOS (Networked Media Open Specifications) IS-12
//! device, an IS-07 tally, a key or knob for the STREAM DECK, LOGIC, and its own RPC (Remote Procedure Call) procedures (user, 2026-12-12:
//! "sure", to "should I declare the insert settings as parameters, so CTC-1's settings get IS-12 objects and RPC
//! procedures").
//!
//! Why a separate file: the declaration is one job, apart from the API (Application Programming Interface) (lib.rs) and the store (store.rs).
//!
//! Each rack module `id` gives:
//! - `racks/<id>/on`: IN or OUT (boolean), POST {id, on}.
//! - `racks/<id>/<setting>`: each setting its DSP (Digital Signal Processing) has (POST {id, settings: {<setting>: v}}), read from GET /api/racks
//!   at `/racks/<id>/settings/<setting>`.
//!
//! `<id>` is the rack id in lower case with `-` for `.` (M466.2 → m466-2), so `racks/ctc-1/spkr_m` is the RPC
//! procedures GetRacksCtc1SpkrM / SetRacksCtc1SpkrM.
//!
//! The ranges: the controls whose ranges are known here (M705C, M705E, the input and output stage every insert has)
//! carry them, as the DSP checks them. Any other number is declared with an open range (the DSP still refuses a value
//! out of its own range), a boolean as a boolean. Settings that are lists or objects (the M705C's rooms) are left out. `reset`
//! (M705E) is an action.
//!
//! The labels carry the number on the face (`M705E · TAIL`); the paths and the bodies keep the id (`AEC-1`), which saved
//! settings and clients use.
//!
//! Every model's first copy is declared at once (its controls work before its face is ever opened: a POST makes the
//! module); a further copy (M466.2) when it is made.

use serde_json::Value;
use wbs_plugin::params::{declare, Param};

/// An open range: the DSP checks the value itself. Why: a number without a known range still needs one.
const OPEN: f64 = 1e9;

/// What is known of a control: its label, range, unit and step, or its options, or an action.
enum Known {
    Num(&'static str, f64, f64, &'static str, f64),
    Opts(&'static str, &'static [&'static str]),
    Bool(&'static str),
    Action(&'static str),
}

/// Gives what is known of control `key` of `model`. Why: these ranges are the ones the DSP's `set` checks.
fn known(model: &str, key: &str) -> Option<Known> {
    use Known::*;
    Some(match (model, key) {
        (_, "insert") => Bool("INSERT"),
        (_, "pre_gain_db") => Num("PRE GAIN", -20.0, 40.0, "dB", 0.5),
        (_, "pre_drive") => Num("PRE DRIVE", 0.0, 100.0, "%", 1.0),
        (_, "out_drive") => Num("OUT DRIVE", 0.0, 100.0, "%", 1.0),
        (_, "out_db") => Num("OUT", -20.0, 20.0, "dB", 0.5),
        ("CTC-1", "spkr_m") => Num("SPKR", 0.1, 5.0, "m", 0.01),
        ("CTC-1", "dist_m") => Num("DIST", 0.2, 5.0, "m", 0.01),
        ("CTC-1", "head_m") => Num("HEAD", 0.12, 0.3, "m", 0.005),
        ("CTC-1", "depth") => Num("DEPTH", 0.0, 100.0, "%", 1.0),
        ("CTC-1", "low_hz") => Num("LOW CUT", 20.0, 1000.0, "Hz", 1.0),
        ("CTC-1", "room") => Opts("ROOM", &["A", "B", "C", "D", "E"]),
        ("AEC-1", "adapt") => Num("ADAPT", 0.0, 100.0, "%", 1.0),
        ("AEC-1", "suppress_db") => Num("SUPPRESS", 0.0, 40.0, "dB", 0.5),
        ("AEC-1", "key_ms") => Num("KEY DELAY", 0.0, 1000.0, "ms", 1.0),
        ("AEC-1", "tail_ms") => Num("TAIL", 20.0, 500.0, "ms", 1.0),
        ("AEC-1", "reset") => Action("RESET"),
        ("M401F", "depth_db") => Num("DEPTH", 6.0, 18.0, "dB", 0.5),
        ("M401F", "width") => Num("WIDTH", 10.0, 80.0, "1/oct", 1.0),
        ("M401F", "sens_db") => Num("SENS", 6.0, 24.0, "dB", 0.5),
        ("M401F", "setup") => Bool("SETUP"),
        ("M401F", "clear") => Action("CLEAR"),
        ("M417", "mode") => Num("CONT / GATED", 0.0, 1.0, "", 1.0),
        ("M417", "ratio") => Num("RATIO", 0.0, 2.0, "dB/dB", 0.05),
        ("M417", "max_gain_db") => Num("MAX GAIN", 0.0, 20.0, "dB", 0.5),
        ("M417", "response_s") => Num("RESPONSE", 1.0, 60.0, "s", 1.0),
        ("M417", "ref_db") => Num("REF", -80.0, -20.0, "dBFS", 0.5),
        ("M417", "leak_db") => Num("LEAK", -60.0, 0.0, "dB", 0.5),
        ("M417", "set") => Action("SET"),
        // the M466L's TRUE PEAK (the retired M466P's controls, 2026-12-13)
        ("M466L", "tp") => Bool("TRUE PEAK"),
        ("M466L", "ceiling_dbtp") => Num("CEILING", -12.0, 0.0, "dBTP", 0.1),
        ("M466L", "lookahead_ms") => Num("LOOK-AHEAD", 0.5, 5.0, "ms", 0.1),
        ("M466L", "release_ms") => Num("RELEASE", 10.0, 1000.0, "ms", 1.0),
        ("M466L", "drive_db") => Num("DRIVE", 0.0, 20.0, "dB", 0.5),
        ("M466L", "link") => Bool("LINK"),
        // the McCurdy compressor (Ward-Beck-Plugin-Core inserts mccurdy_compressor.rs)
        ("M406K", "sens_db") => Num("INPUT SENS", 0.0, 30.0, "dB", 0.5),
        ("M406K", "comp_l") => Num("COMP/L (0 3:1, 1 4:1, 2 6:1, 3 12:1, 4 L)", 0.0, 4.0, "", 1.0),
        ("M406K", "attack_ms") => Num("ATTACK", 0.5, 50.0, "ms", 0.1),
        ("M406K", "release_ms") => Num("RELEASE", 50.0, 3000.0, "ms", 1.0),
        ("M406K", "output_db") => Num("OUTPUT", 0.0, 20.0, "dB", 0.5),
        ("M406L", "target_lufs") => Num("TARGET", -24.0, -16.0, "LUFS", 0.5),
        ("M406L", "max_gain_db") => Num("MAX GAIN", 0.0, 15.0, "dB", 0.5),
        ("M406L", "rise_s") => Num("RISE", 1.0, 30.0, "s", 0.5),
        ("M406L", "fall_s") => Num("FALL", 1.0, 30.0, "s", 0.5),
        ("M406L", "gate_lufs") => Num("GATE", -70.0, -30.0, "LUFS", 1.0),
        ("M426", "semitones") => Num("SEMITONES", -12.0, 12.0, "st", 1.0),
        ("M426", "cents") => Num("CENTS", -100.0, 100.0, "cents", 1.0),
        ("M426", "mix") => Num("MIX", 0.0, 100.0, "%", 1.0),
        ("M426", "formant") => Bool("FORMANT"),
        ("M426", "low_latency") => Bool("LOW LAT"),
        ("M467E", "thld_db") => Num("THRESHOLD", -80.0, 0.0, "dBFS", 0.5),
        ("M467E", "ratio") => Num("RATIO 1:", 1.5, 4.0, "", 0.1),
        ("M467E", "range_db") => Num("RANGE", 0.0, 80.0, "dB", 1.0),
        ("M467E", "attack_ms") => Num("ATTACK", 0.1, 50.0, "ms", 0.1),
        ("M467E", "release_ms") => Num("RELEASE", 10.0, 2000.0, "ms", 1.0),
        ("M467E", "link") => Bool("LINK"),
        ("M466R", "thld_db") => Num("THRESHOLD", -40.0, 0.0, "dBFS", 0.5),
        ("M466R", "window_s") => Num("WINDOW", 0.1, 10.0, "s", 0.1),
        ("M466R", "release_s") => Num("RELEASE", 0.5, 30.0, "s", 0.5),
        ("M465E", "tap1_on") => Bool("TAP 1"),
        ("M465E", "tap1_ms") => Num("TAP 1 TIME", 1.0, 2000.0, "ms", 1.0),
        ("M465E", "tap1_db") => Num("TAP 1 LEVEL", -60.0, 0.0, "dB", 0.5),
        ("M465E", "tap1_pan") => Num("TAP 1 PAN", -1.0, 1.0, "", 0.05),
        ("M465E", "tap2_on") => Bool("TAP 2"),
        ("M465E", "tap2_ms") => Num("TAP 2 TIME", 1.0, 2000.0, "ms", 1.0),
        ("M465E", "tap2_db") => Num("TAP 2 LEVEL", -60.0, 0.0, "dB", 0.5),
        ("M465E", "tap2_pan") => Num("TAP 2 PAN", -1.0, 1.0, "", 0.05),
        ("M465E", "tap3_on") => Bool("TAP 3"),
        ("M465E", "tap3_ms") => Num("TAP 3 TIME", 1.0, 2000.0, "ms", 1.0),
        ("M465E", "tap3_db") => Num("TAP 3 LEVEL", -60.0, 0.0, "dB", 0.5),
        ("M465E", "tap3_pan") => Num("TAP 3 PAN", -1.0, 1.0, "", 0.05),
        ("M465E", "tap4_on") => Bool("TAP 4"),
        ("M465E", "tap4_ms") => Num("TAP 4 TIME", 1.0, 2000.0, "ms", 1.0),
        ("M465E", "tap4_db") => Num("TAP 4 LEVEL", -60.0, 0.0, "dB", 0.5),
        ("M465E", "tap4_pan") => Num("TAP 4 PAN", -1.0, 1.0, "", 0.05),
        ("M465E", "feedback_pct") => Num("FEEDBACK", 0.0, 95.0, "%", 1.0),
        ("M465E", "damp_hz") => Num("DAMP", 500.0, 20000.0, "Hz", 10.0),
        ("M465E", "mix_pct") => Num("MIX", 0.0, 100.0, "%", 1.0),
        ("M465E", "sync") => Bool("SYNC"),
        ("M465E", "bpm") => Num("BPM", 40.0, 240.0, "", 1.0),
        ("M427", "delay_ms") => Num("DELAY", 0.1, 10.0, "ms", 0.01),
        ("M427", "depth_ms") => Num("DEPTH", 0.0, 10.0, "ms", 0.01),
        ("M427", "rate_hz") => Num("RATE", 0.02, 10.0, "Hz", 0.01),
        ("M427", "feedback_pct") => Num("FEEDBACK", -95.0, 95.0, "%", 1.0),
        ("M427", "mix_pct") => Num("MIX", 0.0, 100.0, "%", 1.0),
        ("M427", "wide") => Bool("WIDE"),
        ("M428", "shift_hz") => Num("SHIFT", -2000.0, 2000.0, "Hz", 0.01),
        ("M428", "mix_pct") => Num("MIX", 0.0, 100.0, "%", 1.0),
        ("CM-14", "octave") => Bool("OCT"),
        ("CM-14", "avg") => Num("AVG (0 FAST, 1 SLOW, 2 INF)", 0.0, 2.0, "", 1.0),
        ("CM-14", "weight") => Num("WEIGHT (0 Z, 1 A, 2 C)", 0.0, 2.0, "", 1.0),
        ("CM-14", "peak") => Bool("PEAK"),
        ("CM-14", "top_db") => Num("TOP", -60.0, 0.0, "dBFS", 1.0),
        ("CM-14", "reset") => Action("RESET"),
        ("CM-15", "avg_s") => Num("AVG", 0.5, 30.0, "s", 0.5),
        ("CM-15", "auto") => Bool("AUTO"),
        ("CM-15", "ch") => Num("CH", 1.0, 64.0, "", 1.0),
        ("CM-15", "view") => Num("VIEW (0 TF, 1 IR)", 0.0, 1.0, "", 1.0),
        ("CM-15", "reset") => Action("RESET"),
        ("M468S", "preset") => Num("PRESET (0 THRU, 1 SWAP L/R, 2 MONO, 3 L>BOTH, 4 R>BOTH, 5 FILM>SMPTE, 6 SMPTE>FILM; -1 none)", -1.0, 6.0, "", 1.0),
        ("M468S", "law_db") => Num("SUM LAW (3 or 6)", 3.0, 6.0, "dB", 3.0),
        ("M468S", "ch") => Num("CHANNELS (read only)", 0.0, 16.0, "", 1.0),
        // The McCurdy filters (Ward-Beck-Plugin-Core inserts/src/mccurdy.rs): switch positions, their meaning read only
        ("M462N" | "M462D" | "M462S", "high_step") => Num("HF (0 … 4 CUT 15 … 3, 5 FLAT, 6 … 10 BOOST 2 … 10)", 0.0, 10.0, "", 1.0),
        ("M462N" | "M462D" | "M462S", "low_step") => Num("LF (0 … 4 CUT 15 … 3, 5 FLAT, 6 … 10 BOOST 2 … 10)", 0.0, 10.0, "", 1.0),
        ("M462N" | "M462D", "presence_frequency") => Num("PRESENCE f", 700.0, 5000.0, "Hz", 1.0),
        ("M462N" | "M462D", "presence_quality") => Num("PRESENCE Q (0 MIN … 1 MAX)", 0.0, 1.0, "", 0.01),
        ("M462N" | "M462D", "presence_level") => Num("LEVEL", 0.0, 10.0, "dB", 0.1),
        ("M462N" | "M462D", "presence_boost") => Bool("LEVEL + (off: −)"),
        ("M462N" | "M462D", "hum_reject") => Bool("60 Hz REJ"),
        ("M462S", "presence_step") => Num("PRES (0 … 3 PRES 8 … 2, 4 FLAT, 5 … 8 MLF 2 … 8)", 0.0, 8.0, "", 1.0),
        ("M462S", "presence_high") => Bool("6K Hz (off: 3K Hz)"),
        ("M462T", "high_step") => Num("HF (0 … 4 CUT 10 … 2, 5 OFF, 6 … 10 BOOST 2 … 10)", 0.0, 10.0, "", 1.0),
        ("M462T", "middle_step") => Num("MID (0 … 4 CUT 10 … 2, 5 OFF, 6 … 10 BOOST 2 … 10)", 0.0, 10.0, "", 1.0),
        ("M462T", "low_step") => Num("LF (0 … 4 CUT 10 … 2, 5 OFF, 6 … 10 BOOST 2 … 10)", 0.0, 10.0, "", 1.0),
        ("M462T", "middle_low") => Bool("3 KHz (off: 6 KHz)"),
        _ => return None,
    })
}

/// Gives the path word of a rack id (M466.2 → m466-2). Why: a parameter's path is lower case, no dots.
fn slug(id: &str) -> String {
    id.to_ascii_lowercase().replace('.', "-")
}

/// Gives the parameters of rack module `id` from its DSP's settings now (their keys and types).
///
/// Why: lib.rs declares them when a module is made; a test checks them with no Tap.
pub(crate) fn of(id: &str, settings: &Value) -> Vec<Param> {
    let model = crate::model_of(id);
    let base = format!("racks/{}", slug(id));
    let id_json = Value::String(id.to_string()).to_string();
    let name = crate::face_number(id);
    let mut out = vec![Param::boolean("racks", format!("{base}/on"), format!("{name} · IN"))
        .read("/api/racks", format!("/racks/{id}/on"))
        .write("/api/racks", format!(r#"{{"id": {id_json}, "on": $v}}"#))];
    let Some(settings_map) = settings.as_object() else { return out };
    for (key, value) in settings_map {
        let path = format!("{base}/{key}");
        let read = format!("/racks/{id}/settings/{key}");
        let write = format!(r#"{{"id": {id_json}, "settings": {{"{key}": $v}}}}"#);
        let word = key.replace('_', " ").to_ascii_uppercase();
        let parameter = match known(model, key) {
            Some(Known::Num(l, lo, hi, unit, step)) => Param::number("racks", path, format!("{name} · {l}"), lo, hi, unit, step),
            Some(Known::Opts(l, o)) => Param::options("racks", path, format!("{name} · {l}"), o),
            Some(Known::Bool(l)) => Param::boolean("racks", path, format!("{name} · {l}")),
            Some(Known::Action(l)) => {
                out.push(Param::action("racks", path, format!("{name} · {l}")).write("/api/racks", format!(r#"{{"id": {id_json}, "settings": {{"{key}": true}}}}"#)));
                continue;
            }
            None => match value {
                Value::Bool(_) => Param::boolean("racks", path, format!("{name} · {word}")),
                Value::Number(_) => Param::number("racks", path, format!("{name} · {word}"), -OPEN, OPEN, "", 0.0),
                _ => continue,
            },
        };
        out.push(parameter.read("/api/racks", read).write("/api/racks", write));
    }
    out
}

/// Declares the parameters of rack module `id`. Why: lib.rs calls it when a module is made.
pub(crate) fn declare_module(id: &str, settings: &Value) {
    declare(of(id, settings));
}

/// Declares every model's first copy (M404, M466, M705E, M705C …). Why: plugin.rs calls it at plug time, so their
/// controls are there before any face is opened.
pub(crate) fn declare_models() {
    for module in wbs_insert_dsp::MODULES.iter() {
        if let Some(insert) = wbs_insert_dsp::Insert::new(module.id) {
            declare_module(module.id, &insert.dsp.settings());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn ctc1_controls_are_parameters_with_their_ranges() {
        let settings = json!({"insert": false, "room": "A", "rooms": {"A": {}}, "spkr_m": 0.42, "dist_m": 0.6, "head_m": 0.215, "depth": 100.0, "low_hz": 250.0});
        let parameters = of("CTC-1", &settings);
        let paths: Vec<&str> = parameters.iter().map(|parameter| parameter.path.as_str()).collect();
        assert_eq!(paths, ["racks/ctc-1/on", "racks/ctc-1/insert", "racks/ctc-1/room", "racks/ctc-1/spkr_m", "racks/ctc-1/dist_m", "racks/ctc-1/head_m", "racks/ctc-1/depth", "racks/ctc-1/low_hz"]);
        let speaker = parameters.iter().find(|parameter| parameter.path == "racks/ctc-1/spkr_m").unwrap();
        assert_eq!(speaker.kind.range(), Some((0.1, 5.0)));
        assert_eq!(speaker.label, "M705C · SPKR");
        assert_eq!(speaker.get, Some(("/api/racks".into(), "/racks/CTC-1/settings/spkr_m".into())));
        let (post, body) = speaker.body(&json!(0.5)).unwrap();
        assert_eq!((post.as_str(), body), ("/api/racks", json!({"id": "CTC-1", "settings": {"spkr_m": 0.5}})));
        let (_, body) = parameters[0].body(&json!(true)).unwrap();
        assert_eq!(body, json!({"id": "CTC-1", "on": true}));
    }

    #[test]
    fn a_copy_and_an_unknown_model_and_an_action() {
        let parameters = of("M466.2", &json!({"threshold_db": -20.0, "auto": true, "name": "x"}));
        assert_eq!(parameters.iter().map(|parameter| parameter.path.as_str()).collect::<Vec<_>>(), ["racks/m466-2/on", "racks/m466-2/threshold_db", "racks/m466-2/auto"]);
        assert_eq!(parameters[1].kind.range(), Some((-OPEN, OPEN)));
        let aec = of("AEC-1", &json!({"reset": false, "tail_ms": 200.0}));
        let reset = aec.iter().find(|parameter| parameter.path == "racks/aec-1/reset").unwrap();
        assert_eq!(reset.kind.name(), "action");
        assert_eq!(reset.body(&Value::Null).unwrap().1, json!({"id": "AEC-1", "settings": {"reset": true}}));
    }

    /// Why: the M705E's TAIL said 1000 milliseconds here while its DSP refuses more than 500: a client's value was then an error.
    #[test]
    fn the_cancellers_ranges_are_the_ones_their_dsp_takes() {
        for id in ["AEC-1", "CTC-1"] {
            let mut insert = wbs_insert_dsp::Insert::new(id).unwrap();
            let parameters = of(id, &insert.dsp.settings());
            let mut seen = 0;
            for parameter in parameters.iter().filter(|candidate| !candidate.path.ends_with("_gain_db") && !candidate.path.ends_with("_drive") && !candidate.path.ends_with("out_db")) {
                let Some((low, high)) = parameter.kind.range() else { continue };
                let key = parameter.path.rsplit('/').next().unwrap();
                // Only a value out of its own range counts: HEAD must also be less than speaker, whatever their ranges.
                let mut outside = |value: f64| insert.dsp.set(json!({key: value}).as_object().unwrap()).is_err_and(|error| error.contains("is outside"));
                assert!(!outside(low) && !outside(high), "{}: the DSP refuses an end of {low} … {high}", parameter.path);
                assert!(outside(low - 1.0) && outside(high + 1.0), "{}: the DSP takes more than {low} … {high}", parameter.path);
                seen += 1;
            }
            assert!(seen >= 4, "{id}: {seen} ranges checked");
        }
        let aec = of("AEC-1.2", &json!({"tail_ms": 200.0}));
        assert_eq!(aec[1].kind.range(), Some((20.0, 500.0)));
        assert_eq!((aec[1].label.as_str(), aec[1].path.as_str()), ("M705E.2 · TAIL", "racks/aec-1-2/tail_ms"));
    }

    #[test]
    fn every_model_declares() {
        for module in wbs_insert_dsp::MODULES.iter() {
            let insert = wbs_insert_dsp::Insert::new(module.id).unwrap();
            assert!(of(module.id, &insert.dsp.settings()).len() > 1, "{} has controls", module.id);
        }
    }
}
