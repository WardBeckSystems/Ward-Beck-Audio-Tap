// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The tests of the A and B settings of an equaliser (pair.rs), with no Tap and no audio thread. The test of the sound is
//! in worker_pass_tests.rs.

use super::*;
use crate::{json_of, Module};
use std::sync::Arc;

/// Gives a module of `id` that is in no rack.
fn module_of(id: &str) -> Shared {
    Arc::new(Mutex::new(Module::new(id).expect("a model")))
}

/// Does the pair's part of a POST with `fields`.
fn send(id: &str, module: &Shared, fields: Value) -> Result<(), String> {
    post(id, module, fields.as_object().expect("an object"))
}

/// Gives the setting in use.
fn in_use(module: &Shared) -> Setting {
    setting_of(&lock(module).insert)
}

/// Changes one control of the setting in use: the first number that takes another value. Gives its key.
fn move_a_control(module: &Shared) -> String {
    let before = in_use(module);
    for (key, value) in &before {
        let Some(number) = value.as_f64() else { continue };
        for step in [1.0, -1.0, 100.0] {
            let mut locked = lock(module);
            if locked.insert.dsp.set(json!({key.clone(): number + step}).as_object().unwrap()).is_ok() && setting_of(&locked.insert) != before {
                return key.clone();
            }
        }
    }
    panic!("no control of {} moved", lock(module).insert.module);
}

#[test]
fn the_equalisers_have_a_pair_and_no_control_named_as_the_in_key() {
    let equalisers: Vec<&str> = wbs_insert_dsp::MODULES.iter().map(|module| module.id).filter(|id| crate::word(id) == "Equalized" && *id != "M418").collect();
    let mut with_pair = MODELS.to_vec();
    with_pair.sort_unstable();
    let mut sorted = equalisers.clone();
    sorted.sort_unstable();
    assert_eq!(with_pair, sorted, "each equaliser, and not the crossover");
    for model in MODELS {
        assert!(has_pair(model) && has_pair(&format!("{model}.11")) && has_pair(&format!("{model}.2@Pauline")));
        assert!(!InsertSlot::new(model).unwrap().dsp.settings().as_object().unwrap().contains_key(IN_KEY), "{model}");
    }
    assert!(!has_pair("M418") && !has_pair("M466.2") && !has_pair("M404"));
}

#[test]
fn the_other_letter_and_back_gives_the_first_settings_for_each_model() {
    for model in MODELS {
        let id = format!("{model}.11");
        let module = module_of(&id);
        let first = in_use(&module);
        assert_eq!(json_of(&id, &module)["pair"], json!({"in_use": "A", "made": false, "same": false}), "{model}: B is not made");
        // the first press: B is a copy of A, so nothing of the sound changes
        send(&id, &module, json!({"use": "B"})).unwrap();
        assert_eq!(in_use(&module), first, "{model}: B starts as A");
        assert_eq!(json_of(&id, &module)["pair"], json!({"in_use": "B", "made": true, "same": true}));
        let key = move_a_control(&module);
        lock(&module).insert.on = false;
        let second = in_use(&module);
        assert_ne!(second[&key], first[&key]);
        assert_eq!(json_of(&id, &module)["pair"]["same"], false);
        send(&id, &module, json!({"use": "A"})).unwrap();
        assert_eq!(in_use(&module), first, "{model}: A is what it was, with its IN key");
        assert_eq!(json_of(&id, &module)["pair"], json!({"in_use": "A", "made": true, "same": false}));
        send(&id, &module, json!({"use": "b"})).unwrap();
        assert_eq!(in_use(&module), second, "{model}: B is what it was, and out");
        // the same letter again changes nothing
        send(&id, &module, json!({"use": "B"})).unwrap();
        assert_eq!(in_use(&module), second);
        assert!(lock(&module).leaving.is_none(), "with no source the change is direct");
    }
}

#[test]
fn copy_writes_the_setting_in_use_over_the_other() {
    let module = module_of("M462B.11");
    send("M462B.11", &module, json!({"use": "B"})).unwrap();
    move_a_control(&module);
    let second = in_use(&module);
    assert_eq!(send("M462B.11", &module, json!({"copy_to": "B"})).unwrap_err(), "M462B.11: B is in use; copy_to names the other letter, A");
    send("M462B.11", &module, json!({"copy_to": "A"})).unwrap();
    assert_eq!(json_of("M462B.11", &module)["pair"], json!({"in_use": "B", "made": true, "same": true}));
    send("M462B.11", &module, json!({"use": "A"})).unwrap();
    assert_eq!(in_use(&module), second, "A is now what B was");
    // a copy makes B when it was never made
    let fresh = module_of("M462.3");
    send("M462.3", &fresh, json!({"copy_to": "B"})).unwrap();
    assert_eq!(json_of("M462.3", &fresh)["pair"], json!({"in_use": "A", "made": true, "same": true}));
}

#[test]
fn what_is_not_a_pair_is_refused() {
    let compressor = module_of("M466.2");
    assert!(send("M466.2", &compressor, json!({"use": "B"})).unwrap_err().starts_with("M466.2 has no A and B settings"));
    assert!(json_of("M466.2", &compressor).get("pair").is_none(), "another module's answer is as it was");
    assert!(send("M418", &module_of("M418"), json!({"copy_to": "B"})).is_err(), "the crossover");
    let module = module_of("M462B");
    assert_eq!(send("M462B", &module, json!({"use": "C"})).unwrap_err(), "M462B: use is A or B");
    assert_eq!(send("M462B", &module, json!({"copy_to": 2})).unwrap_err(), "M462B: copy_to is A or B");
    assert_eq!(send("M462B", &module, json!({"pair": "B"})).unwrap_err(), "M462B: pair is an object: in_use, A, B");
    assert_eq!(send("M462B", &module, json!({"pair": {"in_use": "B", "B": null}})).unwrap_err(), "M462B: B cannot be taken away: it is to be in use");
    assert_eq!(send("M462B", &module, json!({"pair": {"A": null}})).unwrap_err(), "M462B: A cannot be taken away: A is the first setting");
    assert!(send("M462B", &module, json!({"pair": {"B": {"lf_gain_db": 999}}})).is_err(), "a value that the DSP refuses");
    assert_eq!(json_of("M462B", &module)["pair"], json!({"in_use": "A", "made": false, "same": false}), "a refusal changes nothing");
    // a POST with no word of the pair is not the pair's
    assert!(send("M466.2", &compressor, json!({"on": true})).is_ok());
}

#[test]
fn both_settings_are_set_at_once_and_the_second_is_taken_away() {
    let module = module_of("M462B.12");
    send("M462B.12", &module, json!({"pair": {"in_use": "B", "A": {"lf_gain_db": 3.0}, "B": {"lf_gain_db": -2.0, "module_in": false}}})).unwrap();
    assert_eq!((in_use(&module)["lf_gain_db"].clone(), in_use(&module)["module_in"].clone()), (json!(-2.0), json!(false)));
    assert_eq!(json_of("M462B.12", &module)["pair"], json!({"in_use": "B", "made": true, "same": false}));
    send("M462B.12", &module, json!({"use": "A"})).unwrap();
    assert_eq!((in_use(&module)["lf_gain_db"].clone(), in_use(&module)["module_in"].clone()), (json!(3.0), json!(true)));
    // only one letter named: the other stays; the values are put on what the letter has
    send("M462B.12", &module, json!({"pair": {"B": {"hf_gain_db": 1.0}}})).unwrap();
    send("M462B.12", &module, json!({"use": "B"})).unwrap();
    assert_eq!((in_use(&module)["lf_gain_db"].clone(), in_use(&module)["hf_gain_db"].clone()), (json!(-2.0), json!(1.0)));
    // B is taken away while A is in use
    send("M462B.12", &module, json!({"pair": {"in_use": "A", "B": null}})).unwrap();
    assert_eq!(json_of("M462B.12", &module)["pair"], json!({"in_use": "A", "made": false, "same": false}));
    assert_eq!(in_use(&module)["lf_gain_db"], json!(3.0));
    // B in use, never made: a copy of A
    let fresh = module_of("M462B.13");
    send("M462B.13", &fresh, json!({"pair": {"in_use": "B"}})).unwrap();
    assert_eq!(json_of("M462B.13", &fresh)["pair"], json!({"in_use": "B", "made": true, "same": true}));
}

#[test]
fn the_file_keeps_the_other_setting_and_an_older_file_is_one_setting() {
    let module = module_of("M462B.14");
    assert!(saved(&lock(&module).pair).is_none(), "with no B the entry is as an older Tap writes it");
    send("M462B.14", &module, json!({"pair": {"in_use": "B", "A": {"lf_gain_db": 3.0}, "B": {"lf_gain_db": -2.0}}})).unwrap();
    let kept = saved(&lock(&module).pair).expect("a pair");
    assert_eq!((kept["in_use"].clone(), kept["other"]["lf_gain_db"].clone(), kept["other"]["module_in"].clone()), (json!("B"), json!(3.0), json!(true)));
    // a Tap that starts: the setting in use comes from `settings`, as before; the pair gives the letter and the other
    let again = module_of("M462B.14");
    lock(&again).insert.dsp.set(json!({"lf_gain_db": -2.0}).as_object().unwrap()).unwrap();
    restore(&mut lock(&again), &kept);
    assert_eq!(json_of("M462B.14", &again)["pair"], json!({"in_use": "B", "made": true, "same": false}));
    send("M462B.14", &again, json!({"use": "A"})).unwrap();
    assert_eq!(in_use(&again)["lf_gain_db"], json!(3.0));
    // an older file has no pair: A is what was saved. A pair that is not readable is left out.
    let older = module_of("M462B.15");
    restore(&mut lock(&older), &json!({"in_use": "B"}));
    restore(&mut lock(&older), &json!({"in_use": "B", "other": {"lf_gain_db": 999.0}}));
    assert_eq!(json_of("M462B.15", &older)["pair"], json!({"in_use": "A", "made": false, "same": false}));
}

#[test]
fn the_pairs_answer_has_both_settings_and_every_band_of_the_parametric() {
    let put = |id: &str| {
        let module = module_of(id);
        lock(crate::state()).insert(id.into(), module.clone());
        module
    };
    let (with_second, without_second, parametric, compressor) = (put("M462B.921"), put("M462B.922"), put("M462P.921"), put("M466.921"));
    send("M462B.921", &with_second, json!({"pair": {"in_use": "B", "A": {"lf_gain_db": 3.0}, "B": {"lf_gain_db": -2.0}}})).unwrap();
    let answer = pairs();
    let told = &answer["pairs"];
    assert_eq!((told["M462B.921"]["path"].clone(), told["M462B.921"]["in_use"].clone()), (json!("racks/m462b-921"), json!("B")));
    assert_eq!((told["M462B.921"]["A"]["lf_gain_db"].clone(), told["M462B.921"]["B"]["lf_gain_db"].clone()), (json!(3.0), json!(-2.0)));
    assert!(told.get("M462B.922").is_none() && told.get("M466.921").is_none(), "no B, and no equaliser");
    // the M462P is always there: its bands are lists, so no parameters, and a snapshot keeps them from here
    let bands = told["M462P.921"]["A"].as_object().unwrap().values().filter_map(Value::as_array).map(Vec::len).max().unwrap_or(0);
    assert_eq!(bands, 32, "{}", told["M462P.921"]["A"]);
    assert!(told["M462P.921"]["B"].is_null());
    // a list goes to B and back whole
    send("M462P.921", &parametric, json!({"use": "B"})).unwrap();
    let first = in_use(&parametric);
    send("M462P.921", &parametric, json!({"use": "A"})).unwrap();
    assert_eq!(in_use(&parametric), first);
    // the racks' own answer has no values of the other setting
    let entry = json_of("M462B.921", &with_second);
    assert_eq!(entry["pair"].as_object().unwrap().keys().collect::<Vec<_>>(), ["in_use", "made", "same"]);
    lock(crate::state()).retain(|id, _| !["M462B.921", "M462B.922", "M462P.921", "M466.921"].contains(&id.as_str()));
    drop((without_second, compressor));
}

#[test]
fn the_fade_holds_the_old_sound_then_crosses_and_a_press_back_turns_it_round() {
    let rate = 48_000;
    let (settle, fade) = (1920, 960);
    let mut leaving = Leaving::new(InsertSlot::new("M462B").unwrap());
    let block = |leaving: &mut Leaving, frames: usize| {
        let mut heard = vec![vec![1.0_f32; frames]];
        leaving.blend(rate, &mut heard, &[vec![0.0; frames]]);
        heard.remove(0)
    };
    let held = block(&mut leaving, settle);
    assert!(held.iter().all(|sample| *sample == 0.0), "only the old one while the new filters settle");
    let crossed = block(&mut leaving, fade / 2);
    assert!(crossed.windows(2).all(|pair| pair[1] > pair[0] && pair[1] - pair[0] < 2.0 / fade as f32), "a ramp with no step");
    assert!((crossed[fade / 2 - 1] - 0.5).abs() < 0.01 && !leaving.is_over());
    // a press back at the middle: the weight of the new one is what the weight of the old one was
    let mut turned = Leaving { insert: InsertSlot::new("M462B").unwrap(), elapsed_frames: settle + fade / 4, spans: Some((settle, fade)), over: false };
    turned.turn_round();
    assert_eq!(turned.elapsed_frames, settle + fade * 3 / 4);
    let rest = block(&mut leaving, fade);
    assert!(leaving.is_over() && rest[fade - 1] == 1.0, "then only the new one");
    // a press back before the crossfade began: the old one was the only one heard, and is in use again
    let mut early = Leaving { insert: InsertSlot::new("M462B").unwrap(), elapsed_frames: 100, spans: Some((settle, fade)), over: false };
    early.turn_round();
    assert!(early.is_over());
}

#[test]
fn the_letter_is_a_parameter_that_covers_its_module() {
    let settings = InsertSlot::new("M462B").unwrap().dsp.settings();
    let parameters = crate::params::of("M462B.11", &settings);
    let letter = parameters.iter().find(|parameter| parameter.path == "racks/m462b-11/pair").expect("the parameter");
    assert_eq!((letter.label.as_str(), letter.kind.name(), letter.covers.as_deref()), ("M462B.11 · A / B", "enum", Some("racks/m462b-11/")));
    assert_eq!(letter.get, Some(("/api/racks".into(), "/racks/M462B.11/pair/in_use".into())));
    assert_eq!(letter.body(&json!("B")).unwrap(), ("/api/racks".to_string(), json!({"id": "M462B.11", "use": "B"})));
    assert!(parameters.iter().filter(|parameter| parameter.path != letter.path).all(|parameter| parameter.covers.is_none() && parameter.path.starts_with("racks/m462b-11/")));
    let compressor = crate::params::of("M466.2", &InsertSlot::new("M466").unwrap().dsp.settings());
    assert!(compressor.iter().all(|parameter| !parameter.path.ends_with("/pair")), "only the equalisers");
}
