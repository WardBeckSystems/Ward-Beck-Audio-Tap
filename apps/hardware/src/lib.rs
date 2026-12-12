// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Hardware outputs: every sound card output (PipeWire sink) the host has, what each one is
//! listening to, and a crosspoint per (source, output) that is a real PipeWire loopback.
//!
//!   GET  /api/hw  -> {"outputs": [...], "sources": [...], "links": [...]}
//!   POST /api/hw  {"source": "<source name>", "sink": "<sink name>", "on": true|false}
//!
//! Sources are the TAP buses (heard through their monitors) and the hardware inputs.
//! Links made here carry `wbs_hwout` in their arguments, so the TAP's teardown (which unloads
//! every module whose arguments mention `wbs_`) removes them, while `apply_routes` (which only
//! rebuilds the TAP's own managed loopbacks) leaves them alone. Links the TAP made itself (the
//! speaker leg) are listed too and can be switched off from here.

// Plugged into the host: routes, services and start-up (plugin.rs).
pub mod plugin;
pub use plugin::plug;

use serde_json::{json, Value};

use wbs_common::pactl::{run_cmd, run_mut};

const MARK: &str = "sink_input_properties=media.name=wbs_hwout";

fn pactl_json(what: &str) -> Vec<Value> {
    let (code, out, _) = run_cmd(&["pactl", "-f", "json", "list", what]);
    if code != 0 {
        return Vec::new();
    }
    serde_json::from_str::<Value>(&out).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default()
}

fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string()
}

/// ALSA card number and name ("0", "HDA NVidia"), as /proc/asound/cards lists them.
fn card(v: &Value) -> (String, String) {
    let p = v.get("properties");
    let g = |k: &str| p.and_then(|p| p.get(k)).and_then(|x| x.as_str()).unwrap_or("").to_string();
    (g("alsa.card"), g("alsa.card_name"))
}

/// (module id, source, sink, made here) for every module-loopback.
pub fn loopbacks(mods: &str) -> Vec<(String, String, String, bool)> {
    mods.lines()
        .filter_map(|l| {
            let p: Vec<&str> = l.split('\t').collect();
            if p.len() < 3 || p[1] != "module-loopback" {
                return None;
            }
            let arg = |k: &str| p[2].split_whitespace().find_map(|a| a.strip_prefix(k)).unwrap_or("").to_string();
            Some((p[0].to_string(), arg("source="), arg("sink="), p[2].contains("wbs_hwout")))
        })
        .collect()
}

pub fn status() -> Value {
    let default_sink = run_cmd(&["pactl", "get-default-sink"]).1.trim().to_string();
    let outputs: Vec<Value> = pactl_json("sinks")
        .iter()
        .filter(|x| !s(x, "name").starts_with("wbs_"))
        .map(|x| {
            let name = s(x, "name");
            let (card, card_name) = card(x);
            json!({
                "name": name,
                "label": s(x, "description"),
                "card": card,
                "card_name": card_name,
                "state": s(x, "state"),
                "virtual": name.contains("snd_aloop") || name.contains("null") || name.starts_with("XTM_"),
                "default": name == default_sink,
            })
        })
        .collect();
    // Rows: the TAP's two outputs to hardware ("Ward-Beck TAP: HW 1 (Speakers)" -> tag "HW 1",
    // label "Speakers"), then the hardware inputs.
    let mut sources: Vec<Value> = wbs_plugin::buses::WBS_SINKS
        .iter()
        .filter(|(bus, ..)| *bus == wbs_plugin::buses::HW1 || *bus == wbs_plugin::buses::HW2)
        .map(|(bus, desc, _)| {
            let after = desc.split_once(": ").map_or(*desc, |x| x.1);
            let (tag, label) = after.split_once(" (").unwrap_or((after, ""));
            json!({"name": format!("{bus}.monitor"), "tag": tag, "label": label.trim_end_matches(')'), "kind": "out"})
        })
        .collect();
    for x in pactl_json("sources") {
        let name = s(&x, "name");
        if name.ends_with(".monitor") || name.starts_with("wbs_") || name.starts_with("XTM_") {
            continue;
        }
        let (card, card_name) = card(&x);
        sources.push(json!({"name": name, "label": s(&x, "description"), "card": card, "card_name": card_name, "kind": "input"}));
    }
    let mods = run_cmd(&["pactl", "list", "short", "modules"]).1;
    let links: Vec<Value> = loopbacks(&mods)
        .into_iter()
        .map(|(id, src, sink, ours)| json!({"module": id, "source": src, "sink": sink, "tap": !ours}))
        .collect();
    remember(&outputs, &sources);
    json!({"outputs": outputs, "sources": sources, "links": links, "default_sink": default_sink})
}

/// Make or break the crosspoint (source -> sink). Returns the new status.
pub fn set(source: &str, sink: &str, on: bool) -> Result<Value, String> {
    let ok = |n: &str| !n.is_empty() && n.chars().all(|c| c.is_ascii_alphanumeric() || "._-:".contains(c));
    if !ok(source) || !ok(sink) {
        return Err("bad source or sink name".into());
    }
    let mods = run_cmd(&["pactl", "list", "short", "modules"]).1;
    let existing: Vec<String> = loopbacks(&mods)
        .into_iter()
        .filter(|(_, src, snk, _)| src == source && snk == sink)
        .map(|(id, ..)| id)
        .collect();
    if on && existing.is_empty() {
        let (code, _, err) = run_mut(&[
            "pactl", "load-module", "module-loopback",
            &format!("source={source}"), &format!("sink={sink}"),
            "latency_msec=40", "source_dont_move=true", "sink_dont_move=true", MARK,
        ]);
        if code != 0 && code != -1 {
            return Err(format!("load-module failed: {}", err.trim()));
        }
    } else if !on {
        for id in existing {
            run_mut(&["pactl", "unload-module", &id]);
        }
    }
    Ok(status())
}

/// The sound cards' outputs and inputs as last seen: (kind, name, label, card, card name), scanned at most every 30 s
/// (GET /api/plugins asks; GET /api/hw refreshes it with every scan of its own).
static CARDS: std::sync::Mutex<Option<(std::time::Instant, Vec<(&'static str, String, String, String, String)>)>> = std::sync::Mutex::new(None);

fn remember(outputs: &[Value], sources: &[Value]) {
    let g = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
    let mut list = Vec::new();
    for o in outputs.iter().filter(|o| o["virtual"] != true) {
        list.push(("sound-card-output", g(o, "name"), g(o, "label"), g(o, "card"), g(o, "card_name")));
    }
    for i in sources.iter().filter(|i| i["kind"] == "input") {
        list.push(("sound-card-input", g(i, "name"), g(i, "label"), g(i, "card"), g(i, "card_name")));
    }
    *CARDS.lock().unwrap_or_else(|e| e.into_inner()) = Some((std::time::Instant::now(), list));
}

fn cards() -> Vec<(&'static str, String, String, String, String)> {
    let fresh = |c: &Option<(std::time::Instant, Vec<_>)>| c.as_ref().is_some_and(|(t, _)| t.elapsed().as_secs() < 30);
    if !fresh(&CARDS.lock().unwrap_or_else(|e| e.into_inner())) {
        let _ = status();
    }
    CARDS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|(_, l)| l.clone()).unwrap_or_default()
}

/// The grid's own devices (GET /api/plugins): the TAP's two outputs to hardware (HW 1 speakers, HW 2 cue / phones),
/// each a row of the crosspoint, then every sound card output and input (a column, or a row, of the crosspoint).
pub fn devices() -> Vec<wbs_plugin::Device> {
    let mut d = tap_rows();
    d.extend(cards().into_iter().map(|(kind, name, label, card, card_name)| wbs_plugin::Device {
        endpoints: vec![format!("/api/hw#{name}")],
        extra: json!({"card": card, "card_name": card_name}),
        id: name,
        label,
        kind: kind.into(),
        on: true,
        writes: Vec::new(),
        reads: Vec::new(),
    }));
    d
}

fn tap_rows() -> Vec<wbs_plugin::Device> {
    use wbs_plugin::buses::{HW1, HW2, WBS_SINKS};
    WBS_SINKS
        .iter()
        .filter(|(bus, ..)| *bus == HW1 || *bus == HW2)
        .map(|(bus, desc, nick)| {
            let src = format!("{bus}.monitor");
            wbs_plugin::Device {
                id: bus.to_string(),
                label: nick.trim_start_matches("TAP ").to_string(),
                kind: "hardware-output".into(),
                on: true,
                writes: Vec::new(),
                reads: Vec::new(),
                endpoints: vec![format!("/api/hw#{src}")],
                extra: json!({"source": src, "description": desc}),
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::loopbacks;

    #[test]
    fn devices_are_the_two_outputs_to_hardware() {
        let d = super::tap_rows();
        assert_eq!(d.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["wbs_hw1", "wbs_hw2"]);
        assert_eq!(d[0].endpoints, ["/api/hw#wbs_hw1.monitor"]);
        assert_eq!(d[1].label, "HW 2 Cue/HP");
    }

    #[test]
    fn sound_cards_listed_from_the_scan() {
        let outs = [serde_json::json!({"name": "alsa_output.x", "label": "Speakers", "card": "1", "card_name": "HDA", "virtual": false}),
            serde_json::json!({"name": "alsa_output.platform-snd_aloop", "virtual": true})];
        let ins = [serde_json::json!({"name": "alsa_input.y", "label": "Mic", "card": "1", "card_name": "HDA", "kind": "input"}),
            serde_json::json!({"name": "wbs_hw1.monitor", "kind": "out"})];
        super::remember(&outs, &ins);
        let d = super::devices();
        let ids: Vec<_> = d.iter().map(|x| (x.id.as_str(), x.kind.as_str())).collect();
        assert_eq!(ids, [("wbs_hw1", "hardware-output"), ("wbs_hw2", "hardware-output"), ("alsa_output.x", "sound-card-output"), ("alsa_input.y", "sound-card-input")]);
        assert_eq!(d[2].endpoints, ["/api/hw#alsa_output.x"]);
    }

    #[test]
    fn parses_loopbacks() {
        let m = "7\tmodule-loopback\tsource=wbs_insert_bus.monitor sink=alsa_output.x latency_msec=10\t\n\
                 9\tmodule-null-sink\tsink_name=wbs_input_bus\t\n\
                 12\tmodule-loopback\tsource=alsa_input.mic sink=alsa_output.y latency_msec=20 sink_input_properties=media.name=wbs_hwout\t";
        let l = loopbacks(m);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0], ("7".into(), "wbs_insert_bus.monitor".into(), "alsa_output.x".into(), false));
        assert_eq!(l[1], ("12".into(), "alsa_input.mic".into(), "alsa_output.y".into(), true));
    }
}

/// The system volume, what the keyboard's volume keys move: the default output's level (%)
/// and mute. With the TAP running the default output is its "To Tap" bus.
pub fn system_volume() -> Value {
    let vol = run_cmd(&["pactl", "get-sink-volume", "@DEFAULT_SINK@"]).1;
    let muted = run_cmd(&["pactl", "get-sink-mute", "@DEFAULT_SINK@"]).1.contains("yes");
    let sink = run_cmd(&["pactl", "get-default-sink"]).1.trim().to_string();
    json!({"percent": parse_percent(&vol), "muted": muted, "sink": sink})
}

/// Set the system volume (0-100 %), as the volume keys would: a level above 0 also unmutes.
pub fn set_system_volume(percent: f64) -> Result<Value, String> {
    if !percent.is_finite() {
        return Err("percent must be a number".into());
    }
    let p = percent.clamp(0.0, 100.0).round() as i64;
    run_mut(&["pactl", "set-sink-volume", "@DEFAULT_SINK@", &format!("{p}%")]);
    if p > 0 {
        run_mut(&["pactl", "set-sink-mute", "@DEFAULT_SINK@", "0"]);
    }
    Ok(system_volume())
}

/// First "NN%" in pactl's volume line ("Volume: front-left: 45875 /  70% / -9.29 dB, ...").
pub fn parse_percent(s: &str) -> Option<f64> {
    let i = s.find('%')?;
    let digits: String = s[..i].chars().rev().skip_while(|c| c.is_whitespace()).take_while(|c| c.is_ascii_digit()).collect();
    digits.chars().rev().collect::<String>().parse().ok()
}

#[cfg(test)]
mod volume_tests {
    use super::parse_percent;

    #[test]
    fn percent() {
        assert_eq!(parse_percent("Volume: front-left: 45875 /  70% / -9.29 dB,   front-right: 45875 /  70% / -9.29 dB"), Some(70.0));
        assert_eq!(parse_percent("Volume: mono: 65536 / 100% / 0.00 dB"), Some(100.0));
        assert_eq!(parse_percent("nothing"), None);
    }
}
