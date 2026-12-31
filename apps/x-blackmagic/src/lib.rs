// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! BLACKMAGIC (X750, XTM (Ward-Beck XTM console) issue WardBeckSystems/XTM.WBSps.ca#299): ATEM switchers, Videohub
//! routers and HyperDeck recorders, over their network protocols. No vendor SDK (Software Development Kit). A plugin of
//! its own, so that an install can leave it out. UNTESTED ON REAL HARDWARE: the tests talk to stand-ins.
//!
//! - Up to 8 devices, added by hand or from those heard on the network (discovery.rs). Each on: a thread keeps the
//!   connection (link.rs).
//! - Tally: IS-07 tallies `blackmagic/<n>/…`. An ATEM with TALLY on also writes `tally/external/src/<source>/…`, which
//!   the TALLY MASTER (apps/x-tally) takes beside the console's own vision mixer.
//! - Control: each an IS-12 parameter, declared when the device first says what it has.
//!
//! API (Application Programming Interface):
//! ```text
//! GET  /api/blackmagic {devices: [{number, kind, name, host, port, on, tally, connected, error,
//!                       switcher?: {product, inputs: [{source, name, short, program, preview}], buses: [{mix_effect,
//!                       program, preview, in_transition}]}, router?: {model, inputs: [label], outputs: [{label, input, locked}]},
//!                       deck?: {model, status, slot, clip, timecode, refusal}}], found: [{name, host, kind, port}]}
//! POST /api/blackmagic {device, kind?: "atem"|"videohub"|"hyperdeck", name?, host?, port?, on?, tally?} |
//!                      {device, remove: true} | ATEM: {device, cut: true} | {device, auto: true} |
//!                      {device, program: source} | {device, preview: source} (each with mix_effect?, from 1) |
//!                      Videohub: {device, output, input} (from 1) | HyperDeck: {device, transport:
//!                      "play"|"stop"|"record"} | {device, clip}
//! ```

mod atem;
mod discovery;
mod hyperdeck;
mod link;
mod plugin;
mod videohub;

pub use plugin::plug;

use link::{Order, Said};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Mutex, MutexGuard};
use std::time::Duration;
use wbs_plugin::params::Parameter;

pub const DEVICES: usize = 8;
const ROUTE: &str = "/api/blackmagic";
const MODULE: &str = "xblackmagic";
/// The most router outputs and switcher inputs that get IS-12 parameters and tallies.
const PARAMETER_PLACES: usize = 128;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Atem,
    Videohub,
    Hyperdeck,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Atem => "atem",
            Kind::Videohub => "videohub",
            Kind::Hyperdeck => "hyperdeck",
        }
    }

    fn of(name: &str) -> Option<Kind> {
        [Kind::Atem, Kind::Videohub, Kind::Hyperdeck].into_iter().find(|kind| kind.name() == name)
    }

    fn port(self) -> u16 {
        match self {
            Kind::Atem => atem::PORT,
            Kind::Videohub => videohub::PORT,
            Kind::Hyperdeck => hyperdeck::PORT,
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
struct Settings {
    kind: Kind,
    name: String,
    host: String,
    /// 0: the protocol's own port
    port: u16,
    on: bool,
    /// an ATEM's programme and preview go to the TALLY MASTER
    tally: bool,
}

struct Device {
    settings: Settings,
    /// the thread's orders; dropping it ends the thread
    orders: Option<Sender<Order>>,
    generation: u64,
    connected: bool,
    error: String,
    said: Said,
}

#[derive(Default)]
struct State {
    devices: BTreeMap<usize, Device>,
    generation: u64,
    /// what each tally was last written with
    written: HashMap<String, Value>,
}

fn lock() -> MutexGuard<'static, State> {
    static STATE: std::sync::OnceLock<Mutex<State>> = std::sync::OnceLock::new();
    STATE.get_or_init(|| {
        let mut state = State::default();
        if let Some(saved) = std::fs::read_to_string(path()).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()) {
            for body in saved.as_array().into_iter().flatten().filter_map(Value::as_object) {
                if let Ok((number, Some(settings))) = configure(&state, body) {
                    state.devices.insert(number, Device { settings, orders: None, generation: 0, connected: false, error: String::new(), said: Said::Nothing });
                }
            }
        }
        Mutex::new(state)
    }).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("blackmagic.json")
}

fn saved(state: &State) -> Value {
    state.devices.iter().map(|(number, device)| {
        let settings = &device.settings;
        json!({"device": number, "kind": settings.kind.name(), "name": settings.name, "host": settings.host, "port": settings.port, "on": settings.on, "tally": settings.tally})
    }).collect()
}

fn whole(body: &Map<String, Value>, key: &str, minimum: u64, maximum: u64) -> Result<Option<u64>, String> {
    body.get(key).map(|value| value.as_f64().map(f64::round).filter(|number| *number >= minimum as f64 && *number <= maximum as f64).map(|number| number as u64).ok_or_else(|| format!("{key} must be {minimum} … {maximum}"))).transpose()
}

/// Gives the device number of a body and, when the body changes settings, the new settings (None: none changed).
fn configure(state: &State, body: &Map<String, Value>) -> Result<(usize, Option<Settings>), String> {
    let number = whole(body, "device", 1, DEVICES as u64)?.ok_or("give device")? as usize;
    if !["kind", "name", "host", "port", "on", "tally"].iter().any(|key| body.contains_key(*key)) {
        return Ok((number, None));
    }
    let kind = body.get("kind").map(|kind| kind.as_str().and_then(Kind::of).ok_or("kind is atem, videohub or hyperdeck")).transpose()?;
    let mut settings = match state.devices.get(&number) {
        Some(device) => device.settings.clone(),
        None => {
            let kind = kind.ok_or("give kind for a new device")?;
            Settings { kind, name: format!("{} {number}", kind.name().to_uppercase()), host: String::new(), port: 0, on: false, tally: false }
        }
    };
    if let Some(kind) = kind { settings.kind = kind; }
    for (key, field) in [("name", &mut settings.name), ("host", &mut settings.host)] {
        if let Some(value) = body.get(key) {
            *field = value.as_str().filter(|text| text.len() <= 128 && !text.chars().any(char::is_control)).ok_or_else(|| format!("{key} must be text"))?.to_string();
        }
    }
    if let Some(port) = whole(body, "port", 0, 65535)? { settings.port = port as u16; }
    if let Some(on) = body.get("on") { settings.on = on.as_bool().ok_or("on is true or false")?; }
    if let Some(tally) = body.get("tally") { settings.tally = tally.as_bool().ok_or("tally is true or false")?; }
    Ok((number, Some(settings)))
}

/// Ends a device's thread and, when the device is on, starts a new one.
fn open(state: &mut State, number: usize) {
    state.generation += 1;
    let generation = state.generation;
    let Some(device) = state.devices.get_mut(&number) else { return };
    (device.generation, device.orders, device.connected, device.error, device.said) = (generation, None, false, String::new(), Said::Nothing);
    let settings = device.settings.clone();
    if !settings.on || settings.host.is_empty() {
        return;
    }
    let (sender, orders) = channel();
    device.orders = Some(sender);
    wbs_plugin::spawn_named("blackmagic-link", move || {
        let port = if settings.port == 0 { settings.kind.port() } else { settings.port };
        let tell = |said: &Said| {
            if let Some(device) = lock().devices.get_mut(&number).filter(|device| device.generation == generation) {
                (device.connected, device.said) = (true, said.clone());
                device.error.clear();
            }
        };
        loop {
            let result = match settings.kind {
                Kind::Atem => link::switcher(&settings.host, port, &orders, &tell),
                Kind::Videohub => link::router(&settings.host, port, &orders, &tell),
                Kind::Hyperdeck => link::deck(&settings.host, port, &orders, &tell),
            };
            let Err(error) = result else { return };
            {
                let mut state = lock();
                let Some(device) = state.devices.get_mut(&number).filter(|device| device.generation == generation) else { return };
                if device.error != error {
                    wbs_log::warn("blackmagic", &format!("{}: {error}", settings.name));
                }
                (device.connected, device.error, device.said) = (false, error, Said::Nothing);
            }
            std::thread::sleep(Duration::from_secs(2));
            // orders given while there is no connection are dropped, not kept for later
            while orders.try_recv().is_ok() {}
            if lock().devices.get(&number).is_none_or(|device| device.generation != generation) {
                return;
            }
        }
    });
}

/// Turns a control of a body into the device's order.
fn order_of(device: &Device, body: &Map<String, Value>) -> Result<Option<Order>, String> {
    let mix_effect = whole(body, "mix_effect", 1, 8)?.unwrap_or(1) as u8 - 1;
    let pressed = |key: &str| body.get(key).is_some_and(|value| *value == Value::Bool(true) || value.as_f64() == Some(1.0));
    let kind = device.settings.kind;
    let only = |wanted: Kind| if kind == wanted { Ok(()) } else { Err(format!("this device is a {}", kind.name())) };
    for (key, preview) in [("program", false), ("preview", true)] {
        if let Some(source) = whole(body, key, 0, 65535)? {
            only(Kind::Atem)?;
            return Ok(Some(Order::Blocks(atem::select(mix_effect, source as u16, preview))));
        }
    }
    if body.contains_key("cut") || body.contains_key("auto") {
        only(Kind::Atem)?;
        return Ok(if pressed("cut") { Some(Order::Blocks(atem::cut(mix_effect))) } else if pressed("auto") { Some(Order::Blocks(atem::automatic(mix_effect))) } else { None });
    }
    if let Some(output) = whole(body, "output", 1, videohub::PLACES as u64)? {
        only(Kind::Videohub)?;
        let input = whole(body, "input", 1, videohub::PLACES as u64)?.ok_or("give input")?;
        return Ok(Some(Order::Text(videohub::route(output as usize - 1, input as usize - 1))));
    }
    if let Some(key) = body.get("transport") {
        only(Kind::Hyperdeck)?;
        let key = key.as_str().unwrap_or("");
        // "preview" and the recorder's other states are not keys: nothing to send
        return Ok(hyperdeck::transport(key).or((key == "stopped").then_some("stop\n")).map(|command| Order::Text(command.to_string())));
    }
    if let Some(clip) = whole(body, "clip", 1, 100_000)? {
        only(Kind::Hyperdeck)?;
        return Ok(Some(Order::Text(hyperdeck::go_to(clip as u32))));
    }
    Err("give a setting, remove, cut, auto, program, preview, output, transport or clip".into())
}

/// POST /api/blackmagic.
pub fn post(body: &Map<String, Value>) -> Result<Value, String> {
    {
        let mut state = lock();
        let before = saved(&state);
        let (number, settings) = configure(&state, body)?;
        if body.get("remove") == Some(&Value::Bool(true)) {
            state.devices.remove(&number);
        } else if let Some(settings) = settings {
            let changed = state.devices.get(&number).is_none_or(|device| device.settings != settings);
            let device = state.devices.entry(number).or_insert_with(|| Device { settings: settings.clone(), orders: None, generation: 0, connected: false, error: String::new(), said: Said::Nothing });
            device.settings = settings;
            if changed {
                open(&mut state, number);
            }
        } else {
            let device = state.devices.get(&number).ok_or_else(|| format!("no device {number}"))?;
            if let Some(order) = order_of(device, body)? {
                if !device.connected {
                    return Err(format!("{} is not connected", device.settings.name));
                }
                device.orders.as_ref().ok_or("not connected")?.send(order).map_err(|_| "the connection ended")?;
            }
        }
        let after = saved(&state);
        if after != before {
            let _ = std::fs::write(path(), after.to_string());
        }
    }
    Ok(status())
}

fn said_json(said: &Said) -> (&'static str, Value) {
    match said {
        Said::Nothing => ("nothing", Value::Null),
        Said::Switcher(switcher) => ("switcher", json!({
            "product": switcher.product,
            "inputs": switcher.inputs.iter().map(|(source, (name, short))| {
                let (program, preview) = switcher.tally.get(source).copied().unwrap_or_default();
                json!({"source": source, "name": name, "short": short, "program": program, "preview": preview})
            }).collect::<Vec<_>>(),
            "buses": switcher.buses.iter().map(|(mix_effect, (program, preview))| json!({"mix_effect": mix_effect + 1, "program": program, "preview": preview, "in_transition": switcher.in_transition.contains(mix_effect)})).collect::<Vec<_>>(),
        })),
        Said::Router(router) => ("router", json!({
            "model": router.model,
            "inputs": (0..router.input_count).map(|input| router.input_labels.get(&input).cloned().unwrap_or_default()).collect::<Vec<_>>(),
            "outputs": (0..router.output_count).map(|output| json!({"label": router.output_labels.get(&output).cloned().unwrap_or_default(), "input": router.routes.get(&output).map_or(0, |input| input + 1), "locked": router.locks.get(&output).is_some_and(|lock| lock == "L")})).collect::<Vec<_>>(),
        })),
        Said::Deck(deck) => ("deck", json!({"model": deck.model, "status": deck.status, "slot": deck.slot, "clip": deck.clip, "timecode": deck.timecode, "refusal": deck.refusal})),
    }
}

/// GET /api/blackmagic.
pub fn status() -> Value {
    let state = lock();
    let devices: Vec<Value> = state.devices.iter().map(|(number, device)| {
        let settings = &device.settings;
        let mut entry = json!({"number": number, "kind": settings.kind.name(), "name": settings.name, "host": settings.host, "port": if settings.port == 0 { settings.kind.port() } else { settings.port },
            "on": settings.on, "tally": settings.tally, "connected": device.connected, "error": device.error});
        let (key, value) = said_json(&device.said);
        if !value.is_null() {
            entry[key] = value;
        }
        entry
    }).collect();
    let found: Vec<Value> = discovery::found().values().map(|found| json!({"name": found.name, "host": found.host, "kind": found.kind, "port": Kind::of(found.kind).map_or(0, Kind::port)})).collect();
    json!({"devices": devices, "found": found})
}

/// The tallies and parameters of what a device says now: (tally path, label, value) and the parameters.
fn published(number: usize, device: &Device) -> (Vec<(String, String, Value)>, Vec<Parameter>) {
    let settings = &device.settings;
    let name = &settings.name;
    let mut tallies = vec![(format!("blackmagic/{number}/connected"), format!("{name} · CONNECTED"), json!(device.connected))];
    let mut parameters = vec![Parameter::boolean(MODULE, format!("blackmagic/{number}/connected"), format!("{name} · CONNECTED")).read(ROUTE, format!("/by_number/{number}/connected"))];
    let pointer = |rest: &str| format!("/by_number/{number}/{rest}");
    let body = |rest: &str| format!(r#"{{"device": {number}, {rest}}}"#);
    match &device.said {
        Said::Nothing => {}
        Said::Switcher(switcher) => {
            for &mix_effect in switcher.buses.keys() {
                let place = mix_effect + 1;
                for (bus, words) in [("program", "PROGRAMME"), ("preview", "PREVIEW")] {
                    let path = format!("blackmagic/{number}/me/{place}/{bus}");
                    let label = format!("{name} · ME {place} {words}");
                    let source = if bus == "program" { switcher.buses[&mix_effect].0 } else { switcher.buses[&mix_effect].1 };
                    tallies.push((path.clone(), label.clone(), json!(source)));
                    parameters.push(Parameter::number(MODULE, path, label, 0.0, 65535.0, "", 1.0).read(ROUTE, pointer(&format!("switcher/buses/{mix_effect}/{bus}"))).write(ROUTE, body(&format!(r#""mix_effect": {place}, "{bus}": $v"#))).on_air());
                }
                for (key, words) in [("cut", "CUT"), ("auto", "AUTO")] {
                    parameters.push(Parameter::boolean(MODULE, format!("blackmagic/{number}/me/{place}/{key}"), format!("{name} · ME {place} {words}")).write(ROUTE, body(&format!(r#""mix_effect": {place}, "{key}": $v"#))).on_air());
                }
            }
            for (&source, (long, _)) in switcher.inputs.iter().take(PARAMETER_PLACES) {
                let (program, preview) = switcher.tally.get(&source).copied().unwrap_or_default();
                for (field, value) in [("program", json!(program)), ("preview", json!(preview)), ("name", json!(long))] {
                    tallies.push((format!("blackmagic/{number}/input/{source}/{field}"), format!("{name} · {long} · {}", field.to_uppercase()), value.clone()));
                    if settings.tally && source > 0 {
                        tallies.push((format!("tally/external/src/{source}/{field}"), format!("EXTERNAL SOURCE {source} · {}", field.to_uppercase()), value));
                    }
                }
            }
        }
        Said::Router(router) => {
            for output in 0..router.output_count.min(PARAMETER_PLACES) {
                let place = output + 1;
                let path = format!("blackmagic/{number}/output/{place}/input");
                let label = format!("{name} · OUT {place} {} · INPUT", router.output_labels.get(&output).map_or("", String::as_str));
                tallies.push((path.clone(), label.clone(), json!(router.routes.get(&output).map_or(0, |input| input + 1))));
                parameters.push(Parameter::number(MODULE, path, label, 1.0, router.input_count.max(1) as f64, "", 1.0).read(ROUTE, pointer(&format!("router/outputs/{output}/input"))).write(ROUTE, body(&format!(r#""output": {place}, "input": $v"#))).on_air());
            }
        }
        Said::Deck(deck) => {
            let path = format!("blackmagic/{number}/transport");
            tallies.push((path.clone(), format!("{name} · TRANSPORT"), json!(deck.status)));
            parameters.push(Parameter::options(MODULE, path, format!("{name} · TRANSPORT"), &["preview", "stopped", "play", "record"]).read(ROUTE, pointer("deck/status")).write(ROUTE, body(r#""transport": $v"#)).on_air());
            parameters.push(Parameter::number(MODULE, format!("blackmagic/{number}/clip"), format!("{name} · CLIP"), 1.0, 100_000.0, "", 1.0).read(ROUTE, pointer("deck/clip")).write(ROUTE, body(r#""clip": $v"#)).on_air());
        }
    }
    (tallies, parameters)
}

/// The most tally paths of all devices together. Why: a tally stays in the store of the Tap, which all modules share, so a
/// device that gives other input numbers at each connection must not fill it.
const MOST_PATHS: usize = 8192;

/// Gives the tallies that differ from `written` (path → last value) and puts them into it: what the devices say
/// `now` (path → label, value), and a false or empty one for each path that they no longer say.
fn changes(written: &mut HashMap<String, Value>, now: HashMap<String, (String, Value)>) -> Vec<(String, String, Value)> {
    let mut changed = Vec::new();
    for (path, value) in written.iter_mut().filter(|(path, _)| !now.contains_key(*path)) {
        let cleared = match value {
            Value::Bool(_) => json!(false),
            Value::String(_) => json!(""),
            _ => json!(0),
        };
        if *value != cleared {
            changed.push((path.clone(), path.clone(), cleared.clone()));
            *value = cleared;
        }
    }
    for (path, (label, value)) in now {
        let known = written.get(&path);
        if known == Some(&value) || (known.is_none() && written.len() >= MOST_PATHS) {
            continue;
        }
        written.insert(path.clone(), value.clone());
        changed.push((path, label, value));
    }
    changed
}

/// One round: the changed tallies and new parameters. A tally whose device no longer says it goes false or empty.
pub(crate) fn tick() {
    // One round at a time, to the last tally set. Why: an older round that ends late would put an old value back.
    static ROUND: Mutex<()> = Mutex::new(());
    let _round = ROUND.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let (tallies, parameters) = {
        let mut state = lock();
        let mut now: HashMap<String, (String, Value)> = HashMap::new();
        let mut parameters = Vec::new();
        for (&number, device) in &state.devices {
            let (tallies, mut declared) = published(number, device);
            now.extend(tallies.into_iter().map(|(path, label, value)| (path, (label, value))));
            parameters.append(&mut declared);
        }
        (changes(&mut state.written, now), parameters)
    };
    // a path declared before stays as it is
    wbs_plugin::params::declare(parameters);
    for (path, label, value) in tallies {
        wbs_tally::set(&path, &label, "BLACKMAGIC", value, "tap");
    }
}

/// The reply of the API with the devices also by number. Why: an IS-12 parameter reads one device by a fixed pointer.
pub(crate) fn status_with_numbers() -> Value {
    let mut reply = status();
    let by_number: Map<String, Value> = reply["devices"].as_array().into_iter().flatten().map(|device| (device["number"].to_string(), device.clone())).collect();
    reply["by_number"] = Value::Object(by_number);
    reply
}

/// Starts the connections, the discovery and the publishing.
pub(crate) fn start() {
    {
        let mut state = lock();
        let numbers: Vec<usize> = state.devices.keys().copied().collect();
        for number in numbers {
            open(&mut state, number);
        }
    }
    discovery::browse();
    wbs_plugin::spawn_named("blackmagic-tally", || loop {
        tick();
        let idle = lock().devices.is_empty();
        std::thread::sleep(Duration::from_millis(if idle { 500 } else { 40 }));
    });
}

#[cfg(test)]
mod tests;
