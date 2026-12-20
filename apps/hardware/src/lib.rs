// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The hardware outputs: each sound card output (PipeWire sink) of the host, what each one listens to, and a
//! crosspoint for each (source, output). Each crosspoint is a real PipeWire loopback.
//!
//! ```text
//! GET  /api/hw  -> {"outputs": [...], "sources": [...], "links": [...]}
//! POST /api/hw  {"source": "<source name>", "sink": "<sink name>", "on": true|false}
//! ```
//!
//! - The sources are the Tap buses (heard through their monitors) and the hardware inputs.
//! - A link made here has `wbs_hwout` in its arguments. Thus the teardown of the Tap removes it (the teardown unloads
//!   each module with `wbs_` in its arguments). `apply_routes` does not touch it (it builds again only the Tap's own
//!   loopbacks).
//! - The grid also lists the links that the Tap made itself (the speaker leg). You can switch them off here.
//!
//! User request: a grid that connects the Tap buses and the hardware inputs to each sound card output.
//!
//! Files:
//! - lib.rs: the grid: the scan, the crosspoints and the devices (this file).
//! - volume.rs: the system volume.
//! - plugin.rs: the host plugin, /api/hw, /api/system_volume and the hardware service.

// The host plugin: the routes, the services and the start (plugin.rs).
pub mod plugin;
pub use plugin::plug;

mod volume;
pub use volume::{parse_percent, set_system_volume, system_volume};

use serde_json::{json, Value};

use wbs_common::pactl::{run_cmd, run_mut};

/// The mark in the arguments of each link made here. Why: the teardown removes it and `apply_routes` leaves it.
const MARK: &str = "sink_input_properties=media.name=wbs_hwout";

/// Gives the JSON list of `pactl -f json list <what>`, or an empty list. Why: the scan reads the sinks and sources.
fn pactl_json(what: &str) -> Vec<Value> {
    let (code, out, _) = run_cmd(&["pactl", "-f", "json", "list", what]);
    if code != 0 {
        return Vec::new();
    }
    serde_json::from_str::<Value>(&out).ok().and_then(|v| v.as_array().cloned()).unwrap_or_default()
}

/// Gives the string `k` of a JSON object, or "". Why: the scan reads many string fields.
fn s(v: &Value, k: &str) -> String {
    v.get(k).and_then(|x| x.as_str()).unwrap_or("").to_string()
}

/// Gives the ALSA card number and name ("0", "HDA NVidia"), as /proc/asound/cards lists them.
/// Why: the grid shows the card of each output and input.
fn card(v: &Value) -> (String, String) {
    let p = v.get("properties");
    let g = |k: &str| p.and_then(|p| p.get(k)).and_then(|x| x.as_str()).unwrap_or("").to_string();
    (g("alsa.card"), g("alsa.card_name"))
}

/// Gives (module ID, source, sink, made here) for each module-loopback in `pactl list short modules`.
/// Why: the grid shows the links, and the hardware service finds the links of a source.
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

/// The links of the paths of the crosspoints made here: (source, sink, the Link), one per live `wbs_hwout` loopback.
///
/// Why: the SDP contract (user, 2026-12-19): each crosspoint is a link of the paths (wbs_plugin::path::link) while
/// its loopback lives, and one that would close a loop (feedback) is never loaded.
static HELD: std::sync::Mutex<Vec<(String, String, wbs_plugin::path::Link)>> = std::sync::Mutex::new(Vec::new());

/// Registers the crosspoint (source -> sink) as a link of the paths, once. Err: it would be feedback.
/// Why: `set` calls it before the loopback is loaded, `sync_links` for a loopback found live.
fn hold(source: &str, sink: &str) -> Result<(), String> {
    let mut h = HELD.lock().unwrap_or_else(|e| e.into_inner());
    if h.iter().any(|(a, b, _)| a == source && b == sink) {
        return Ok(());
    }
    let l = wbs_plugin::path::link(source, sink, "HW OUT crosspoint: module-loopback")?;
    h.push((source.to_string(), sink.to_string(), l));
    Ok(())
}

/// Takes the crosspoint (source -> sink) out of the paths. Why: its loopback is unloaded.
fn release(source: &str, sink: &str) {
    HELD.lock().unwrap_or_else(|e| e.into_inner()).retain(|(a, b, _)| !(a == source && b == sink));
}

/// Makes the held links match the live loopbacks made here (`wbs_hwout`): a link for each one (also one loaded
/// before this process started), none for one that is gone. Why: each scan sees what PipeWire really has.
fn sync_links(loops: &[(String, String, String, bool)]) {
    let live: Vec<(&str, &str)> = loops.iter().filter(|l| l.3).map(|l| (l.1.as_str(), l.2.as_str())).collect();
    HELD.lock().unwrap_or_else(|e| e.into_inner()).retain(|(a, b, _)| live.contains(&(a.as_str(), b.as_str())));
    for (src, sink) in live {
        if let Err(e) = hold(src, sink) {
            eprintln!("[HW] a live crosspoint is not on the paths: {e}");
        }
    }
}

/// Scans the sinks, the sources and the loopbacks, and gives GET /api/hw. It also refreshes the card cache.
/// Why: the hardware grid of the XTM shows it.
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
    // The rows: the two outputs of the Tap to hardware ("WBS HW 1 (Speakers)" -> tag "HW 1", label
    // "Speakers"), then the hardware inputs.
    let mut sources: Vec<Value> = wbs_plugin::buses::WBS_SINKS
        .iter()
        .filter(|(bus, ..)| *bus == wbs_plugin::buses::HW1 || *bus == wbs_plugin::buses::HW2)
        .map(|(bus, desc, _)| {
            let after = desc.strip_prefix("WBS ").unwrap_or(desc);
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
    let loops = loopbacks(&mods);
    sync_links(&loops);
    let links: Vec<Value> = loops
        .into_iter()
        .map(|(id, src, sink, ours)| json!({"module": id, "source": src, "sink": sink, "tap": !ours}))
        .collect();
    remember(&outputs, &sources);
    json!({"outputs": outputs, "sources": sources, "links": links, "default_sink": default_sink})
}

/// Makes or breaks the crosspoint (source -> sink). Gives the new status. A bad name gives `Err`.
/// Why: POST /api/hw and the hardware service call it.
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
        // The link of the paths first: a crosspoint that would be feedback is never loaded.
        if let Err(e) = hold(source, sink) {
            eprintln!("[HW] crosspoint refused: {e}");
            return Err(e);
        }
        let (code, _, err) = run_mut(&[
            "pactl", "load-module", "module-loopback",
            &format!("source={source}"), &format!("sink={sink}"),
            "latency_msec=40", "source_dont_move=true", "sink_dont_move=true", MARK,
        ]);
        if code != 0 && code != -1 {
            release(source, sink);
            return Err(format!("load-module failed: {}", err.trim()));
        }
    } else if !on {
        for id in existing {
            run_mut(&["pactl", "unload-module", &id]);
        }
        release(source, sink);
    }
    Ok(status())
}

/// The outputs and inputs of the sound cards, as the last scan found them: (kind, name, label, card, card name).
///
/// Why: GET /api/plugins asks often; a scan runs max. one time each 30 s. Each scan of GET /api/hw also refreshes it.
static CARDS: std::sync::Mutex<Option<(std::time::Instant, Vec<(&'static str, String, String, String, String)>)>> = std::sync::Mutex::new(None);

/// Writes the real outputs and the inputs of a scan into the card cache. Why: `devices` reads the cache.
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

/// Gives the card cache. It scans again when the cache is older than 30 s. Why: `devices` uses it.
fn cards() -> Vec<(&'static str, String, String, String, String)> {
    let fresh = |c: &Option<(std::time::Instant, Vec<_>)>| c.as_ref().is_some_and(|(t, _)| t.elapsed().as_secs() < 30);
    if !fresh(&CARDS.lock().unwrap_or_else(|e| e.into_inner())) {
        let _ = status();
    }
    CARDS.lock().unwrap_or_else(|e| e.into_inner()).as_ref().map(|(_, l)| l.clone()).unwrap_or_default()
}

/// Gives the devices of the grid: the two outputs of the Tap to hardware (HW 1 speakers, HW 2 cue / phones), each a
/// row of the crosspoint, then each sound card output and input (a column, or a row, of the crosspoint).
///
/// Why: GET /api/plugins lists them.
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

/// Gives the two outputs of the Tap to hardware (HW 1, HW 2) as devices. Why: they are the first rows of the grid.
fn tap_rows() -> Vec<wbs_plugin::Device> {
    use wbs_plugin::buses::{HW1, HW2, WBS_SINKS};
    WBS_SINKS
        .iter()
        .filter(|(bus, ..)| *bus == HW1 || *bus == HW2)
        .map(|(bus, desc, nick)| {
            let src = format!("{bus}.monitor");
            wbs_plugin::Device {
                id: bus.to_string(),
                label: nick.trim_start_matches("WBS ").to_string(),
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

/// The unit tests of the devices and the loopback parse.
#[cfg(test)]
mod tests {
    use super::loopbacks;

    /// Checks that the Tap rows are HW 1 and HW 2.
    #[test]
    fn devices_are_the_two_outputs_to_hardware() {
        let d = super::tap_rows();
        assert_eq!(d.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["wbs_hw1", "wbs_hw2"]);
        assert_eq!(d[0].endpoints, ["/api/hw#wbs_hw1.monitor"]);
        assert_eq!(d[1].label, "HW 2 Cue/HP");
    }

    /// Checks that the devices list the real sound card outputs and inputs of the scan.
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

    /// Checks the parse of the loopbacks, and the mark of the links made here.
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

    /// Checks that a crosspoint is a link of the paths while its loopback lives, and that a loop is refused.
    #[test]
    fn crosspoints_are_links_and_refuse_a_loop() {
        let on_paths = |a: &str, b: &str| wbs_plugin::path::links().iter().any(|i| i.from == a && i.to == b);
        let m = "31\tmodule-loopback\tsource=wbs_test_hw_a.monitor sink=wbs_test_hw_b sink_input_properties=media.name=wbs_hwout\t";
        super::sync_links(&loopbacks(m));
        assert!(on_paths("pw:wbs_test_hw_a", "pw:wbs_test_hw_b"));
        // b's monitor back into a closes a loop: refused, never loaded.
        assert!(super::hold("wbs_test_hw_b.monitor", "wbs_test_hw_a").is_err());
        // The loopback gone: the link leaves the paths.
        super::sync_links(&[]);
        assert!(!on_paths("pw:wbs_test_hw_a", "pw:wbs_test_hw_b"));
    }
}
