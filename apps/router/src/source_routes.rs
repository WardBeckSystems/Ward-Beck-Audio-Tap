// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The named sources in the route table of the router, and GET / POST /api/sources (XTM (Ward-Beck XTM console) issue
//! WardBeckSystems/XTM.WBSps.ca#443).
//!
//! Why a separate file: sources.rs has the lists and their checks, with no audio. This file keeps the one copy of
//! the lists, writes `sources.json`, and writes what each source takes into the route table, after the destinations
//! of the router (`crate::DESTINATIONS`). The worker then writes `wbs-source-<n>` like any destination, with a
//! fixed width and from a chosen first channel.
//!
//! - A declared source has its flow always, silent while it waits, so a strip on it never says GONE.
//! - One USE patches all sources in one change of the table: the worker takes the new table whole.
//! - `GET /api/router` does not list the sources, and the snapshot of the router does not hold them.
//!
//! API (Application Programming Interface):
//! ```text
//! GET  /api/sources   {"sources": [{number, name, show, channels, flow, input, first_channel, gain_decibels,
//!                       state: "patched"|"waiting", why}], "studios": [...], "in_use": {"": 1, "arena:hockey": 2}}
//! GET  /api/sources?preview=2&show=arena:hockey   the same, with "result": {"changed": 6, "waiting": ["GUEST 2"]}
//! POST /api/sources   {"action": "source"|"studio"|"entry"|"use"|"remove", …} (sources.rs); "use" adds "result"
//! ```

use serde_json::{json, Map, Value};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::sync::atomic::Ordering;
use wbs_rackio::lock;

use crate::sources::{Lists, Patch, SOURCES};
use crate::{output_flow_id, router, DESTINATIONS, REVISION};

/// Gives the destination (from 1) of source `number` (from 1).
pub(crate) fn destination_of_source(number: usize) -> usize {
    DESTINATIONS + number
}

/// `sources.json` beside the log.
fn file() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("sources.json")
}

/// The one copy of the lists, read from the file at the first use.
fn lists() -> MutexGuard<'static, Lists> {
    static LISTS: OnceLock<Mutex<Lists>> = OnceLock::new();
    lock(LISTS.get_or_init(|| {
        let saved = std::fs::read_to_string(file()).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()).unwrap_or(Value::Null);
        Mutex::new(Lists::restored(&saved))
    }))
}

/// Refuses an input that the source already feeds, also through modules (a loop). Gives why, or an empty text.
/// The caller must not hold the lock of the router: the walk asks the router's own lookup.
fn loop_of(number: usize, input: &str) -> String {
    let own = output_flow_id(destination_of_source(number));
    if !input.is_empty() && wbs_plugin::path::upstream(input).contains(&own) {
        return format!("{input} is fed by this source (a loop)");
    }
    String::new()
}

/// Writes what each source takes into the route table, in one change, and wakes the worker.
///
/// Why one change: USE of a studio moves all its sources together; the worker copies the table whole.
fn write_routes(patches: &[Patch]) {
    // The loops are looked for before the table is locked.
    let loops: Vec<String> = patches.iter().map(|patch| loop_of(patch.number, &patch.input)).collect();
    let mut locked = lock(router());
    for number in 1..=SOURCES {
        let Some(output) = locked.outputs.get_mut(destination_of_source(number) - 1) else { continue };
        let patch = patches.iter().zip(&loops).find(|(patch, _)| patch.number == number);
        match patch {
            Some((patch, in_loop)) => {
                output.fixed_width = patch.channels;
                output.label.clone_from(&patch.name);
                output.first_channel = patch.first_channel.saturating_sub(1);
                output.gain_decibels = patch.gain_decibels;
                let input = if in_loop.is_empty() { patch.input.as_str() } else { "" };
                if output.inputs.first().map(String::as_str).unwrap_or("") != input || output.inputs.len() > 1 {
                    output.inputs.clear();
                    if !input.is_empty() {
                        output.inputs.push(input.to_string());
                    }
                }
            }
            // not declared: no flow
            None => *output = crate::Output::default(),
        }
    }
    drop(locked);
    REVISION.fetch_add(1, Ordering::AcqRel);
}

/// Patches the sources as the file has them. Why: `start` calls it, so all returns after a restart.
pub(crate) fn restore() {
    let patches = lists().patches();
    write_routes(&patches);
}

/// Gives GET /api/sources: the lists, and each source with its flow, its state and why it waits.
pub fn status() -> Value {
    let kept = lists().clone();
    let patches = kept.patches();
    let outputs = lock(router()).outputs.clone();
    let mut answer = kept.saved();
    let sources: Vec<Value> = patches
        .iter()
        .map(|patch| {
            let destination = destination_of_source(patch.number);
            let output = outputs.get(destination - 1);
            let show = kept.sources.iter().find(|source| source.number == patch.number).map_or("", |source| source.show.as_str());
            // The worker tells why a routed input is not open (not found, another rate, too few channels).
            let told = output.map_or("", |output| output.error.as_str());
            let unpatched = output.is_some_and(|output| output.inputs.is_empty());
            let why = if !patch.why.is_empty() {
                patch.why.clone()
            } else if unpatched {
                loop_of(patch.number, &patch.input)
            } else {
                told.to_string()
            };
            json!({
                "number": patch.number, "name": patch.name, "show": show, "channels": patch.channels, "flow": output_flow_id(destination),
                "input": patch.input, "first_channel": patch.first_channel, "gain_decibels": patch.gain_decibels,
                "state": if why.is_empty() { "patched" } else { "waiting" }, "why": why,
                "dbfs": output.map(|output| output.dbfs.clone()).unwrap_or_default(),
            })
        })
        .collect();
    // for the parameters: the studio of the console, and the state of each number ("" when not declared)
    let mut states = vec![String::new(); SOURCES];
    for source in &sources {
        if let (Some(number), Some(state)) = (source["number"].as_u64(), source["state"].as_str()) {
            states[number as usize - 1] = state.to_string();
        }
    }
    answer["console_studio"] = json!(kept.in_use.get("").copied().unwrap_or(0));
    answer["states"] = json!(states);
    answer["sources"] = json!(sources);
    answer
}

/// Tells if a flow can be opened as an input now. Why: the preview of USE names the sources that would wait.
fn present(flow: &str) -> bool {
    crate::discovery::open_input(flow).is_ok()
}

/// Gives GET /api/sources?preview=<studio>&show=<show>: the status, with what USE would do. Nothing changes.
pub fn preview(show: &str, studio: usize) -> Value {
    let result = lists().result_of(show, studio, &present);
    let mut answer = status();
    answer["result"] = result;
    answer
}

/// Applies POST /api/sources: one action on the lists, then the file and the routes. A refused action changes
/// nothing. `use` adds `result`: how many sources changed, and which wait.
pub fn post(fields: &Map<String, Value>) -> Result<Value, String> {
    // One change at a time, from the check to the routes.
    static CHANGE: Mutex<()> = Mutex::new(());
    let _change = lock(&CHANGE);
    let mut changed = lists().clone();
    let result = if fields.get("action").and_then(Value::as_str) == Some("use") {
        let show = fields.get("show").and_then(Value::as_str).unwrap_or("");
        let studio = fields.get("studio").and_then(Value::as_u64).unwrap_or(0) as usize;
        Some(changed.result_of(show, studio, &present))
    } else {
        None
    };
    changed.apply(fields)?;
    let patches = changed.patches();
    if let Err(error) = std::fs::write(file(), serde_json::to_string_pretty(&changed.saved()).unwrap_or_default()) {
        wbs_log::information("router", &format!("sources.json not saved: {error}"));
    }
    *lists() = changed;
    write_routes(&patches);
    let mut answer = status();
    if let Some(result) = result {
        answer["result"] = result;
    }
    Ok(answer)
}

/// Gives the devices of the declared sources (kind "named-source"). Why: GET /api/plugins lists them.
pub(crate) fn devices() -> Vec<wbs_plugin::Device> {
    let patches = lists().patches();
    patches
        .iter()
        .map(|patch| wbs_plugin::Device {
            id: format!("source-{}", patch.number),
            label: patch.name.clone(),
            kind: "named-source".into(),
            on: !patch.input.is_empty(),
            writes: vec![output_flow_id(destination_of_source(patch.number))],
            reads: if patch.input.is_empty() { Vec::new() } else { vec![patch.input.clone()] },
            endpoints: vec![format!("/api/sources#number={}", patch.number)],
            extra: json!({"number": patch.number, "channels": patch.channels, "first_channel": patch.first_channel, "why": patch.why}),
        })
        .collect()
}

/// Gives the signal-path step of a named source: its one input, the first channel and the trim.
pub(crate) fn hop(flow: &str) -> Option<wbs_plugin::path::Hop> {
    use wbs_plugin::path::Hop;
    let number = flow.strip_prefix("wbs-source-")?.parse::<usize>().ok().filter(|number| (1..=SOURCES).contains(number))?;
    let output = lock(router()).outputs.get(destination_of_source(number) - 1).cloned()?;
    if output.fixed_width == 0 {
        return None;
    }
    let name = format!("SOURCE {number} {}", output.label);
    match output.inputs.first() {
        Some(input) => {
            let gain = if output.gain_decibels != 0.0 { format!(", trim {:+} dB", output.gain_decibels) } else { String::new() };
            Some(Hop::new().flow(input.as_str()).step(format!("{name}: {input} from channel {}, {} wide{gain}", output.first_channel + 1, output.fixed_width)))
        }
        None => Some(Hop::new().step(format!("{name}: waiting (silence)")).idle()),
    }
}

/// The parameters of the sources: the studio in use of the console (settable, marked on air) and the state of each
/// source (read only). In no snapshot, so RECALL never changes the studio.
///
/// `sources/show/<1-24>/studio` of the plan needs the show slots of the shows (XTM issue 399): only slot 0, the
/// console, is declared until then.
pub fn parameters() -> Vec<wbs_plugin::params::Parameter> {
    use wbs_plugin::params::Parameter;
    const ROUTE: &str = "/api/sources";
    let mut parameters = vec![Parameter::number("sources", "sources/show/0/studio", "SOURCES · STUDIO IN USE OF THE CONSOLE", 0.0, crate::sources::STUDIOS as f64, "", 1.0)
        .read(ROUTE, "/console_studio")
        .write(ROUTE, r#"{"action": "use", "show": "", "studio": $v}"#)
        .on_air()];
    for number in 1..=SOURCES {
        parameters.push(Parameter::options("sources", format!("sources/{number}/state"), format!("SOURCE {number} · STATE"), &["", "patched", "waiting"]).read(ROUTE, format!("/states/{}", number - 1)));
    }
    parameters
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(value: Value) -> Map<String, Value> {
        value.as_object().cloned().unwrap_or_default()
    }

    /// One USE patches all sources in one change of the table; GET /api/router and router.json hold no source; the
    /// parameters read the answer.
    #[test]
    fn one_use_patches_all_and_the_router_holds_no_source() {
        for action in [
            json!({"action": "source", "name": "HOST", "channels": 1}),
            json!({"action": "source", "name": "GUEST", "channels": 2}),
            json!({"action": "studio", "studio": 1, "name": "STUDIO A"}),
            json!({"action": "studio", "studio": 2, "name": "STUDIO B", "venue": "studio", "room": 2}),
            json!({"action": "entry", "studio": 1, "name": "HOST", "input": "wbs-test-a-host"}),
            json!({"action": "entry", "studio": 2, "name": "HOST", "input": "wbs-test-b-box", "first_channel": 5, "gain_decibels": 3}),
            json!({"action": "entry", "studio": 2, "name": "GUEST", "input": "wbs-test-b-box", "first_channel": 7}),
            json!({"action": "use", "studio": 1}),
        ] {
            post(&fields(action)).unwrap();
        }
        let table = || lock(router()).outputs.clone();
        let (host, guest) = (destination_of_source(1) - 1, destination_of_source(2) - 1);
        assert_eq!((table()[host].inputs.clone(), table()[host].fixed_width, table()[host].first_channel), (vec!["wbs-test-a-host".to_string()], 1, 0));
        assert_eq!((table()[guest].inputs.len(), table()[guest].fixed_width), (0, 2), "no entry: declared and silent");
        // the preview changes nothing
        let shown = preview("", 2);
        assert_eq!(shown["result"], json!({"changed": 2, "waiting": ["HOST", "GUEST"]}), "the flows of the test are not there");
        assert_eq!(table()[host].inputs, ["wbs-test-a-host"]);
        // USE: all sources in one change of the table (`write_routes` holds the table one time)
        let answer = post(&fields(json!({"action": "use", "studio": 2}))).unwrap();
        assert_eq!(answer["result"]["changed"], 2);
        assert_eq!((table()[host].inputs.clone(), table()[host].first_channel, table()[host].gain_decibels), (vec!["wbs-test-b-box".to_string()], 4, 3.0));
        assert_eq!((table()[guest].inputs.clone(), table()[guest].first_channel, table()[guest].fixed_width), (vec!["wbs-test-b-box".to_string()], 6, 2));
        assert_eq!((answer["sources"][0]["flow"].as_str(), answer["sources"][0]["name"].as_str(), answer["console_studio"].as_u64()), (Some("wbs-source-1"), Some("HOST"), Some(2)));
        // the router does not list the sources, and its file does not hold them
        let router_status = crate::status();
        assert_eq!(router_status["outputs"].as_array().map(Vec::len), Some(DESTINATIONS));
        assert!(!router_status.to_string().contains("wbs-source-"));
        assert!(crate::post(&fields(json!({"out": DESTINATIONS + 1, "inputs": []}))).is_err(), "POST /api/router cannot reach a source");
        // a router output can take a source as its input; a source cannot take a router output
        crate::post(&fields(json!({"ins_post": 100, "inputs": ["wbs-source-1"]}))).unwrap();
        assert!(post(&fields(json!({"action": "entry", "studio": 2, "name": "HOST", "input": "wbs-router-out-12"}))).is_err());
        crate::post(&fields(json!({"ins_post": 100, "inputs": []}))).unwrap();
        // the signal path and the devices
        let step = hop("wbs-source-1").unwrap();
        assert_eq!(step.inputs, [wbs_plugin::path::Input::Flow("wbs-test-b-box".into())]);
        assert!(hop("wbs-source-9").is_none(), "not declared");
        assert!(devices().iter().any(|device| device.id == "source-2" && device.kind == "named-source" && device.writes == ["wbs-source-2"]));
        // each parameter reads a value of the answer
        let status = status();
        for parameter in parameters() {
            let (_, pointer) = parameter.get.clone().unwrap();
            assert!(status.pointer(&pointer).is_some(), "{} reads nothing at {pointer}", parameter.path);
        }
        assert_eq!(status["states"][0].as_str().map(|state| state == "patched" || state == "waiting"), Some(true));
        assert_eq!(status["states"][5], "");
        // a removed source: its place in the table is empty again
        post(&fields(json!({"action": "remove", "number": 2}))).unwrap();
        assert_eq!(table()[guest].fixed_width, 0);
        post(&fields(json!({"action": "remove", "number": 1}))).unwrap();
    }
}
