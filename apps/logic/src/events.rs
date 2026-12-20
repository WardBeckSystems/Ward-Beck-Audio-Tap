// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The events: the tick (each 100 milliseconds while a program is on) reads what the hat blocks watch and fires the hats whose
//! value changed. A MIDI (Musical Instrument Digital Interface) message fires the "when MIDI" hats.
//!
//! Why a separate file: the events decide when a script starts. The interpreter (blocks.rs) runs it. lib.rs calls
//! `tick` and `on_midi` from the LOGIC thread and from MIDI LEARN.

use crate::blocks::fire;
use crate::routes::get;
use crate::values::{field_number, field_text, is07_value, is12_property, number_of, pointer, truth};
use crate::{matches, midi, state, Mode, Program};
use serde_json::{json, Value};
use std::time::Instant;

/// Percent-encodes a query value. Why: an IS-12 device's href goes into the query of GET /api/is12.
fn quote(text: &str) -> String {
    text.bytes().map(|byte| if byte.is_ascii_alphanumeric() || b"-_.~".contains(&byte) { (byte as char).to_string() } else { format!("%{byte:02X}") }).collect()
}

/// Gives the programs that are not OFF. Why: only those programs have events, and the LOGIC thread sleeps when none.
pub(crate) fn active() -> Vec<Program> {
    state().programs.iter().filter(|program| program.mode != Mode::Off).cloned().collect()
}

/// Does one tick: it reads what the events watch (tallies, IS-12 devices, API (Application Programming Interface) values), then fires the hats whose
/// value changed.
///
/// Why: the hats "when every", "when tally", "when IS-07", "when IS-12" and "when API" fire from the tick.
/// The tick reads the IS-12 devices and the API paths each 1 s only (each 10th tick), to keep the load low.
pub(crate) fn tick() {
    let on = active();
    if on.is_empty() {
        return;
    }
    // Read the changes of the tallies since the last read.
    let since = state().tally_revision;
    if let Some(answer) = get("/api/is07", &format!("since={since}")) {
        let mut state_now = state();
        let list: Vec<Value> = match &answer["tallies"] {
            Value::Array(array) => array.clone(),
            Value::Object(object) => object.values().cloned().collect(),
            _ => vec![],
        };
        for tally in list {
            if let Some(path) = tally["path"].as_str() {
                state_now.tallies.insert(path.to_string(), tally["value"].clone());
            }
        }
        state_now.tally_revision = answer["rev"].as_u64().unwrap_or(state_now.tally_revision);
        state_now.wild = answer["wild"].clone();
        state_now.tally_in = answer["rx"].clone();
    }
    let ticks = {
        let mut state_now = state();
        state_now.ticks += 1;
        state_now.ticks
    };
    // Read the IS-12 devices and the API values that a program reads: once each 1 s.
    if ticks % 10 == 1 {
        let (hrefs, paths): (Vec<String>, Vec<String>) = {
            let state_now = state();
            (state_now.is12.keys().cloned().collect(), state_now.api.keys().cloned().collect())
        };
        for href in hrefs {
            let query = format!("open={}", quote(&href));
            if let Some(objects) = get("/api/is12", &query).and_then(|answer| answer.pointer("/receive/open/objects").cloned()) {
                if objects.as_array().map(|array| !array.is_empty()).unwrap_or(false) {
                    state().is12.insert(href, objects);
                }
            }
        }
        for path in paths {
            if let Some(value) = get(&path, "") {
                state().api.insert(path, value);
            }
        }
    }
    panel(&on);
    let now = Instant::now();
    for program in &on {
        for hat in program.tops() {
            let field_of = |key: &str| field_text(&hat, key);
            let hat_key = format!("{}:{}", program.id, hat["id"].as_str().unwrap_or_default());
            match hat["type"].as_str().unwrap_or_default() {
                "wbs_when_every" => {
                    let interval_milliseconds = field_number(&hat, "MS").max(100.0);
                    let due = state().last_every.get(&hat_key).map(|tally| tally.elapsed().as_secs_f64() * 1000.0 >= interval_milliseconds).unwrap_or(true);
                    if due {
                        state().last_every.insert(hat_key, now);
                        fire(program, &hat, format!("every {} ms", field_of("MS")), 0.0);
                    }
                }
                "wbs_when_tally" => {
                    let (pattern, edge) = (field_of("PATH"), field_of("EDGE"));
                    let hits: Vec<(String, bool)> = state().tallies.iter().filter(|(key, _)| matches(&pattern, key)).map(|(key, value)| (key.clone(), truth(value))).collect();
                    let mut why = None;
                    {
                        let mut state_now = state();
                        for (tally_path, on_now) in hits {
                            let key = format!("{hat_key}|{tally_path}");
                            let was = state_now.seen.insert(key, on_now.to_string());
                            if let Some(was) = was {
                                if was != on_now.to_string() && why.is_none() && (edge == "change" || (edge == "on") == on_now) {
                                    why = Some(format!("{tally_path} turned {}", if on_now { "on" } else { "off" }));
                                }
                            }
                        }
                    }
                    if let Some(reason) = why {
                        fire(program, &hat, reason, 0.0);
                    }
                }
                "wbs_when_is07" | "wbs_when_is12" | "wbs_when_api" => {
                    let value = {
                        let mut state_now = state();
                        match hat["type"].as_str().unwrap_or_default() {
                            "wbs_when_is07" => is07_value(&state_now, &field_of("SOURCE")),
                            "wbs_when_is12" => {
                                let value = is12_property(state_now.is12.get(&field_of("HREF")), field_number(&hat, "OID") as u64, &field_of("PROP"));
                                state_now.is12.entry(field_of("HREF")).or_insert(Value::Null);
                                value
                            }
                            _ => {
                                let value = state_now.api.get(&field_of("PATH")).and_then(|value| pointer(value, &field_of("PTR")).cloned()).unwrap_or(Value::Null);
                                state_now.api.entry(field_of("PATH")).or_insert(Value::Null);
                                value
                            }
                        }
                    };
                    if value.is_null() {
                        continue;
                    }
                    let now = value.to_string();
                    let was = state().seen.insert(hat_key.clone(), now.clone());
                    if was.is_some_and(|reason| reason != now) {
                        let what = if hat["type"] == "wbs_when_is07" { field_of("SOURCE") } else if hat["type"] == "wbs_when_is12" { field_of("PROP") } else { format!("{} {}", field_of("PATH"), field_of("PTR")) };
                        fire(program, &hat, format!("{what} = {value}"), number_of(&value));
                    }
                }
                _ => {}
            }
        }
    }
}

/// Takes a MIDI message from `port`. MIDI LEARN takes the message when it waits for one. Else each "when MIDI" hat
/// that matches fires with the message's value.
///
/// Why: a MIDI surface can start a script, and MIDI LEARN fills a block's fields from a key that the user presses.
pub(crate) fn on_midi(port: &str, bytes: &[u8]) {
    let Some((kind, number, value, channel)) = midi::parse(bytes) else { return };
    {
        let mut state_now = state();
        if state_now.learn {
            state_now.learn = false;
            state_now.revision += 1;
            state_now.learned = Some(json!({"rev": state_now.revision, "port": port, "kind": kind, "num": number, "ch": channel, "value": value}));
            return;
        }
    }
    for program in active() {
        for hat in program.tops() {
            if hat["type"] != "wbs_when_midi" || field_text(&hat, "KIND") != kind || field_number(&hat, "NUM") as u8 != number || field_number(&hat, "CH") as u8 != channel {
                continue;
            }
            let want = field_text(&hat, "PORT");
            if want != "*" && !want.is_empty() && want != port {
                continue;
            }
            fire(&program, &hat, format!("MIDI {kind} {number} = {value} ch {channel} from {port}"), value as f64);
        }
    }
}

/// Tells whether a block of the touch panel is in the JSON (JavaScript Object Notation) `value` of a program. Why: the tick reads the panel only then.
fn has_panel(value: &Value) -> bool {
    match value {
        Value::Object(object) => object.get("type").and_then(Value::as_str).is_some_and(|kind| kind.starts_with("wbs_panel_") || kind == "wbs_when_panel") || object.values().any(has_panel),
        Value::Array(array) => array.iter().any(has_panel),
        _ => false,
    }
}

/// Reads the touch panel (TOUCH PANEL BUILDER, /api/touchpanel/events): the values, and each press, release and
/// change since the last tick. It fires the "when touch panel" hats in the order of the events.
///
/// Why: the panel gives numbered events, not only values. A button that a hand presses and releases between two ticks
/// still starts its script. The first read only takes the number, so a press from before the program was on fires nothing.
fn panel(on: &[Program]) {
    if !on.iter().any(|program| has_panel(&program.workspace)) {
        state().panel_sequence = None;
        return;
    }
    let since = state().panel_sequence;
    let Some(answer) = get("/api/touchpanel/events", &since.map(|sequence| format!("since={sequence}")).unwrap_or_default()) else { return };
    {
        let mut state_now = state();
        state_now.panel_sequence = answer["seq"].as_u64();
        state_now.panel = answer["values"].as_object().cloned().unwrap_or_default();
    }
    for event in answer["events"].as_array().into_iter().flatten() {
        let (id, what) = (event["id"].as_str().unwrap_or_default(), event["what"].as_str().unwrap_or_default());
        for program in on {
            for hat in program.tops() {
                if panel_hit(&hat, id, what) {
                    fire(program, &hat, format!("{id} {what} {}", if what == "change" { event["value"].to_string() } else { String::new() }).trim().to_string(), number_of(&event["value"]));
                }
            }
        }
    }
}

/// Tells whether the hat waits for event `what` of control `id`. Why: `panel` and the test use the same rule.
pub(crate) fn panel_hit(hat: &Value, id: &str, what: &str) -> bool {
    hat["type"] == "wbs_when_panel" && field_text(hat, "CONTROL") == id && field_text(hat, "EDGE") == what
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_panel_hat_waits_for_its_own_event() {
        let hat = json!({"type": "wbs_when_panel", "fields": {"CONTROL": "button-6", "EDGE": "press"}});
        assert!(panel_hit(&hat, "button-6", "press"));
        assert!(!panel_hit(&hat, "button-6", "release") && !panel_hit(&hat, "button-60", "press"));
        // The block is found at any depth: here a value in an IF under another hat.
        let workspace = json!({"blocks": {"blocks": [{"type": "wbs_when_every", "next": {"block": {"type": "controls_if", "inputs": {"IF0": {"block": {"type": "wbs_panel_value"}}}}}}]}});
        assert!(has_panel(&workspace));
        assert!(!has_panel(&json!({"blocks": {"blocks": [{"type": "wbs_when_midi"}]}})));
    }
}
