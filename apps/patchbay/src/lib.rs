// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The patchbay: the WBS (Ward-Beck Systems) virtual sinks and routes, the source list and the meter of each source, the POD-33 test
//! tone (four references), the M452S Bit Buddy, and Reset All / restart / abandon.
//!
//! Why: this crate is the port of the daemon core of ward-beck-audio-tab.py. The XTM (Ward-Beck XTM console) and the TAP page show the
//! sources, the routes, the meters and the generators through its API (Application Programming Interface). The other plugins reach the patchbay only
//! through its service (wbs_plugin::services::patchbay()). The patchbay reaches them only through their services.
//! The Python module globals AVAILABLE_SOURCES, SOURCE_METERS, PHYSICAL_SINK and SELECTED_SOURCE are in `Data`.
//!
//! Locking: `state_lock()` is the Python STATE_LOCK. It is a re-entrant lock that serialises whole operations. The
//! data itself is behind a private standard Mutex. The code holds that mutex only for a few field reads and writes, never
//! across a command, another module or a sleep. Thus the pub accessors are safe with or without `state_lock()`.
//!
//! Dry run: with WBS_DRY_RUN=1, each side effect on the live audio graph only writes a log line. These are: pactl
//! load-module / unload-module, set-default-sink, move-sink-input, the kill of stray processes, the pacat playback of
//! the generators, and the CBC (Canadian Broadcasting Corporation) pipeline stop in Reset All. The read-only commands (pactl list, the parec meters, ps)
//! still run. Use the dry run only to test the HTTP (HyperText Transfer Protocol) layer beside a live daemon
//! (WBS_PORT=18467 WBS_SHM_BASE=<scratch directory> WBS_DRY_RUN=1).
//!
//! This file holds the state, its accessors and the devices. Other files:
//! - sources.rs: the source list (pactl, NMOS (Networked Media Open Specifications), MXL (Media eXchange Layer), AoIP) and the meter of each source.
//! - topology.rs: the WBS sinks, the physical sink, Reset All, restart and teardown.
//! - routes.rs: the four routes (loopbacks) of the selected source.
//! - meters.rs: the 5.1 meter tap reader.
//! - tone.rs: the POD-33 test tone and its four references.
//! - bitbuddy.rs: the M452S Bit Buddy (Bit Spitter).
//! - watchdog.rs: the client watchdog.
//! - plugin.rs: the plugin that connects the crate to the Tap host.

// The plugin connects the crate to the host: routes, services and start (plugin.rs).
pub mod plugin;
pub use plugin::plug;

mod bitbuddy;
mod meters;
mod outcards;
mod routes;
mod sources;
mod tone;
mod topology;
mod watchdog;

pub use bitbuddy::{set_bit_buddy_file, spitter_chunk, start_bit_buddy, stop_bit_buddy};
pub use meters::meter_reader_loop;
pub use routes::{apply_routes, route_table};
pub use sources::{
    aoip_sources, chunk_rms, is_wbs_flow_id, list_sources, mxl_sources, nmos_sources, parse_pactl_sources,
    refresh_sources, source_meter_worker,
};
pub use tone::{
    gated_off, ntp_sample, set_reference_tone, start_test_tone, stop_test_tone, tone_chunk, tone_specification_chunk, ToneSpecification, PULSE_HERTZ,
    PULSE_MILLISECONDS,
};
pub use topology::{
    abandon_ship, detect_physical_sink, full_restart, guard_default_sink, is_virtual_sink, load_module,
    move_all_streams_to, null_sink_arguments, parse_process_list, pick_physical_sink, reset_all, stray_processes, wbs_module_identifiers,
    KEEP_PIPEWIRE_LOOPBACK, STRAY_MODULE_TYPES,
};
pub use watchdog::{client_checkin, client_idle_seconds, client_timeout_seconds, client_watchdog_loop, watchdog_expired};

use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::thread::JoinHandle;

use wbs_common::{dry_run, guard};
use wbs_plugin::services;
use wbs_common::now_f64;

/// The Python-compatible helpers. Why: the reports must give the same JSON (JavaScript Object Notation) as the Python daemon.
pub use wbs_pyshim as py;

/// The names of the four routes, in the order of `Data::routes`.
///
/// Why: POST /api/toggle and GET /api/status name the routes with these words.
pub const ROUTE_NAMES: [&str; 4] = ["meter_tap", "insert_stage", "speaker_split", "test_point_split"];

/// One meter reader's parec: its process identifier, and if it still runs.
///
/// Why: Reset All and the sleep must stop the parecs, but must never kill a process identifier that the system gave to another
/// process.
struct ProcessSlot {
    process_id: u32,
    alive: bool, // The owner clears it (under the data lock) before it reaps the process: no kill of a reused process identifier.
}

/// The state of the patchbay (the Python module globals).
///
/// Why: the API, the meter threads and the generators share this state through one mutex.
struct Data {
    managed_modules: Vec<i64>,
    /// The path link of each managed module that connects sound (a loopback, a remap), by module id: dropped when
    /// the module is unloaded (wbs_plugin::path::link, the SDP (Session Description Protocol) contract).
    module_links: HashMap<i64, wbs_plugin::path::Link>,
    meter_levels: [f64; 4], // left_db, right_db, left_vu, right_vu
    meter_51: [f64; 6],     // The meter tap's 5.1 channels, dBFS (L R C LFE (Low-Frequency Effects) Ls Rs).
    routes: [bool; 4],      // In the order of ROUTE_NAMES.
    physical_sink: String,
    selected_source: String,
    available_sources: Vec<Value>,
    source_meters: Map<String, Value>,
    source_threads: HashMap<String, JoinHandle<()>>,
    source_processes: Vec<(String, ProcessSlot)>, // In the order of insertion (as the Python dict).
    retired: HashSet<String>,
    /// The POD-33's four references (user, 2026-12-09: "none of these should work in partnership with one another").
    /// Each reference is on or off with its own setting and flow. `listen`: it is in the monitor stream into wbs_input_bus.
    reference_tones: [ReferenceTone; REFERENCE_TONES],
    tone_process_id: Option<u32>,
    bit_buddy_active: bool,
    bit_buddy_configuration: Map<String, Value>,
    bit_buddy_process_id: Option<u32>,
}

/// Gives the Bit Buddy's default setting: sweep, pro mode, audio data, 48 kHz.
///
/// Why: the Bit Buddy starts with this setting, and `--check` tests it.
fn default_bit_buddy_configuration() -> Map<String, Value> {
    let mut map = Map::new();
    map.insert("pattern".into(), json!("sweep"));
    map.insert("pro_mode".into(), json!(true));
    map.insert("audio_data".into(), json!(true));
    map.insert("sample_rate".into(), json!(48000));
    map
}

/// Locks and gives the patchbay's data. A poisoned lock still gives the data.
///
/// Why: all files of the crate read and write the data through this one call. Hold it only for a few fields.
fn patchbay_data() -> MutexGuard<'static, Data> {
    static DATA: OnceLock<Mutex<Data>> = OnceLock::new();
    DATA.get_or_init(|| {
        Mutex::new(Data {
            managed_modules: Vec::new(),
            module_links: HashMap::new(),
            meter_levels: [-60.0, -60.0, -42.0, -42.0],
            meter_51: [-60.0; 6],
            routes: [true; 4],
            physical_sink: String::new(),
            selected_source: "wbs_input_bus.monitor".into(),
            available_sources: Vec::new(),
            source_meters: Map::new(),
            source_threads: HashMap::new(),
            source_processes: Vec::new(),
            retired: HashSet::new(),
            reference_tones: std::array::from_fn(|_| ReferenceTone::default()),
            tone_process_id: None,
            bit_buddy_active: false,
            bit_buddy_configuration: default_bit_buddy_configuration(),
            bit_buddy_process_id: None,
        })
    })
    .lock()
    .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Gives a meter value {"db", "vu"}. Why: SOURCE_METERS holds one for each source.
fn meter(decibels: f64, vu: f64) -> Value {
    json!({"db": decibels, "vu": vu})
}

/// Gives AVAILABLE_SOURCES: the list of sources (each has at least "name").
///
/// Why: GET /api/status, POST /api/set_source and the service read the list.
pub fn available_sources() -> Vec<Value> {
    patchbay_data().available_sources.clone()
}
/// Gives SOURCE_METERS: {source_name: {"db": f, "vu": f}}, and wants the meter of each source for WBS_IDLE_SECS.
///
/// Why: the source list (GET /api/status, the TAP page's picker through /api/listen) shows a meter for each source.
/// Only a read keeps a source's parec running (Tap #26); the call comes here also from another rack (the proxy).
pub fn source_meters() -> Value {
    let meters = patchbay_data().source_meters.clone();
    for name in meters.keys() {
        wbs_common::demand::want_key(&sources::meter_key(name));
    }
    Value::Object(meters)
}
/// Gives the physical sink (the speakers). Why: the status and the teardown need it.
pub fn physical_sink() -> String {
    patchbay_data().physical_sink.clone()
}
/// Gives the selected source. Why: the routes, the status and the MXL engine use it.
pub fn selected_source() -> String {
    patchbay_data().selected_source.clone()
}
/// Sets the selected source (with no new routes). Why: POST /api/set_source and the restart set it.
pub fn set_selected_source(name: &str) {
    patchbay_data().selected_source = name.to_string();
}

/// Gives METER_LEVELS: L / R in dBFS and VU (Volume Unit), and each channel of the 5.1 meter tap.
///
/// Why: GET /api/status, the service and the /ws stream show the main meters.
pub fn meter_levels_json() -> Value {
    let (levels, channels) = { let data = patchbay_data(); (data.meter_levels, data.meter_51) };
    // Left and right as before, then each channel of the 5.1 meter tap.
    json!({"left_db": levels[0], "right_db": levels[1], "left_vu": levels[2], "right_vu": levels[3], "layout": "5.1", "channels": NAMES_51, "channels_db": channels})
}

/// Gives ACTIVE_ROUTES: each route name and if it is on. Why: GET /api/status shows the routes.
pub fn routes_json() -> Value {
    let routes = patchbay_data().routes;
    let mut map = Map::new();
    for (index, name) in ROUTE_NAMES.iter().enumerate() {
        map.insert((*name).into(), Value::Bool(routes[index]));
    }
    Value::Object(map)
}

/// The number of the POD-33's references. Why: the API, the data and the devices count to this number.
pub const REFERENCE_TONES: usize = 4;

/// The state of one reference: on, in the monitor stream (`listen`), and its tone setting.
///
/// Why: each reference works alone, with its own setting and flow.
#[derive(Clone, Debug)]
pub struct ReferenceTone {
    pub active: bool,
    pub listen: bool,
    pub specification: ToneSpecification,
}

impl Default for ReferenceTone {
    /// Gives a reference that is on (user, 2026-12-09: "they should start on") and not in the monitor stream.
    fn default() -> Self {
        ReferenceTone { active: true, listen: false, specification: ToneSpecification::default() }
    }
}

/// Gives the test tone state: reference 1's fields at the top (for older pages), and each reference in `refs`.
///
/// Why: GET /api/test_tone, /api/bitbuddy and /api/status show the POD-33.
pub fn test_tone_json() -> Value {
    let data = patchbay_data();
    let one = |number: usize, tone: &ReferenceTone| {
        let specification = &tone.specification;
        json!({"ref": number, "active": tone.active, "listen": tone.listen, "flow": reference_flow(number), "freq": specification.frequency as i64, "freq_r": specification.frequency_right, "level_db": specification.level_decibels,
               "channel": specification.channel, "beep_hz": specification.beep_hertz, "beep_left": specification.beep_left, "pps": specification.pulses_per_second})
    };
    let mut top = one(0, &data.reference_tones[0]);
    top["active"] = json!(data.reference_tones[0].active && data.reference_tones[0].listen);
    top["refs"] = Value::Array(data.reference_tones.iter().enumerate().map(|(number, tone)| one(number, tone)).collect());
    top
}

/// Gives the MXL flow id of reference `number` (0 … 3): wbs-flow-ref-tone, wbs-flow-ref-tone-2 …
///
/// Why: the MXL generator writes each reference into its own flow, and the devices list it.
pub fn reference_flow(number: usize) -> String {
    if number == 0 { "wbs-flow-ref-tone".into() } else { format!("wbs-flow-ref-tone-{}", number + 1) }
}

/// Tells if reference `number` is on. Why: a POST with no `restart` toggles the reference.
pub fn reference_active(number: usize) -> bool {
    patchbay_data().reference_tones.get(number).map(|tone| tone.active).unwrap_or(false)
}

/// Tells if a reference is in the monitor stream (the old single test tone).
///
/// Why: the old toggle, Reset All and the watchdog use the monitor stream as "the test tone is on".
pub fn test_tone_active() -> bool {
    patchbay_data().reference_tones.iter().any(|tone| tone.active && tone.listen)
}

/// Gives {"active": BITBUDDY_ACTIVE, "config": BITBUDDY_CONFIG}. Why: GET /api/bitbuddy and /api/status show it.
pub fn bitbuddy_json() -> Value {
    let data = patchbay_data();
    json!({"active": data.bit_buddy_active, "config": Value::Object(data.bit_buddy_configuration.clone())})
}

/// Tells if the Bit Buddy plays. Why: the API, Reset All and the watchdog check it.
pub fn bitbuddy_active() -> bool {
    patchbay_data().bit_buddy_active
}

/// Gives the Bit Buddy's setting. Why: a POST changes only the fields that it sends.
pub fn bit_buddy_configuration() -> Map<String, Value> {
    patchbay_data().bit_buddy_configuration.clone()
}

/// Does POST /api/toggle: it turns a known route on or off and makes the routes again. The caller holds
/// `state_lock`.
///
/// Why: the TAP page switches each route with it.
pub fn toggle_route(route: &Value) {
    let Some(name) = route.as_str() else { return };
    let Some(index) = ROUTE_NAMES.iter().position(|route_name| *route_name == name) else { return };
    {
        let mut data = patchbay_data();
        data.routes[index] = !data.routes[index];
    }
    apply_routes();
}

/// Does POST /api/force_speakers: the speaker route on, and the routes made again.
///
/// Why: the user must be able to get the speakers back with one click.
pub fn force_speakers() {
    patchbay_data().routes[2] = true;
    apply_routes();
}

/// Sends signal `signal` to one of the daemon's own children (the meter parecs, the tone or Bit Buddy pacat).
///
/// Why: the daemon must stop what it started. This is always real, also in a dry run.
fn kill_process(process_id: u32, signal: i32) -> bool {
    wbs_sys::kill(process_id, signal)
}

/// Sends SIGTERM to a process and tells if it was delivered (Python _kill_pid).
///
/// Why: Reset All stops the stray processes of other programs with it. A dry run only writes a log line.
fn _kill_process(process_id: u32) -> bool {
    if dry_run() {
        println!("[DRY RUN] kill -15 {process_id}");
        return false;
    }
    kill_process(process_id, wbs_sys::SIGTERM)
}

/// Splits the output of `pactl list short …` into lines of tab-separated fields.
///
/// Why: the sink, module and sink-input lists all have this form.
fn tab_lines(out: &str) -> Vec<Vec<&str>> {
    out.lines().map(|line| line.split('\t').collect()).collect()
}

/// The bus names: the WBS null sinks (sink_name, device.description, node.nick), hardware 1 and hardware 2 (the TAP's two
/// outputs to hardware) and the 5.1 channel map. They are in wbs_plugin::buses.
///
/// Why: the other plugins use the same names. The re-export keeps this crate's public API.
pub use wbs_plugin::buses::{HW1, HW2, MAP_51, NAMES_51, SURROUND_SINKS, WBS_SINKS};

/// Gives the pipeline report, at most 3 s old (Python `get_cached_pipeline(engine, max_age=3.0)`).
///
/// Why: GET /api/status gives the report, and the pages poll the status often. A new report takes time.
pub fn get_cached_pipeline() -> Value {
    static CACHE: Mutex<Option<(Value, f64)>> = Mutex::new(None);
    let mut cache = CACHE.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let now = now_f64();
    let stale = match &*cache {
        Some((value, time)) => now - *time > 3.0 || !py::truthy(value),
        None => true,
    };
    if stale {
        if let Some(value) = guard(|| services::pipeline().inspect_full()) {
            *cache = Some((value, now));
        }
    }
    cache.as_ref().map(|(value, _)| value.clone()).unwrap_or_else(|| Value::Object(Map::new()))
}

/// Gives the patchbay's devices for GET /api/plugins: its six virtual sinks (To Tap, hardware 1, hardware 2, and the internal
/// insert bus, meter tap and test point), the POD-33's four references and the Bit Buddy (M452S Bit Spitter).
///
/// Why: the plugins list shows each instance of each plugin. The call is fast: it reads its own state under its lock
/// (no pactl).
pub fn devices() -> Vec<wbs_plugin::Device> {
    use wbs_plugin::Device;
    let data = patchbay_data();
    let up = !data.managed_modules.is_empty();
    let route = |route_name: &str| ROUTE_NAMES.iter().position(|candidate| *candidate == route_name).map(|index| data.routes[index]);
    let mut device_list: Vec<Device> = WBS_SINKS
        .iter()
        .map(|(name, description, nick)| {
            // The route (loopback) that feeds each sink. None: the apps feed To Tap, and the hardware grid feeds hardware 2.
            let route_name_of_sink = match *name {
                "wbs_meter_tap" => Some("meter_tap"),
                "wbs_insert_bus" => Some("insert_stage"),
                sink_name if sink_name == HW1 => Some("speaker_split"),
                "wbs_test_point" => Some("test_point_split"),
                _ => None,
            };
            let fed_by = route_name_of_sink.and_then(route);
            let endpoints = match (route_name_of_sink, *name) {
                (Some(route_name_text), _) => vec![format!("/api/toggle#{route_name_text}")],
                (None, "wbs_input_bus") => vec!["/api/set_source#wbs_input_bus.monitor".into()],
                _ => Vec::new(),
            };
            Device {
                id: name.to_string(),
                label: nick.to_string(),
                kind: "virtual-sink".into(),
                on: up && fed_by.unwrap_or(true),
                writes: Vec::new(),
                reads: Vec::new(),
                endpoints,
                extra: json!({"description": description, "monitor": format!("{name}.monitor"),
                              "channels": if SURROUND_SINKS.contains(name) { 6 } else { 2 },
                              "internal": wbs_plugin::buses::is_internal_sink(name), "route_on": fed_by,
                              "selected_source": if *name == "wbs_meter_tap" || *name == "wbs_insert_bus" { json!(data.selected_source) } else { Value::Null }}),
            }
        })
        .collect();
    for (number, tone) in data.reference_tones.iter().enumerate() {
        let specification = &tone.specification;
        device_list.push(Device {
            id: format!("ref{}", number + 1),
            label: format!("REF {}", number + 1),
            kind: "tone-generator".into(),
            on: tone.active,
            writes: vec![reference_flow(number)],
            reads: Vec::new(),
            endpoints: vec![format!("/api/test_tone#ref{}", number + 1)],
            extra: json!({"ref": number, "listen": tone.listen, "freq": specification.frequency, "level_db": specification.level_decibels, "channel": specification.channel}),
        });
    }
    device_list.push(Device {
        id: "bitbuddy".into(),
        label: "M452S BIT BUDDY".into(),
        kind: "test-signal-generator".into(),
        on: data.bit_buddy_active,
        writes: Vec::new(),
        reads: Vec::new(),
        endpoints: vec!["/api/bitbuddy#bitbuddy".into(), "/api/bitbuddy/file#bitbuddy".into()],
        extra: json!({"plays_into": "wbs_input_bus", "pattern": data.bit_buddy_configuration.get("pattern"), "sample_rate": data.bit_buddy_configuration.get("sample_rate")}),
    });
    device_list
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bitbuddy::{base64_decode, spitter_parameters};
    use wbs_common::state_lock;
    use wbs_generators::spitter::SpitterSynth;

    /// The route loopbacks are links of the paths (the SDP contract): a loopback is a link while it is held, one into
    /// itself or one that closes a loop is refused, and a null sink connects nothing. No PipeWire: only the paths.
    #[test]
    fn module_loopbacks_are_links_of_the_paths() {
        use crate::topology::module_link;
        let arguments = |words: &[&str]| words.iter().map(|word| word.to_string()).collect::<Vec<String>>();
        let forward = module_link(&arguments(&["module-loopback", "source=pbtest_a.monitor", "sink=pbtest_b", "latency_msec=40"])).unwrap().unwrap();
        assert!(wbs_plugin::path::links().iter().any(|link| link.from == "pw:pbtest_a" && link.to == "pw:pbtest_b"));
        let back = module_link(&arguments(&["module-loopback", "source=pbtest_b.monitor", "sink=pbtest_a"])).unwrap();
        assert!(back.unwrap_err().contains("feedback"), "b -> a closes the loop a -> b");
        assert!(module_link(&arguments(&["module-loopback", "source=pbtest_c.monitor", "sink=pbtest_c"])).unwrap().is_err());
        assert!(module_link(&arguments(&["module-null-sink", "sink_name=pbtest_d"])).is_none());
        let remap = module_link(&arguments(&["module-remap-source", "source_name=pbtest_out", "master=pbtest_b.monitor"])).unwrap().unwrap();
        drop(forward);
        assert!(!wbs_plugin::path::links().iter().any(|link| link.from == "pw:pbtest_a"), "the unload drops the link");
        drop(remap);
    }

    #[test]
    fn devices_list_sinks_reference_tones_and_bit_buddy() {
        let device_list = devices();
        assert_eq!(device_list.len(), WBS_SINKS.len() + REFERENCE_TONES + 1);
        assert_eq!(device_list[0].id, "wbs_input_bus");
        assert!(device_list.iter().flat_map(|device| &device.endpoints).all(|endpoint| endpoint.starts_with("/api/")));
        assert_eq!(device_list.iter().find(|device| device.id == "wbs_meter_tap").unwrap().endpoints, ["/api/toggle#meter_tap"]);
        let reference_1 = device_list.iter().find(|device| device.id == "ref1").unwrap();
        assert_eq!((reference_1.kind.as_str(), reference_1.writes[0].as_str()), ("tone-generator", "wbs-flow-ref-tone"));
        assert_eq!(device_list.last().unwrap().id, "bitbuddy");
        assert_eq!(device_list.iter().filter(|device| device.kind == "virtual-sink").count(), 6);
    }

    #[test]
    fn python_float_representation() {
        assert_eq!(py::repr_float(-20.0), "-20.0");
        assert_eq!(py::repr_float(1795398043.5718203), "1795398043.5718203");
        assert_eq!(py::repr_float(1e-5), "1e-05");
        assert_eq!(py::repr_float(0.0001), "0.0001");
        assert_eq!(py::repr_float(1e16), "1e+16");
        assert_eq!(py::repr_float(1e15), "1000000000000000.0");
        assert_eq!(py::repr_float(-0.10902614146471024), "-0.10902614146471024");
        assert_eq!(py::repr_float(1.5e300), "1.5e+300");
        assert_eq!(py::repr_float(2683.17), "2683.17");
        assert_eq!(py::repr_float(0.0), "0.0");
        assert_eq!(py::repr_float(123456789012345678.0), "1.2345678901234568e+17");
    }

    #[test]
    fn python_dumps_matches_python() {
        let value: Value = serde_json::from_str(
            r#"{"a": [1, 2.5, "x\u00e9\ud83d\udce1\"\n"], "b": {}, "c": [], "d": null, "e": true, "f": -100.0}"#,
        )
        .unwrap();
        assert_eq!(py::dumps(&value), py::dumps_local(&value));
        assert_eq!(
            py::dumps(&value),
            r#"{"a": [1, 2.5, "x\u00e9\ud83d\udce1\"\n"], "b": {}, "c": [], "d": null, "e": true, "f": -100.0}"#
        );
    }

    #[test]
    fn python_round_ties_even() {
        assert_eq!(py::round(0.25, 1), 0.2);
        assert_eq!(py::round(0.35, 1), 0.3); // In binary, 0.35 is below the tie.
        assert_eq!(py::round(2.675, 2), 2.67);
        assert_eq!(py::round(-99.95, 1), -100.0); // In binary: -99.9500000000000028.
        assert_eq!(py::round(3.57182031, 4), 3.5718);
    }

    #[test]
    fn python_integer_parse() {
        assert_eq!(py::parse_int(" 360 ").unwrap(), 360);
        assert_eq!(py::parse_int("-1").unwrap(), -1);
        assert_eq!(py::parse_int("1_000").unwrap(), 1000);
        assert!(py::parse_int("1.5").is_err());
        assert!(py::parse_int("").is_err());
        assert_eq!(py::integer_of(&json!(1000.9)).unwrap(), 1000);
        assert_eq!(py::integer_of(&json!("48000")).unwrap(), 48000);
        assert!(py::integer_of(&json!(null)).is_err());
        assert_eq!(py::float_of(&json!("-12.5")).unwrap(), -12.5);
    }

    #[test]
    fn python_string_of() {
        assert_eq!(py::str_of(&json!(null)), "None");
        assert_eq!(py::str_of(&json!(8)), "8");
        assert_eq!(py::str_of(&json!(["8"])), "['8']");
        assert_eq!(py::str_of(&json!(true)), "True");
    }

    #[test]
    fn virtual_sinks() {
        assert!(is_virtual_sink(""));
        assert!(is_virtual_sink("wbs_input_bus"));
        assert!(is_virtual_sink("alsa_output.platform-snd_aloop.0.analog-stereo"));
        assert!(is_virtual_sink("XTM_Null_Sink"));
        assert!(is_virtual_sink("input.pw-loopback-123"));
        assert!(!is_virtual_sink("alsa_output.pci-0000_01_00.1.hdmi-stereo-extra1.9"));
        assert!(!is_virtual_sink("bluez_output.AA_BB.1"));
    }

    #[test]
    fn physical_sink_priorities() {
        let out = "1\twbs_input_bus\tmodule-null-sink.c\ts16le 2ch 48000Hz\tIDLE\n\
                   2\talsa_output.platform-snd_aloop.0.analog-stereo\tPipeWire\ts32le 2ch 48000Hz\tIDLE\n\
                   3\tbluez_output.AA.1\tPipeWire\ts16le 2ch 48000Hz\tIDLE\n\
                   4\talsa_output.pci-0000_01_00.1.hdmi-stereo\tPipeWire\ts32le 2ch 48000Hz\tIDLE";
        assert_eq!(pick_physical_sink(out, || unreachable!()), "alsa_output.pci-0000_01_00.1.hdmi-stereo");
        let out2 = "1\twbs_input_bus\tx\n3\tbluez_output.AA.1\tx";
        assert_eq!(pick_physical_sink(out2, || unreachable!()), "bluez_output.AA.1");
        let out3 = "1\twbs_input_bus\tx\n2\tmy_speakers\tx";
        assert_eq!(pick_physical_sink(out3, || "wbs_input_bus".into()), "my_speakers");
        assert_eq!(pick_physical_sink(out3, || "other_real".into()), "other_real");
        assert_eq!(pick_physical_sink("1\twbs_a\tx", String::new), "wbs_a");
        assert_eq!(pick_physical_sink("", String::new), "");
    }

    #[test]
    fn pactl_sources_parse() {
        let out = "Source #52\n\tState: SUSPENDED\n\tName: wbs_input_bus.monitor\n\tDescription: Monitor of WBS_Input_Bus\n\
                   \tDriver: PipeWire\nSource #60\n\tName: XTM_Audio_Source\n\tDriver: x\n";
        let sources = parse_pactl_sources(out);
        assert_eq!(
            py::dumps(&Value::Array(sources)),
            r#"[{"name": "wbs_input_bus.monitor", "description": "Monitor of WBS_Input_Bus"}, {"name": "XTM_Audio_Source", "description": "XTM_Audio_Source"}]"#
        );
    }

    #[test]
    fn nmos_source_shape() {
        let nodes: Value = serde_json::from_str(
            r#"[{"id": "n", "label": "uNet2500 (Archwave)", "hostname": "WBS-32me", "ip": "44.44.44.158",
                "flows": [{"id": "00010001-0000-1000-8004-0007f54206a2", "label": "32ME-STREAM-1",
                "tags": {"channels": ["8"], "clockRate": ["48000"], "encodingName": ["L24"]}}]}]"#,
        )
        .unwrap();
        let sources = nmos_sources(nodes.as_array().unwrap());
        assert_eq!(
            py::dumps(&sources[0]),
            r#"{"name": "nmos:44.44.44.158:00010001-0000-1000-8004-0007f54206a2", "description": "\ud83d\udce1 NMOS: WBS-32me \u2014 32ME-STREAM-1 (8ch L24 @ 48000Hz)", "nmos": true, "node_ip": "44.44.44.158", "node_label": "WBS-32me", "flow_id": "00010001-0000-1000-8004-0007f54206a2", "flow_label": "32ME-STREAM-1", "channels": "8", "rate": "48000"}"#
        );
    }

    #[test]
    fn aoip_source_shape() {
        let streams: Value = serde_json::from_str(
            r#"{"dante": {"devices": [{"name": "Metro16-DANTE2AVB", "ip": "44.44.44.184", "engine": "Audinate DCM"}]},
                "ravenna": {"streams": [{"name": "32ME-STREAM-1", "ip": "44.44.44.158", "port": 554, "url": "u"}]},
                "aes67_sap": {"active_announcements": [{"session_name": "S", "multicast_ip": "239.1.1.1", "port": 5004}]}}"#,
        )
        .unwrap();
        let sources = aoip_sources(&streams);
        assert_eq!(sources.len(), 4);
        assert_eq!(
            py::dumps(&sources[0]),
            r#"{"name": "dante:Metro16-DANTE2AVB:Ch1-Ch2", "description": "\ud83c\udfb5 DANTE: Metro16-DANTE2AVB \u2014 Ch 1 & 2 (Audinate DCM @ 48kHz L24)", "dante": true, "device": "Metro16-DANTE2AVB", "ip": "44.44.44.184"}"#
        );
        assert_eq!(
            sources[2]["description"],
            "\u{1F4FB} RAVENNA: 32ME-STREAM-1 \u{2014} rtsp://44.44.44.158:554/32ME-STREAM-1 (Archwave uNet2500)"
        );
        assert_eq!(sources[3]["name"], "aes67:S");
    }

    #[test]
    fn mxl_source_shape() {
        let domains: Value = serde_json::from_str(
            r#"{"own": {"flows": [{"flow_id": "x", "format": "urn:x-nmos:format:audio"}]},
                "Ward-Beck Test Signals": {"flows": [{"flow_id": "25030044-0440-4416-8000-000000000009", "label": "L", "description": "D", "format": "urn:x-nmos:format:audio"},
                                                     {"flow_id": "v", "format": "urn:x-nmos:format:video"}]},
                "exercise-4": {"flows": [{"id": "abcdefghij", "channel_count": 2}]}}"#,
        )
        .unwrap();
        let sources = mxl_sources(&domains, "own");
        assert_eq!(sources.len(), 2);
        assert_eq!(
            py::dumps(&sources[0]),
            r#"{"name": "mxl:Ward-Beck Test Signals:25030044-0440-4416-8000-000000000009", "description": "\u26a1 WBS TEST SIGNAL (Ward-Beck Test Signals): L \u2014 D", "mxl": true, "domain": "Ward-Beck Test Signals", "flow_id": "25030044-0440-4416-8000-000000000009", "flow_label": "L", "is_wbs_test_signal": true}"#
        );
        assert_eq!(sources[1]["description"], "\u{1F39B}\u{FE0F} CBC MXL (exercise-4): abcdefgh \u{2014} ");
    }

    #[test]
    fn mxl_sources_classify_per_flow_and_dedupe() {
        let domains: Value = serde_json::from_str(
            r#"{"own": {"flows": [{"flow_id": "own-1", "format": "urn:x-nmos:format:audio"}]},
                "Ward-Beck Test Signals": {"flows": [
                    {"flow_id": "25030044-0440-4416-8000-000000000001", "label": "TONE", "format": "urn:x-nmos:format:audio"},
                    {"flow_id": "d72362ef-1111-2222-3333-444444444444", "label": "clip-player-audio", "format": "urn:x-nmos:format:audio"},
                    {"flow_id": "d72362ef-5555-2222-3333-444444444444", "label": "clip-player-video", "format": "urn:x-nmos:format:video"},
                    {"id": "wbs-bitbuddy", "channel_count": 2}]},
                "domain_1": {"flows": [
                    {"flow_id": "d72362ef-1111-2222-3333-444444444444", "label": "clip-player-audio", "format": "urn:x-nmos:format:audio"},
                    {"flow_id": "own-1", "format": "urn:x-nmos:format:audio"}]}}"#,
        )
        .unwrap();
        let sources = mxl_sources(&domains, "own");
        let names: Vec<&str> = sources.iter().map(|source| source["name"].as_str().unwrap()).collect();
        assert_eq!(
            names,
            [
                "mxl:Ward-Beck Test Signals:25030044-0440-4416-8000-000000000001",
                "mxl:Ward-Beck Test Signals:d72362ef-1111-2222-3333-444444444444",
                "mxl:Ward-Beck Test Signals:wbs-bitbuddy",
            ]
        );
        assert_eq!(sources[0]["is_wbs_test_signal"], true);
        assert_eq!(sources[1]["is_wbs_test_signal"], false);
        assert_eq!(sources[1]["description"], "\u{1F39B}\u{FE0F} CBC MXL (Ward-Beck Test Signals): clip-player-audio \u{2014} ");
        assert_eq!(sources[2]["is_wbs_test_signal"], true);
        assert!(sources[2]["description"].as_str().unwrap().starts_with("\u{26A1} WBS TEST SIGNAL (Ward-Beck Test Signals): wbs-bitb"));
        assert!(is_wbs_flow_id("WBS-x") && !is_wbs_flow_id("d72362ef"));
    }

    #[test]
    fn routes_and_safeguard() {
        let (loops, muted) = route_table("wbs_input_bus.monitor", [true; 4], "alsa_output.x");
        assert!(!muted);
        assert_eq!(loops.len(), 4);
        assert_eq!(loops[0], ["module-loopback", "source=wbs_input_bus.monitor", "sink=wbs_meter_tap", "latency_msec=40"]);
        assert_eq!(loops[2], ["module-loopback", "source=wbs_insert_bus.monitor", "sink=wbs_hw1", "latency_msec=40"]);
        assert_eq!(loops[3], ["module-loopback", "source=wbs_insert_bus.monitor", "sink=wbs_test_point", "latency_msec=40"]);
        let (loops, muted) = route_table("alsa_input.usb-mic", [true; 4], "alsa_output.x");
        assert!(muted);
        assert_eq!(loops.len(), 3);
        let (loops, _) = route_table("x.monitor", [false, true, true, false], "");
        assert_eq!(loops.len(), 2); // hardware 1 is always there, with or without a speaker card.
    }

    #[test]
    fn module_and_ps_parsing() {
        let modules = "536870913\tmodule-null-sink\tsink_name=wbs_input_bus sink_properties=device.description=WBS_Input_Bus\n\
                    7\tmodule-loopback\tsource=wbs_input_bus.monitor sink=wbs_meter_tap\n9\tmodule-x\t";
        assert_eq!(wbs_module_identifiers(modules), vec![536870913, 7]);
        let process_list = "    1     0 /sbin/init\n  100     1 parec --device=x\n  200   300 pw-loopback --name XTM_Audio_Bridge\n\
                  201   300 pw-loopback -n other\n  300     1 /usr/lib/systemd/systemd --user\n  400   300 pacat x\n  500   999 parec y\n  999     1 me";
        let rows = parse_process_list(process_list);
        assert_eq!(rows.len(), 8);
        let strays: Vec<u32> = stray_processes(&rows, 999).into_iter().map(|row| row.0).collect();
        assert_eq!(strays, vec![100, 201, 400]);
    }

    #[test]
    fn generators() {
        let mut phase = 0.0;
        let chunk = tone_chunk(&mut phase, 2.0 * std::f64::consts::PI * 1000.0 / 48000.0, 4);
        let samples: Vec<i16> = chunk.chunks(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]])).collect();
        assert_eq!(samples, vec![0, 0, 538, 538, 1067, 1067, 1578, 1578]);
        let mut configuration = default_bit_buddy_configuration();
        configuration.insert("pattern".into(), json!("tone"));
        configuration.insert("level_db".into(), json!(-20));
        configuration.insert("ch_b".into(), json!("invert"));
        let mut synthesizer = SpitterSynth::new(spitter_parameters(&configuration), 48000.0);
        let chunk = spitter_chunk(&mut synthesizer, 3);
        let samples: Vec<i16> = chunk.chunks(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]])).collect();
        assert_eq!(samples[2], -samples[3], "channel B inverted");
        assert!(samples[4] > 0 && samples[4] < 3300);
        assert_eq!(base64_decode("AAEC/w==").unwrap(), vec![0, 1, 2, 255]);
        let specification = ToneSpecification { frequency: 1000.0, frequency_right: Some(4000.0), level_decibels: -20.0, channel: "stereo".into(), beep_hertz: 0.0, beep_left: false, pulses_per_second: 0.0 };
        let chunk = tone_specification_chunk(&specification, &mut (0.0, 0.0, 0), 3);
        let samples: Vec<i16> = chunk.chunks(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]])).collect();
        assert_eq!(samples[2], (0.1 * (2.0 * std::f64::consts::PI / 48.0).sin() * 32767.0) as i16);
        assert_eq!(samples[3], (0.1 * (2.0 * std::f64::consts::PI / 12.0).sin() * 32767.0) as i16, "right at 4 kHz");
        // Beep 2 times each second, left only: in the second quarter second, the left is silent and the right is on.
        let pps = ToneSpecification { pulses_per_second: 10.0, ..Default::default() };
        assert!(!gated_off(&pps, 0) && !gated_off(&pps, 479), "a 10 ms pulse on the tick");
        assert!(gated_off(&pps, 480) && !gated_off(&pps, 4800), "off after it, on again at the next 1/10 s");
        let beep = ToneSpecification { frequency: 1000.0, frequency_right: None, level_decibels: -20.0, channel: "stereo".into(), beep_hertz: 2.0, beep_left: true, pulses_per_second: 0.0 };
        let chunk = tone_specification_chunk(&beep, &mut (0.0, 0.0, 0), 24000);
        let samples: Vec<i16> = chunk.chunks(2).map(|pair| i16::from_le_bytes([pair[0], pair[1]])).collect();
        let (on, off) = (&samples[2 * 1000..2 * 1100], &samples[2 * 13000..2 * 13100]);
        assert!(on.chunks(2).any(|frame| frame[0] != 0) && off.chunks(2).all(|frame| frame[0] == 0) && off.chunks(2).any(|frame| frame[1] != 0));
    }

    #[test]
    fn reentrant_lock_reentrant() {
        let _first = state_lock();
        let _second = state_lock();
    }
}

#[cfg(test)]
mod default_sink_tests {
    use super::null_sink_arguments;

    #[test]
    fn internal_buses_never_become_the_default() {
        let arguments = |name: &str| null_sink_arguments(name, "d", "n").join(" ");
        for sink_name in wbs_plugin::buses::INTERNAL_SINKS {
            assert!(arguments(sink_name).contains("priority.session=0 priority.driver=0"), "{sink_name}");
        }
        assert!(!arguments("wbs_input_bus").contains("priority.session"), "To Tap keeps the usual priority");
        assert!(wbs_plugin::buses::is_internal_sink("wbs_insert_bus") && !wbs_plugin::buses::is_internal_sink("wbs_input_bus"));
    }
}

#[cfg(test)]
mod watchdog_tests {
    use super::watchdog_expired;

    #[test]
    fn expires_only_when_on_and_idle() {
        assert!(!watchdog_expired(false, Some(100.0), 12.0));
        assert!(!watchdog_expired(true, Some(3.0), 12.0));
        assert!(watchdog_expired(true, Some(12.5), 12.0));
        assert!(watchdog_expired(true, None, 12.0));
        assert!(!watchdog_expired(true, None, 0.0));
    }

    #[test]
    fn internal_points_are_51_the_edges_stereo() {
        use super::*;
        let meter = null_sink_arguments("wbs_meter_tap", "Meter", "Meter");
        assert!(meter.contains(&"channels=6".to_string()));
        assert!(meter.iter().any(|argument| argument == "channel_map=front-left,front-right,front-center,lfe,rear-left,rear-right"));
        for edge in ["wbs_input_bus", "wbs_hw1", "wbs_hw2"] {
            assert!(!null_sink_arguments(edge, "x", "x").iter().any(|argument| argument.starts_with("channels=")), "{edge} stays stereo");
        }
        let levels = meter_levels_json();
        assert_eq!(levels["layout"], "5.1");
        assert_eq!(levels["channels_db"].as_array().unwrap().len(), 6);
    }
}
