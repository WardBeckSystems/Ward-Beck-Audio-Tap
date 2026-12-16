// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The events: the tick (each 100 ms while a program is on) reads what the hat blocks watch and fires the hats whose
//! value changed. A MIDI message fires the "when MIDI" hats.
//!
//! Why a separate file: the events decide when a script starts. The interpreter (blocks.rs) runs it. lib.rs calls
//! `tick` and `on_midi` from the LOGIC thread and from MIDI LEARN.

use crate::blocks::fire;
use crate::routes::get;
use crate::values::{fnum, fs, is07_value, is12_prop, num, pointer, truth};
use crate::{matches, midi, state, Mode, Program};
use serde_json::{json, Value};
use std::time::Instant;

/// Percent-encodes a query value. Why: an IS-12 device's href goes into the query of GET /api/is12.
fn quote(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// Gives the programs that are not OFF. Why: only those programs have events, and the LOGIC thread sleeps when none.
pub(crate) fn active() -> Vec<Program> {
    state().programs.iter().filter(|p| p.mode != Mode::Off).cloned().collect()
}

/// Does one tick: it reads what the events watch (tallies, IS-12 devices, API values), then fires the hats whose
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
    let since = state().tally_rev;
    if let Some(d) = get("/api/is07", &format!("since={since}")) {
        let mut s = state();
        let list: Vec<Value> = match &d["tallies"] {
            Value::Array(a) => a.clone(),
            Value::Object(o) => o.values().cloned().collect(),
            _ => vec![],
        };
        for t in list {
            if let Some(p) = t["path"].as_str() {
                s.tallies.insert(p.to_string(), t["value"].clone());
            }
        }
        s.tally_rev = d["rev"].as_u64().unwrap_or(s.tally_rev);
        s.wild = d["wild"].clone();
        s.rx = d["rx"].clone();
    }
    let ticks = {
        let mut s = state();
        s.ticks += 1;
        s.ticks
    };
    // Read the IS-12 devices and the API values that a program reads: once each 1 s.
    if ticks % 10 == 1 {
        let (hrefs, paths): (Vec<String>, Vec<String>) = {
            let s = state();
            (s.is12.keys().cloned().collect(), s.api.keys().cloned().collect())
        };
        for h in hrefs {
            let q = format!("open={}", quote(&h));
            if let Some(objs) = get("/api/is12", &q).and_then(|d| d.pointer("/receive/open/objects").cloned()) {
                if objs.as_array().map(|a| !a.is_empty()).unwrap_or(false) {
                    state().is12.insert(h, objs);
                }
            }
        }
        for p in paths {
            if let Some(v) = get(&p, "") {
                state().api.insert(p, v);
            }
        }
    }
    panel(&on);
    let now = Instant::now();
    for p in &on {
        for hat in p.tops() {
            let f = |k: &str| fs(&hat, k);
            let hid = format!("{}:{}", p.id, hat["id"].as_str().unwrap_or_default());
            match hat["type"].as_str().unwrap_or_default() {
                "wbs_when_every" => {
                    let ms = fnum(&hat, "MS").max(100.0);
                    let due = state().last_every.get(&hid).map(|t| t.elapsed().as_secs_f64() * 1000.0 >= ms).unwrap_or(true);
                    if due {
                        state().last_every.insert(hid, now);
                        fire(p, &hat, format!("every {} ms", f("MS")), 0.0);
                    }
                }
                "wbs_when_tally" => {
                    let (pat, edge) = (f("PATH"), f("EDGE"));
                    let hits: Vec<(String, bool)> = state().tallies.iter().filter(|(k, _)| matches(&pat, k)).map(|(k, v)| (k.clone(), truth(v))).collect();
                    let mut why = None;
                    {
                        let mut s = state();
                        for (path, on_now) in hits {
                            let key = format!("{hid}|{path}");
                            let was = s.seen.insert(key, on_now.to_string());
                            if let Some(was) = was {
                                if was != on_now.to_string() && why.is_none() && (edge == "change" || (edge == "on") == on_now) {
                                    why = Some(format!("{path} turned {}", if on_now { "on" } else { "off" }));
                                }
                            }
                        }
                    }
                    if let Some(w) = why {
                        fire(p, &hat, w, 0.0);
                    }
                }
                "wbs_when_is07" | "wbs_when_is12" | "wbs_when_api" => {
                    let v = {
                        let mut s = state();
                        match hat["type"].as_str().unwrap_or_default() {
                            "wbs_when_is07" => is07_value(&s, &f("SOURCE")),
                            "wbs_when_is12" => {
                                let v = is12_prop(s.is12.get(&f("HREF")), fnum(&hat, "OID") as u64, &f("PROP"));
                                s.is12.entry(f("HREF")).or_insert(Value::Null);
                                v
                            }
                            _ => {
                                let v = s.api.get(&f("PATH")).and_then(|v| pointer(v, &f("PTR")).cloned()).unwrap_or(Value::Null);
                                s.api.entry(f("PATH")).or_insert(Value::Null);
                                v
                            }
                        }
                    };
                    if v.is_null() {
                        continue;
                    }
                    let now = v.to_string();
                    let was = state().seen.insert(hid.clone(), now.clone());
                    if was.is_some_and(|w| w != now) {
                        let what = if hat["type"] == "wbs_when_is07" { f("SOURCE") } else if hat["type"] == "wbs_when_is12" { f("PROP") } else { format!("{} {}", f("PATH"), f("PTR")) };
                        fire(p, &hat, format!("{what} = {v}"), num(&v));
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
    let Some((kind, n, v, ch)) = midi::parse(bytes) else { return };
    {
        let mut s = state();
        if s.learn {
            s.learn = false;
            s.rev += 1;
            s.learned = Some(json!({"rev": s.rev, "port": port, "kind": kind, "num": n, "ch": ch, "value": v}));
            return;
        }
    }
    for p in active() {
        for hat in p.tops() {
            if hat["type"] != "wbs_when_midi" || fs(&hat, "KIND") != kind || fnum(&hat, "NUM") as u8 != n || fnum(&hat, "CH") as u8 != ch {
                continue;
            }
            let want = fs(&hat, "PORT");
            if want != "*" && !want.is_empty() && want != port {
                continue;
            }
            fire(&p, &hat, format!("MIDI {kind} {n} = {v} ch {ch} from {port}"), v as f64);
        }
    }
}

/// Tells whether a block of the touch panel is in the JSON `v` of a program. Why: the tick reads the panel only then.
fn has_panel(v: &Value) -> bool {
    match v {
        Value::Object(o) => o.get("type").and_then(Value::as_str).is_some_and(|t| t.starts_with("wbs_panel_") || t == "wbs_when_panel") || o.values().any(has_panel),
        Value::Array(a) => a.iter().any(has_panel),
        _ => false,
    }
}

/// Reads the touch panel (TOUCH PANEL BUILDER, /api/touchpanel/events): the values, and each press, release and
/// change since the last tick. It fires the "when touch panel" hats in the order of the events.
///
/// Why: the panel gives numbered events, not only values. A button that a hand presses and releases between two ticks
/// still starts its script. The first read only takes the number, so a press from before the program was on fires nothing.
fn panel(on: &[Program]) {
    if !on.iter().any(|p| has_panel(&p.ws)) {
        state().panel_seq = None;
        return;
    }
    let since = state().panel_seq;
    let Some(d) = get("/api/touchpanel/events", &since.map(|n| format!("since={n}")).unwrap_or_default()) else { return };
    {
        let mut s = state();
        s.panel_seq = d["seq"].as_u64();
        s.panel = d["values"].as_object().cloned().unwrap_or_default();
    }
    for e in d["events"].as_array().into_iter().flatten() {
        let (id, what) = (e["id"].as_str().unwrap_or_default(), e["what"].as_str().unwrap_or_default());
        for p in on {
            for hat in p.tops() {
                if panel_hit(&hat, id, what) {
                    fire(p, &hat, format!("{id} {what} {}", if what == "change" { e["value"].to_string() } else { String::new() }).trim().to_string(), num(&e["value"]));
                }
            }
        }
    }
}

/// Tells whether the hat waits for event `what` of control `id`. Why: `panel` and the test use the same rule.
pub(crate) fn panel_hit(hat: &Value, id: &str, what: &str) -> bool {
    hat["type"] == "wbs_when_panel" && fs(hat, "CONTROL") == id && fs(hat, "EDGE") == what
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
        let ws = json!({"blocks": {"blocks": [{"type": "wbs_when_every", "next": {"block": {"type": "controls_if", "inputs": {"IF0": {"block": {"type": "wbs_panel_value"}}}}}}]}});
        assert!(has_panel(&ws));
        assert!(!has_panel(&json!({"blocks": {"blocks": [{"type": "wbs_when_midi"}]}})));
    }
}
