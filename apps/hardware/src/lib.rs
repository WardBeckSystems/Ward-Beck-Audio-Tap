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

use wbs_common::pactl::{run_command, run_mutating};

/// The mark in the arguments of each link made here. Why: the teardown removes it and `apply_routes` leaves it.
const MARK: &str = "sink_input_properties=media.name=wbs_hwout";

/// Gives the JSON (JavaScript Object Notation) list of `pactl -f json list <what>`, or an empty list. Why: the scan reads the sinks and sources.
fn pactl_json(what: &str) -> Vec<Value> {
    let (code, out, _) = run_command(&["pactl", "-f", "json", "list", what]);
    if code != 0 {
        return Vec::new();
    }
    serde_json::from_str::<Value>(&out).ok().and_then(|value| value.as_array().cloned()).unwrap_or_default()
}

/// Gives the string `key` of a JSON object, or "". Why: the scan reads many string fields.
fn string_field(object: &Value, key: &str) -> String {
    object.get(key).and_then(|field| field.as_str()).unwrap_or("").to_string()
}

/// Gives the ALSA (Advanced Linux Sound Architecture) card number and name ("0", "HDA NVidia"), as /proc/asound/cards lists them.
/// Why: the grid shows the card of each output and input.
fn card(object: &Value) -> (String, String) {
    let properties = object.get("properties");
    let property = |key: &str| properties.and_then(|properties| properties.get(key)).and_then(|field| field.as_str()).unwrap_or("").to_string();
    (property("alsa.card"), property("alsa.card_name"))
}

/// Gives (module ID, source, sink, made here) for each module-loopback in `pactl list short modules`.
/// Why: the grid shows the links, and the hardware service finds the links of a source.
pub fn loopbacks(module_list: &str) -> Vec<(String, String, String, bool)> {
    module_list.lines()
        .filter_map(|line| {
            let columns: Vec<&str> = line.split('\t').collect();
            if columns.len() < 3 || columns[1] != "module-loopback" {
                return None;
            }
            let argument = |key: &str| columns[2].split_whitespace().find_map(|word| word.strip_prefix(key)).unwrap_or("").to_string();
            Some((columns[0].to_string(), argument("source="), argument("sink="), columns[2].contains("wbs_hwout")))
        })
        .collect()
}

/// The links of the paths of the crosspoints made here: (source, sink, the Link), one per live `wbs_hwout` loopback.
///
/// Why: the SDP (Session Description Protocol) contract (user, 2026-12-19): each crosspoint is a link of the paths (wbs_plugin::path::link) while
/// its loopback lives, and one that would close a loop (feedback) is never loaded.
static HELD: std::sync::Mutex<Vec<(String, String, wbs_plugin::path::Link)>> = std::sync::Mutex::new(Vec::new());

/// Registers the crosspoint (source -> sink) as a link of the paths, once. Err: it would be feedback.
/// Why: `set` calls it before the loopback is loaded, `sync_links` for a loopback found live.
fn hold(source: &str, sink: &str) -> Result<(), String> {
    let mut held = HELD.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if held.iter().any(|(held_source, held_sink, _)| held_source == source && held_sink == sink) {
        return Ok(());
    }
    let link = wbs_plugin::path::link(source, sink, "HW OUT crosspoint: module-loopback")?;
    held.push((source.to_string(), sink.to_string(), link));
    Ok(())
}

/// Takes the crosspoint (source -> sink) out of the paths. Why: its loopback is unloaded.
fn release(source: &str, sink: &str) {
    HELD.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).retain(|(held_source, held_sink, _)| !(held_source == source && held_sink == sink));
}

/// Makes the held links match the live loopbacks made here (`wbs_hwout`): a link for each one (also one loaded
/// before this process started), none for one that is gone. Why: each scan sees what PipeWire really has.
fn sync_links(loopback_rows: &[(String, String, String, bool)]) {
    let live: Vec<(&str, &str)> = loopback_rows.iter().filter(|loopback| loopback.3).map(|loopback| (loopback.1.as_str(), loopback.2.as_str())).collect();
    HELD.lock().unwrap_or_else(|error| error.into_inner()).retain(|(held_source, held_sink, _)| live.contains(&(held_source.as_str(), held_sink.as_str())));
    for (source, sink) in live {
        if let Err(error) = hold(source, sink) {
            eprintln!("[HW] a live crosspoint is not on the paths: {error}");
        }
    }
}

/// Scans the sinks, the sources and the loopbacks, and gives GET /api/hw. It also refreshes the card cache.
/// Why: the hardware grid of the XTM (Ward-Beck XTM console) shows it.
pub fn status() -> Value {
    let default_sink = run_command(&["pactl", "get-default-sink"]).1.trim().to_string();
    let outputs: Vec<Value> = pactl_json("sinks")
        .iter()
        .filter(|sink| !string_field(sink, "name").starts_with("wbs_"))
        .map(|sink| {
            let name = string_field(sink, "name");
            let (card, card_name) = card(sink);
            json!({
                "name": name,
                "label": string_field(sink, "description"),
                "card": card,
                "card_name": card_name,
                "state": string_field(sink, "state"),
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
        .map(|(bus, description, _)| {
            let after = description.strip_prefix("WBS ").unwrap_or(description);
            let (tag, label) = after.split_once(" (").unwrap_or((after, ""));
            json!({"name": format!("{bus}.monitor"), "tag": tag, "label": label.trim_end_matches(')'), "kind": "out"})
        })
        .collect();
    for source in pactl_json("sources") {
        let name = string_field(&source, "name");
        if name.ends_with(".monitor") || name.starts_with("wbs_") || name.starts_with("XTM_") {
            continue;
        }
        let (card, card_name) = card(&source);
        sources.push(json!({"name": name, "label": string_field(&source, "description"), "card": card, "card_name": card_name, "kind": "input"}));
    }
    let module_list = run_command(&["pactl", "list", "short", "modules"]).1;
    let loopback_rows = loopbacks(&module_list);
    sync_links(&loopback_rows);
    let links: Vec<Value> = loopback_rows
        .into_iter()
        .map(|(id, source, sink, ours)| json!({"module": id, "source": source, "sink": sink, "tap": !ours}))
        .collect();
    remember(&outputs, &sources);
    json!({"outputs": outputs, "sources": sources, "links": links, "default_sink": default_sink})
}

/// Makes or breaks the crosspoint (source -> sink). Gives the new status. A bad name gives `Err`.
/// Why: POST /api/hw and the hardware service call it.
pub fn set(source: &str, sink: &str, on: bool) -> Result<Value, String> {
    let ok = |name: &str| !name.is_empty() && name.chars().all(|character| character.is_ascii_alphanumeric() || "._-:".contains(character));
    if !ok(source) || !ok(sink) {
        return Err("bad source or sink name".into());
    }
    let module_list = run_command(&["pactl", "list", "short", "modules"]).1;
    let existing: Vec<String> = loopbacks(&module_list)
        .into_iter()
        .filter(|(_, loopback_source, loopback_sink, _)| loopback_source == source && loopback_sink == sink)
        .map(|(id, ..)| id)
        .collect();
    if on && existing.is_empty() {
        // The link of the paths first: a crosspoint that would be feedback is never loaded.
        if let Err(error) = hold(source, sink) {
            eprintln!("[HW] crosspoint refused: {error}");
            return Err(error);
        }
        let (code, _, error_output) = run_mutating(&[
            "pactl", "load-module", "module-loopback",
            &format!("source={source}"), &format!("sink={sink}"),
            "latency_msec=40", "source_dont_move=true", "sink_dont_move=true", MARK,
        ]);
        if code != 0 && code != -1 {
            release(source, sink);
            return Err(format!("load-module failed: {}", error_output.trim()));
        }
    } else if !on {
        for id in existing {
            run_mutating(&["pactl", "unload-module", &id]);
        }
        release(source, sink);
    }
    Ok(status())
}

/// The outputs and inputs of the sound cards, as the last scan found them: (kind, name, label, card, card name).
///
/// Why: GET /api/plugins asks often; a scan runs at most one time each 30 seconds. Each scan of GET /api/hw also refreshes it.
static CARDS: std::sync::Mutex<Option<(std::time::Instant, Vec<(&'static str, String, String, String, String)>)>> = std::sync::Mutex::new(None);

/// Writes the real outputs and the inputs of a scan into the card cache. Why: `devices` reads the cache.
fn remember(outputs: &[Value], sources: &[Value]) {
    let text_field = |object: &Value, key: &str| object.get(key).and_then(Value::as_str).unwrap_or("").to_string();
    let mut list = Vec::new();
    for output in outputs.iter().filter(|output| output["virtual"] != true) {
        list.push(("sound-card-output", text_field(output, "name"), text_field(output, "label"), text_field(output, "card"), text_field(output, "card_name")));
    }
    for input in sources.iter().filter(|input| input["kind"] == "input") {
        list.push(("sound-card-input", text_field(input, "name"), text_field(input, "label"), text_field(input, "card"), text_field(input, "card_name")));
    }
    *CARDS.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((std::time::Instant::now(), list));
}

/// Gives the card cache. It scans again when the cache is older than 30 seconds. Why: `devices` uses it.
fn cards() -> Vec<(&'static str, String, String, String, String)> {
    let fresh = |cache: &Option<(std::time::Instant, Vec<_>)>| cache.as_ref().is_some_and(|(scanned_at, _)| scanned_at.elapsed().as_secs() < 30);
    if !fresh(&CARDS.lock().unwrap_or_else(|poisoned| poisoned.into_inner())) {
        let _ = status();
    }
    CARDS.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).as_ref().map(|(_, list)| list.clone()).unwrap_or_default()
}

/// Gives the devices of the grid: the two outputs of the Tap to hardware (hardware 1 speakers, hardware 2 cue / phones), each a
/// row of the crosspoint, then each sound card output and input (a column, or a row, of the crosspoint).
///
/// Why: GET /api/plugins lists them.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let mut devices = tap_rows();
    devices.extend(cards().into_iter().map(|(kind, name, label, card, card_name)| wbs_plugin::Device {
        endpoints: vec![format!("/api/hw#{name}")],
        extra: json!({"card": card, "card_name": card_name}),
        id: name,
        label,
        kind: kind.into(),
        on: true,
        writes: Vec::new(),
        reads: Vec::new(),
    }));
    devices
}

/// Gives the two outputs of the Tap to hardware (hardware 1, hardware 2: wbs_hw1, wbs_hw2) as devices. Why: they are the first rows of the grid.
fn tap_rows() -> Vec<wbs_plugin::Device> {
    use wbs_plugin::buses::{HW1, HW2, WBS_SINKS};
    WBS_SINKS
        .iter()
        .filter(|(bus, ..)| *bus == HW1 || *bus == HW2)
        .map(|(bus, description, nick)| {
            let source = format!("{bus}.monitor");
            wbs_plugin::Device {
                id: bus.to_string(),
                label: nick.trim_start_matches("WBS ").to_string(),
                kind: "hardware-output".into(),
                on: true,
                writes: Vec::new(),
                reads: Vec::new(),
                endpoints: vec![format!("/api/hw#{source}")],
                extra: json!({"source": source, "description": description}),
            }
        })
        .collect()
}

/// The unit tests of the devices and the loopback parse.
#[cfg(test)]
mod tests {
    use super::loopbacks;

    /// Checks that the Tap rows are hardware 1 and hardware 2 (wbs_hw1, wbs_hw2).
    #[test]
    fn devices_are_the_two_outputs_to_hardware() {
        let devices = super::tap_rows();
        assert_eq!(devices.iter().map(|device| device.id.as_str()).collect::<Vec<_>>(), ["wbs_hw1", "wbs_hw2"]);
        assert_eq!(devices[0].endpoints, ["/api/hw#wbs_hw1.monitor"]);
        assert_eq!(devices[1].label, "HW 2 Cue/HP");
    }

    /// Checks that the devices list the real sound card outputs and inputs of the scan.
    #[test]
    fn sound_cards_listed_from_the_scan() {
        let outputs = [serde_json::json!({"name": "alsa_output.x", "label": "Speakers", "card": "1", "card_name": "HDA", "virtual": false}),
            serde_json::json!({"name": "alsa_output.platform-snd_aloop", "virtual": true})];
        let inputs = [serde_json::json!({"name": "alsa_input.y", "label": "Mic", "card": "1", "card_name": "HDA", "kind": "input"}),
            serde_json::json!({"name": "wbs_hw1.monitor", "kind": "out"})];
        super::remember(&outputs, &inputs);
        let devices = super::devices();
        let ids: Vec<_> = devices.iter().map(|device| (device.id.as_str(), device.kind.as_str())).collect();
        assert_eq!(ids, [("wbs_hw1", "hardware-output"), ("wbs_hw2", "hardware-output"), ("alsa_output.x", "sound-card-output"), ("alsa_input.y", "sound-card-input")]);
        assert_eq!(devices[2].endpoints, ["/api/hw#alsa_output.x"]);
    }

    /// Checks the parse of the loopbacks, and the mark of the links made here.
    #[test]
    fn parses_loopbacks() {
        let module_list = "7\tmodule-loopback\tsource=wbs_insert_bus.monitor sink=alsa_output.x latency_msec=10\t\n\
                 9\tmodule-null-sink\tsink_name=wbs_input_bus\t\n\
                 12\tmodule-loopback\tsource=alsa_input.mic sink=alsa_output.y latency_msec=20 sink_input_properties=media.name=wbs_hwout\t";
        let loopback_rows = loopbacks(module_list);
        assert_eq!(loopback_rows.len(), 2);
        assert_eq!(loopback_rows[0], ("7".into(), "wbs_insert_bus.monitor".into(), "alsa_output.x".into(), false));
        assert_eq!(loopback_rows[1], ("12".into(), "alsa_input.mic".into(), "alsa_output.y".into(), true));
    }

    /// Checks that a crosspoint is a link of the paths while its loopback lives, and that a loop is refused.
    #[test]
    fn crosspoints_are_links_and_refuse_a_loop() {
        let on_paths = |source: &str, sink: &str| wbs_plugin::path::links().iter().any(|link| link.from == source && link.to == sink);
        let module_list = "31\tmodule-loopback\tsource=wbs_test_hw_a.monitor sink=wbs_test_hw_b sink_input_properties=media.name=wbs_hwout\t";
        super::sync_links(&loopbacks(module_list));
        assert!(on_paths("pw:wbs_test_hw_a", "pw:wbs_test_hw_b"));
        // b's monitor back into a closes a loop: refused, never loaded.
        assert!(super::hold("wbs_test_hw_b.monitor", "wbs_test_hw_a").is_err());
        // The loopback gone: the link leaves the paths.
        super::sync_links(&[]);
        assert!(!on_paths("pw:wbs_test_hw_a", "pw:wbs_test_hw_b"));
    }
}
