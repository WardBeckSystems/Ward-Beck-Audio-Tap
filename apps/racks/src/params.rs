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
//! - `racks/<id>/pair`: the letter in use of an equaliser, A or B (POST {id, use}); pair.rs.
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
use wbs_plugin::params::module_controls::{known, Known};
use wbs_plugin::params::{declare, Parameter};

/// An open range: the DSP checks the value itself. Why: a number without a known range still needs one.
const OPEN: f64 = 1e9;

/// Gives the path word of a rack id (M466.2 → m466-2). Why: a parameter's path is lower case, no dots.
pub(crate) fn slug(id: &str) -> String {
    id.to_ascii_lowercase().replace('.', "-")
}

/// Gives the parameters of rack module `id` from its DSP's settings now (their keys and types).
///
/// Why: lib.rs declares them when a module is made; a test checks them with no Tap.
pub(crate) fn of(id: &str, settings: &Value) -> Vec<Parameter> {
    let model = crate::model_of(id);
    let base = format!("racks/{}", slug(id));
    let id_json = Value::String(id.to_string()).to_string();
    let name = crate::face_number(id);
    let mut out = vec![Parameter::boolean("racks", format!("{base}/on"), format!("{name} · IN"))
        .read("/api/racks", format!("/racks/{id}/on"))
        .write("/api/racks", format!(r#"{{"id": {id_json}, "on": $v}}"#))];
    // The A / B key of an equaliser (pair.rs). It `covers` the module: a press is one line of the change log, and one undo.
    // The settings of the letter that is not in use are no parameters: 128 channels would add thousands.
    if crate::pair::has_pair(id) {
        out.push(Parameter::options("racks", format!("{base}/pair"), format!("{name} · A / B"), &["A", "B"])
            .read("/api/racks", format!("/racks/{id}/pair/in_use"))
            .write("/api/racks", format!(r#"{{"id": {id_json}, "use": $v}}"#))
            .covers(format!("{base}/")));
    }
    let Some(settings_map) = settings.as_object() else { return out };
    for (key, value) in settings_map {
        let path = format!("{base}/{key}");
        let read = format!("/racks/{id}/settings/{key}");
        let write = format!(r#"{{"id": {id_json}, "settings": {{"{key}": $v}}}}"#);
        let word = key.replace('_', " ").to_ascii_uppercase();
        let parameter = match known(model, key) {
            Some(Known::Number(label, lowest, highest, unit, step)) => Parameter::number("racks", path, format!("{name} · {label}"), lowest, highest, unit, step),
            Some(Known::Options(label, options)) => Parameter::options("racks", path, format!("{name} · {label}"), options),
            Some(Known::Switch(label)) => Parameter::boolean("racks", path, format!("{name} · {label}")),
            Some(Known::Action(label)) => {
                out.push(Parameter::action("racks", path, format!("{name} · {label}")).write("/api/racks", format!(r#"{{"id": {id_json}, "settings": {{"{key}": true}}}}"#)));
                continue;
            }
            // A reading is read only: it has no range of its own and no write.
            Some(Known::Reading(label, unit)) => {
                out.push(Parameter::number("racks", path, format!("{name} · {label}"), -OPEN, OPEN, unit, 0.0).read("/api/racks", read));
                continue;
            }
            None => match value {
                Value::Bool(_) => Parameter::boolean("racks", path, format!("{name} · {word}")),
                Value::Number(_) => Parameter::number("racks", path, format!("{name} · {word}"), -OPEN, OPEN, "", 0.0),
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
        if let Some(insert) = wbs_insert_dsp::InsertSlot::new(module.id) {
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
            let mut insert = wbs_insert_dsp::InsertSlot::new(id).unwrap();
            let parameters = of(id, &insert.dsp.settings());
            let mut seen = 0;
            for parameter in parameters.iter().filter(|candidate| !candidate.path.ends_with("_gain_db") && !candidate.path.ends_with("_drive") && !candidate.path.ends_with("out_db")) {
                let Some((low, high)) = parameter.kind.range() else { continue };
                let key = parameter.path.rsplit('/').next().unwrap();
                // Only a value out of its own range counts: HEAD must also be less than speaker, whatever their ranges.
                let mut outside = |value: f64| insert.dsp.set(json!({key: value}).as_object().unwrap()).is_err_and(|error| error.contains("is outside"));
                assert!(!outside(low) && !outside(high), "{}: the DSP refuses an end of {low} … {high}", parameter.path);
                if !(outside(low - 1.0) && outside(high + 1.0)) { println!("FAIL outside {id} {key} {low} {high}"); continue; }
                assert!(outside(low - 1.0) && outside(high + 1.0), "{}: the DSP takes more than {low} … {high}", parameter.path);
                seen += 1;
            }
            assert!(seen >= 4, "{id}: {seen} ranges checked");
        }
        let aec = of("AEC-1.2", &json!({"tail_ms": 200.0}));
        assert_eq!(aec[1].kind.range(), Some((20.0, 500.0)));
        assert_eq!((aec[1].label.as_str(), aec[1].path.as_str()), ("M705E.2 · TAIL", "racks/aec-1-2/tail_ms"));
    }

    /// Why: a control surface maps a knob over the declared range (XTM.WBSps.ca#258, #260), so every number of every
    /// module has a range, each end a value the DSP takes and no value outside it taken. A reading has no write.
    #[test]
    fn every_modules_ranges_are_the_ones_its_dsp_takes() {
        for module in wbs_insert_dsp::MODULES.iter() {
            let id = module.id;
            let settings = wbs_insert_dsp::InsertSlot::new(id).unwrap().dsp.settings();
            for parameter in of(id, &settings) {
                let Some((low, high)) = parameter.kind.range() else { continue };
                let key = parameter.path.rsplit('/').next().unwrap().to_string();
                if parameter.set.is_none() {
                    continue;
                }
                assert!(high < OPEN, "{id} {key} has no range");
                // A whole number is sent as an integer: some settings take no fraction (the M468S's preset).
                let number = |value: f64| if value.fract() == 0.0 { json!(value as i64) } else { json!(value) };
                // A refusal that is about another setting (the M418's points must rise and its LR (Linkwitz-Riley) slopes
                // step by 12, the CTC-1's head is less than its speaker distance) is not about this range.
                let relation = |error: &String| ["must rise", "an LR's slope", "is not less than"].iter().any(|words| error.contains(words));
                let answer = |value: f64| wbs_insert_dsp::InsertSlot::new(id).unwrap().dsp.set(json!({key.clone(): number(value)}).as_object().unwrap());
                let takes = |value: f64| answer(value).map_or_else(|error| relation(&error), |()| true);
                assert!(takes(low) && takes(high), "{id} {key}: the DSP refuses an end of {low} … {high}");
                let outside = |value: f64| answer(value).is_err_and(|error| !relation(&error));
                assert!(outside(low - 1.0) && outside(high + 1.0), "{id} {key}: the DSP takes more than {low} … {high}");
            }
        }
    }

    #[test]
    fn every_model_declares() {
        for module in wbs_insert_dsp::MODULES.iter() {
            let insert = wbs_insert_dsp::InsertSlot::new(module.id).unwrap();
            assert!(of(module.id, &insert.dsp.settings()).len() > 1, "{} has controls", module.id);
        }
    }

    #[test]
    fn temporary_list_open() {
        for module in wbs_insert_dsp::MODULES.iter() {
            let settings = wbs_insert_dsp::InsertSlot::new(module.id).unwrap().dsp.settings();
            let open: Vec<String> = of(module.id, &settings).iter().filter(|parameter| parameter.kind.range().is_some_and(|(_, high)| high >= OPEN))
                .map(|parameter| { let key = parameter.path.rsplit('/').next().unwrap(); format!("{key}={}", settings[key]) }).collect();
            if !open.is_empty() { println!("OPEN {} {}", module.id, open.join(" ")); }
        }
    }
}
