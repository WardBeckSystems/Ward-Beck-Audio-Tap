// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The listen picker: "what should the meters hear?". This is the port of listen_picker.py.
//!
//! 1. Windows that make sound: each app with a playback stream that is not corked. The picker names the app by its
//!    desktop window title (a walk up from `_NET_WM_PID` on X11), when it finds one. When you pick an app, the meters
//!    hear only that app; the other apps go directly to the speakers. "Everything" (the default) meters all desktop
//!    audio.
//! 2. Sound card inputs: the physical capture sources (alsa_input.*, bluez_input.*). When you pick one, the meters
//!    hear that input; the desktop audio goes directly to the speakers.
//! 3. Outputs: the monitor of each real speaker or Bluetooth output.
//!
//! The crate speaks to the patchbay only through its service (`wbs_plugin::services::patchbay()`).
//!
//! User request: the meters can hear one app, one sound card input or one output, not only all desktop audio.
//!
//! Files:
//! - lib.rs: the pick, the apps, the inputs and outputs, and the stream moves (this file).
//! - streams.rs: the parse and filter of the playback streams.
//! - windows.rs: the window title of an app.
//! - plugin.rs: the host plugin and /api/listen.

// The host plugin: the routes, the services and the start (plugin.rs).
pub mod plugin;
pub use plugin::plug;

mod streams;
mod windows;

use streams::{list_streams, Stream};
use windows::{ancestors, pick_title, windows};

use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::Mutex;
use std::time::Duration;

use wbs_plugin::services::{self, Patchbay};
use wbs_pyshim::text::{python_splitlines, python_strip};

/// Gives the patchbay service. Why: the picker sets the meter source and the routes through it.
fn tap() -> &'static dyn Patchbay {
    services::patchbay()
}
use wbs_common::run_cmd_full;

/// The sink that feeds the meters. Why: a picked app stream goes to this sink; other streams go to the speakers.
const METER_BUS: &str = "wbs_input_bus";

/// The pick (MODE). `app` is Null (everything) or the picked app key, as the raw JSON (JavaScript Object Notation) value that the client sent (as
/// the Python did). `input` is the name of a sound card input source.
///
/// Why: `enforce` and `state` read the pick, and `listen` writes it.
struct Mode {
    app: Value,
    input: Option<String>,
}

/// The current pick. Why: one pick for the whole Tap.
static MODE: Mutex<Mode> = Mutex::new(Mode { app: Value::Null, input: None });

/// Locks the pick. Why: the routes and `enforce` run on different threads.
fn mode() -> std::sync::MutexGuard<'static, Mode> {
    MODE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Runs a command, as Python `_run`: gives stdout when the exit code is 0, else "".
/// Why: the stream, window and sink reads all use it.
pub(crate) fn run(command: &[&str], timeout: f64) -> String {
    match run_cmd_full(command, Duration::from_secs_f64(timeout)) {
        Some((output, 0)) => output,
        _ => String::new(),
    }
}

/// Reads a decimal string as Python `int(text)`: spaces around it, a sign and underscores are accepted.
/// Why: the process id property of a stream must parse as the Python Tap parsed it.
fn python_integer(text: &str) -> Option<i64> {
    let trimmed = python_strip(text);
    let digits = trimmed.strip_prefix(['+', '-']).unwrap_or(trimmed);
    if digits.is_empty() || digits.starts_with('_') || digits.ends_with('_') || digits.contains("__") {
        return None;
    }
    trimmed.replace('_', "").parse().ok()
}

/// One app while `group_apps` collects its streams. Why: the app list groups the streams by app key.
struct App {
    key: String,
    title: String,
    playing: bool,
    streams: Vec<String>,
}

/// Groups the streams into apps, in the order found. `title_of(process_id)` gives the title. Only apps that play stay.
/// Why: the picker lists apps, not streams. The title function is a parameter for the unit test.
fn group_apps(streams: &[Stream], mut title_of: impl FnMut(i64) -> String) -> Vec<Value> {
    let mut apps: Vec<App> = Vec::new();
    for stream in streams {
        let key = stream.key();
        let app_index = match apps.iter().position(|app| app.key == key) {
            Some(index) => index,
            None => {
                apps.push(App { key: key.clone(), title: String::new(), playing: false, streams: Vec::new() });
                apps.len() - 1
            }
        };
        let app = &mut apps[app_index];
        app.streams.push(stream.id.clone());
        if !stream.corked {
            app.playing = true;
        }
        if app.title.is_empty() {
            let process_id = stream.properties.get("application.process.id").map(String::as_str).unwrap_or("0");
            if let Some(process_id) = python_integer(process_id) {
                app.title = title_of(process_id);
            }
        }
    }
    apps.into_iter()
        .filter_map(|mut app| {
            // "Song | YouTube Music - Google Chrome" -> "Song | YouTube Music". Remove the app name at the end.
            let suffix = format!(" - {}", app.key);
            if let Some(title) = app.title.strip_suffix(&suffix) {
                app.title = title.to_string();
            }
            app.playing.then(|| {
                json!({"key": app.key, "name": app.key, "title": app.title, "playing": app.playing, "streams": app.streams})
            })
        })
        .collect()
}

/// Gives one entry for each app that makes sound (it has a stream that is not corked).
/// Why: the picker lists these apps.
pub fn apps() -> Vec<Value> {
    let window_titles = windows();
    group_apps(&list_streams(), |process_id| pick_title(&ancestors(process_id), &window_titles))
}

/// Tells if a JSON value is true in Python. Why: the picker reads the POST body as the Python Tap did.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(boolean) => *boolean,
        Value::Number(number) => number.as_f64().map(|float| float != 0.0).unwrap_or(true),
        Value::String(text) => !text.is_empty(),
        Value::Array(array) => !array.is_empty(),
        Value::Object(object) => !object.is_empty(),
    }
}

/// Gives the physical sound card capture sources with their live level.
/// Why: the picker lists the inputs that the meters can hear.
pub fn inputs() -> Vec<Value> {
    let meters = tap().source_meters();
    let mut entries = Vec::new();
    for source in tap().available_sources() {
        let name = source.get("name").and_then(Value::as_str).unwrap_or("").to_string();
        let real = name.starts_with("alsa_input.") || name.starts_with("bluez_input.");
        if real && !name.ends_with(".monitor") && !tap().is_virtual_sink(&name) {
            let label = match source.get("description") {
                Some(description) if truthy(description) => description.clone(),
                _ => Value::String(name.clone()),
            };
            let decibels = meters.get(&name).and_then(|meter| meter.get("db")).cloned().unwrap_or(json!(-60.0));
            entries.push(json!({"name": name, "label": label, "db": decibels}));
        }
    }
    entries
}

/// Gives what the machine plays out: the monitor of each real speaker or headphone sink (alsa_output.*, and Bluetooth
/// bluez_output.*), with its live level. When you pick one, the meters hear what that output plays.
///
/// Why: the user, 2026-12-11: "this should also have the speaker output and all the bluetooth, the stuff connected to
/// the user's machine that we can tap". A Bluetooth device shows here and under the inputs when it is connected. A
/// device that is only paired has no audio node.
pub fn outputs() -> Vec<Value> {
    let meters = tap().source_meters();
    let mut entries = Vec::new();
    for source in tap().available_sources() {
        let name = source.get("name").and_then(Value::as_str).unwrap_or("").to_string();
        if let Some(entry) = output_entry(&name, source.get("description"), &meters, |sink_name| tap().is_virtual_sink(sink_name)) {
            entries.push(entry);
        }
    }
    entries
}

/// Gives one output row for the source `n`. Gives `None` when `n` is not the monitor of a real speaker or Bluetooth sink.
/// Why: `outputs` uses it; the unit test gives fixed meters and a fixed virtual-sink test.
pub(crate) fn output_entry(source_name: &str, description: Option<&Value>, meters: &Value, is_virtual: impl Fn(&str) -> bool) -> Option<Value> {
    let sink = source_name.strip_suffix(".monitor")?;
    let bluetooth = sink.starts_with("bluez_output.");
    if !(bluetooth || sink.starts_with("alsa_output.")) || is_virtual(sink) {
        return None;
    }
    let label = match description.and_then(Value::as_str) {
        Some(text) if !text.is_empty() => text.strip_prefix("Monitor of ").unwrap_or(text).to_string(),
        _ => sink.to_string(),
    };
    let decibels = meters.get(source_name).and_then(|meter| meter.get("db")).cloned().unwrap_or(json!(-60.0));
    Some(json!({"name": source_name, "label": label, "db": decibels, "bluetooth": bluetooth}))
}

/// Gives the sink for a stream with the app key `key`, for the current pick.
/// Why: `enforce` moves each stream to this sink.
fn wanted_sink<'a>(app: &Value, input: &Option<String>, key: &str, speakers: &'a str) -> &'a str {
    if input.as_deref().map(|input_name| !input_name.is_empty()).unwrap_or(false) {
        speakers
    } else if app.is_null() || app.as_str() == Some(key) {
        METER_BUS
    } else {
        speakers
    }
}

/// Moves each app stream to the correct sink for the current pick. New apps are included.
/// Why: GET /api/listen and each pick call it, so that a new app also follows the pick.
pub fn enforce() {
    let speakers = tap().physical_sink();
    if speakers.is_empty() {
        return;
    }
    let (app, input) = {
        let pick = mode();
        (pick.app.clone(), pick.input.clone())
    };
    let mut sinks: HashMap<String, String> = HashMap::new();
    for line in python_splitlines(&run(&["pactl", "list", "short", "sinks"], 2.0)) {
        let parts: Vec<&str> = line.split('\t').collect();
        if parts.len() >= 2 {
            sinks.insert(parts[0].to_string(), parts[1].to_string());
        }
    }
    let streams = list_streams();
    let mut held = HELD.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    held.retain(|id, _| streams.iter().any(|stream| stream.id == *id));
    for stream in streams {
        let want = if wanted_sink(&app, &input, &stream.key(), &speakers) == METER_BUS {
            METER_BUS.to_string()
        } else {
            speakers.clone()
        };
        if !hold(&mut held, &stream, &want) {
            continue;
        }
        let current = sinks.get(&stream.sink).unwrap_or(&stream.sink);
        if *current != want {
            run(&["pactl", "move-sink-input", &stream.id, &want], 2.0);
        }
    }
}

/// The links of the streams that the picker sends (stream id -> its sink, and its link; None: refused).
///
/// Why: the SDP (Session Description Protocol) contract (user, 2026-12-19: "all pipewire and all hardware should be using SDP to signal
/// connections"): each stream that the picker puts on a sink is a link of the paths while it is there.
static HELD: Mutex<BTreeMap<String, (String, Option<wbs_plugin::path::Link>)>> = Mutex::new(BTreeMap::new());

/// Gives the PipeWire node of a stream: its node.name, else its app key. Why: the link names the stream.
fn stream_node(stream: &Stream) -> String {
    Some(stream.property("node.name")).filter(|name| !name.is_empty()).map(String::from).unwrap_or_else(|| stream.key())
}

/// Holds the link of stream `stream` to sink `want` in `held` (a new one when its sink changed), and tells whether the
/// stream may go there. A link that closes a loop (the sink feeds the stream: feedback) is refused, logged once, and
/// the stream is not moved. Why: `enforce` calls it before each move.
fn hold(held: &mut BTreeMap<String, (String, Option<wbs_plugin::path::Link>)>, stream: &Stream, want: &str) -> bool {
    if held.get(&stream.id).is_none_or(|(sink, _)| sink != want) {
        held.remove(&stream.id);
        let link = match wbs_plugin::path::link(&stream_node(stream), want, format!("Listen picker: {} stream: pactl move-sink-input", stream.key())) {
            Ok(link) => Some(link),
            Err(error) => {
                wbs_log::warn("listen", &format!("{}: not moved, {error}", stream.key()));
                None
            }
        };
        held.insert(stream.id.clone(), (want.to_string(), link));
    }
    held.get(&stream.id).is_some_and(|(_, link)| link.is_some())
}

/// Gives GET /api/listen: the apps, the inputs, the outputs and the pick.
/// Why: the XTM (Ward-Beck XTM console) picker shows these lists.
pub fn state() -> Value {
    let pick = {
        let pick_lock = mode();
        let mut pick_object = Map::new();
        pick_object.insert("app".into(), pick_lock.app.clone());
        pick_object.insert("input".into(), pick_lock.input.clone().map(Value::String).unwrap_or(Value::Null));
        Value::Object(pick_object)
    };
    json!({"apps": apps(), "inputs": inputs(), "outputs": outputs(), "pick": pick})
}

/// Gives the listen picker as a device: what the meters hear (everything, one app, or one sound card input), fed into
/// the meter bus.
///
/// Why: GET /api/plugins lists it. It only reads the pick under its lock (no pactl, no window walk), so it is fast.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let pick = mode();
    vec![wbs_plugin::Device {
        id: "picker".into(),
        label: "LISTEN".into(),
        kind: "listen-picker".into(),
        on: true,
        writes: Vec::new(),
        reads: Vec::new(),
        endpoints: vec!["/api/listen#picker".into()],
        extra: json!({"app": pick.app, "input": pick.input, "meter_bus": METER_BUS,
                      "hears": if pick.input.is_some() { "input" } else if pick.app.is_null() { "everything" } else { "app" }}),
    }]
}

/// Applies the body of POST /api/listen. Gives false when {input} names an unknown source.
///
/// - {app: key|null} meters the desktop audio.
/// - {input: source} meters a sound card input. A `.monitor` from `outputs` meters what a speaker or Bluetooth output
///   plays.
///
/// Why: the XTM picker sets what the meters hear.
pub fn listen(data: &Value) -> bool {
    match data.get("input") {
        Some(input) if truthy(input) => {
            let Some(name) = input.as_str() else { return false };
            if !tap().available_sources().iter().any(|source| source.get("name").and_then(Value::as_str) == Some(name)) {
                return false;
            }
            {
                let mut pick = mode();
                pick.app = Value::Null;
                pick.input = Some(name.to_string());
            }
            tap().set_selected_source(name);
        }
        _ => {
            {
                let mut pick = mode();
                pick.app = data.get("app").cloned().unwrap_or(Value::Null);
                pick.input = None;
            }
            tap().set_selected_source("wbs_input_bus.monitor");
        }
    }
    tap().apply_routes();
    enforce();
    true
}

/// The unit tests of the parse, the filters, the titles and the sink rules.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::streams::{filter_own, parse_sink_inputs};
    use crate::windows::{find_hexadecimal_ids, parse_wm_name, parse_window_process_id, parent_process_id_of_status};

    /// A fixed output of `pactl list sink-inputs`: one app that plays, one parec, one corked app.
    const PACTL: &str = "Sink Input #42\n\tDriver: PipeWire\n\tSink: 84\n\tCorked: no\n\tProperties:\n\t\tapplication.name = \"Google Chrome\"\n\t\tapplication.process.id = \"1234\"\n\t\tmedia.name = \"Playback\"\n\nSink Input #43\n\tSink: 84\n\tCorked: yes\n\tProperties:\n\t\tapplication.process.binary = \"parec\"\n\nSink Input #44\n\tSink: 12\n\tCorked: yes\n\tProperties:\n\t\tapplication.name = \"Firefox\"\n\t\tapplication.process.id = \"x\"\n";

    /// A stream on a sink is a link of the paths while it is there; a move that closes a loop is refused (no move).
    #[test]
    fn a_stream_is_a_link_and_a_loop_is_not_moved() {
        let stream_of = |id: &str, node: &str| Stream { id: id.into(), sink: String::new(), corked: false, properties: HashMap::from([("node.name".to_string(), node.to_string())]) };
        let mut held = BTreeMap::new();
        assert!(hold(&mut held, &stream_of("901", "wbs_test_listen_app"), "wbs_test_listen_bus"));
        assert!(wbs_plugin::path::links().iter().any(|link| link.from == "pw:wbs_test_listen_app" && link.to == "pw:wbs_test_listen_bus"));
        // The bus's monitor plays into a stream that would go back onto the bus: a loop.
        let back = wbs_plugin::path::link("wbs_test_listen_bus.monitor", "wbs_test_listen_echo", "test").expect("a link");
        assert!(!hold(&mut held, &stream_of("902", "wbs_test_listen_echo"), "wbs_test_listen_bus"), "a loop is refused");
        held.clear();
        drop(back);
        assert!(!wbs_plugin::path::links().iter().any(|link| link.from == "pw:wbs_test_listen_app"));
    }

    /// Checks that the device is the one picker on the meter bus.
    #[test]
    fn devices_the_picker() {
        let devices_list = devices();
        assert_eq!((devices_list.len(), devices_list[0].id.as_str(), devices_list[0].kind.as_str()), (1, "picker", "listen-picker"));
        assert_eq!(devices_list[0].endpoints, ["/api/listen#picker"]);
        assert_eq!(devices_list[0].extra["meter_bus"], "wbs_input_bus");
    }

    /// Checks the parse of the streams and the filter of the Tap's own streams.
    #[test]
    fn parses_and_filters_sink_inputs() {
        let all = parse_sink_inputs(PACTL);
        assert_eq!(all.len(), 3);
        assert_eq!(all[0].id, "42");
        assert_eq!(all[0].sink, "84");
        assert!(!all[0].corked && all[1].corked);
        assert_eq!(all[0].property("application.name"), "Google Chrome");
        let kept = filter_own(all, 1234);
        assert_eq!(kept.len(), 1); // The filter removes the own process id and parec.
        assert_eq!(kept[0].id, "44");
    }

    /// Checks that streams group into apps and that the app name leaves the title.
    #[test]
    fn groups_apps_and_trims_title_suffix() {
        let all = parse_sink_inputs(PACTL);
        let apps = group_apps(&all, |process_id| if process_id == 1234 { "Song | YouTube Music - Google Chrome".into() } else { String::new() });
        assert_eq!(apps.len(), 1); // Firefox and parec are corked.
        assert_eq!(apps[0].to_string(), r#"{"key":"Google Chrome","name":"Google Chrome","title":"Song | YouTube Music","playing":true,"streams":["42"]}"#);
    }

    /// Checks the parse of the xprop output and of /proc/<pid>/stat.
    #[test]
    fn xprop_parsing() {
        assert_eq!(find_hexadecimal_ids("_NET_CLIENT_LIST(WINDOW): window id # 0x1a00003, 0x2e00004, 0xZ"), vec!["0x1a00003", "0x2e00004"]);
        assert_eq!(parse_window_process_id("_NET_WM_PID(CARDINAL) = 4242\n"), Some(4242));
        assert_eq!(parse_window_process_id("_NET_WM_PID:  not found.\n"), None);
        assert_eq!(parse_wm_name("_NET_WM_NAME(UTF8_STRING) = \"a \\\"b\\\" c\"\n").as_deref(), Some("a \\\"b\\\" c"));
        assert_eq!(parent_process_id_of_status("123 (we(ird) name) S 77 123 123"), Some(77));
    }

    /// Checks that a title with a media hint wins.
    #[test]
    fn title_prefers_media_hint() {
        let window_titles = vec![(5, "Terminal".to_string()), (5, "Spotify Premium".to_string()), (9, "Other".to_string())];
        assert_eq!(pick_title(&[3, 5, 9], &window_titles), "Spotify Premium");
        assert_eq!(pick_title(&[3], &window_titles), "");
    }

    /// Checks that only the monitors of real speaker and Bluetooth sinks are outputs.
    #[test]
    fn outputs_are_real_speaker_and_bluetooth_monitors() {
        let meters = json!({"alsa_output.pci-0.hdmi.monitor": {"db": -12.5}});
        let output_of = |source_name: &str, description: Option<&Value>| output_entry(source_name, description, &meters, |sink_name| sink_name.starts_with("wbs_"));
        let hdmi = output_of("alsa_output.pci-0.hdmi.monitor", Some(&json!("Monitor of HDMI 2"))).unwrap();
        assert_eq!(hdmi["label"], "HDMI 2");
        assert_eq!(hdmi["db"], -12.5);
        assert_eq!(hdmi["bluetooth"], false);
        let bluetooth = output_of("bluez_output.AA_BB.1.monitor", None).unwrap();
        assert_eq!(bluetooth["label"], "bluez_output.AA_BB.1");
        assert_eq!(bluetooth["bluetooth"], true);
        assert_eq!(bluetooth["db"], -60.0);
        assert!(output_of("alsa_output.pci-0.hdmi", None).is_none()); // The sink, not its monitor.
        assert!(output_of("wbs_hw1.monitor", None).is_none()); // A sink of the Tap.
        assert!(output_of("alsa_input.usb.monitor", None).is_none());
    }

    /// Checks which sink each pick gives a stream.
    #[test]
    fn wanted_sink_rules() {
        let speakers = "alsa_output.x";
        assert_eq!(wanted_sink(&Value::Null, &None, "A", speakers), METER_BUS);
        assert_eq!(wanted_sink(&json!("A"), &None, "A", speakers), METER_BUS);
        assert_eq!(wanted_sink(&json!("B"), &None, "A", speakers), speakers);
        assert_eq!(wanted_sink(&Value::Null, &Some("alsa_input.y".into()), "A", speakers), speakers);
    }

    /// Checks that `python_integer` parses as Python `int`.
    #[test]
    fn python_integer_like_python() {
        assert_eq!(python_integer(" 12 "), Some(12));
        assert_eq!(python_integer("1_0"), Some(10));
        assert_eq!(python_integer("x"), None);
        assert_eq!(python_integer(""), None);
    }
}

/// The test that needs a live desktop. Why: a normal test run has no PipeWire and no X11.
#[cfg(test)]
mod live {
    /// Prints the apps list, to compare with GET /api/listen. Run `cargo test --lib -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn print_live_apps() {
        println!("APPS {}", serde_json::Value::Array(super::apps()));
    }
}
