// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! LIGHTING: the studio rig by scene and cue (the MXL (Media eXchange Layer) VIDEO set, XTM.WBSps.ca issue 206), sent as sACN (ANSI (American National Standards Institute) E1.31)
//! or as Art-Net (artnet.rs).
//!
//! Why: XTM (Ward-Beck XTM console) issue 206: "The studio rig, by scene and cue". Two modules on the XTM's LIGHTING bucket drive this plugin:
//! - X780 LIGHT SCENES: the SCENE ring (the armed cue), CUE GO / BACK, the master fader.
//! - X781 LIGHT CHANNELS: KEY, FILL, BACK, SET faders for each floor.
//! - X782 sACN OUT: output on, protocol (sACN, SACN (Streaming Architecture for Control Networks), or Art-Net), universe,
//!   priority (sACN only), the destination (the output of both), and the network interface of the sACN multicast
//!   packets (by name or IPv4 (Internet Protocol version 4) address; "" = the system picks).
//!
//! The patch (one universe for each floor):
//! - floor n (0, 1 …) is universe `universe + n`;
//! - zone k (KEY 0, FILL 1, BACK 2, SET 3) has 24 fixtures; fixture n (0 … 23) starts at
//!   `address + (k × 24 + n) × footprint`, so a floor takes 96 channels (192 slots with DIM+CCT);
//! - a fixture's intensity is its zone's fader × its own fader × the master; a bump of the zone or of the fixture
//!   gives full × the master while it is held;
//! - footprint DIM: 1 slot (intensity); DIM+CCT: 2 slots (intensity, then colour temperature 3200 K = 0 … 5600 K = 255).
//!
//! OFF until someone turns it on; then 44 hertz with keep-alive (wbs-sacn).
//!
//! API (Application Programming Interface):
//! - GET  /api/lighting  `{enabled, protocol, universe, address, footprint, priority, destination, interface, interfaces, name, cid, running, sent, error,
//!   patch: [{floor, universe, channels: [{name, address}]}], floors, scenes, live, armed, armed_name, live_name,
//!   fade_s, master, fading}`
//! - POST /api/lighting  settings `{enabled?, protocol?, universe?, address?, footprint?, priority?, destination?, name?, fade_s?,
//!   master?, floors?: [names]} | {floor, channel, level} | {floor, channel, cct} | {floor, channel, fixture, level} | {floor, channel, fixture?, bump} | {go: true} | {back: true} | {armed: i |
//!   name} | {goto: i | name} | {store: i, scene_name?, floor?}`

pub mod artnet;
mod desk;
mod plugin;

pub use desk::{Desk, Scene, BUMP_SECONDS, CHANNELS, FIXTURES};
pub use plugin::plug;

use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// The slots of one channel.
pub const FOOTPRINTS: [&str; 2] = ["DIM", "DIM+CCT"];

/// The protocols of the output.
pub const PROTOCOLS: [&str; 2] = ["SACN", "ART-NET"];

/// Gives the node that Art-Net sends to: the destination, when it is one IPv4 address.
fn art_net_node(destination: &str) -> Result<std::net::Ipv4Addr, String> {
    destination.parse().map_err(|_| "ART-NET: set the node's IPv4 address as the DESTINATION".to_string())
}

/// The output settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Out {
    pub enabled: bool,
    /// Art-Net in place of sACN
    pub art_net: bool,
    pub universe: u16,
    pub address: usize,
    /// 1 (DIM) or 2 (DIM+CCT)
    pub footprint: usize,
    pub priority: u8,
    pub destination: String,
    /// the network interface of the sACN multicast packets, by name or IPv4 address; "" = the system picks
    pub interface: String,
    pub name: String,
    pub cid: String,
}

impl Default for Out {
    fn default() -> Self {
        Out { enabled: false, art_net: false, universe: 101, address: 1, footprint: 2, priority: wbs_sacn::PRIORITY_DEFAULT, destination: String::new(), interface: String::new(), name: "WBS LIGHTING".into(), cid: String::new() }
    }
}

/// The plugin's state: the desk and the output.
struct State {
    desk: Desk,
    out: Out,
}

/// The seconds since the start of the plugin: the desk's clock.
fn now_seconds() -> f64 {
    static T0: OnceLock<Instant> = OnceLock::new();
    T0.get_or_init(Instant::now).elapsed().as_secs_f64()
}

fn state() -> MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(if cfg!(test) { State { desk: Desk::default(), out: Out::default() } } else { load() }))
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

static SENT: AtomicU64 = AtomicU64::new(0);
/// The packets a second over the last second.
static RATE: AtomicU64 = AtomicU64::new(0);
/// What it does, in one line: the catalogue (/api/plugins), the start-up check and GET say it.
pub const DOES: &str = "LIGHTING: the studio rig by scene and cue (KEY, FILL, BACK, SET a floor), sent as ANSI E1.31 sACN (UDP 5568) or Art-Net (UDP 6454)";
static RUNNING: AtomicBool = AtomicBool::new(false);
static STARTED: AtomicBool = AtomicBool::new(false);
fn last_error() -> MutexGuard<'static, String> {
    static LAST_ERROR: OnceLock<Mutex<String>> = OnceLock::new();
    LAST_ERROR.get_or_init(Default::default).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Gives the first DMX (Digital Multiplex lighting control) slot of a fixture of a zone, counted from 1.
fn fixture_address(output: &Out, zone: usize, fixture: usize) -> usize {
    output.address + (zone * FIXTURES + fixture) * output.footprint
}

/// Gives the patch rows.
fn patch_json(desk: &Desk, output: &Out) -> Value {
    json!(desk.floors.iter().enumerate().map(|(number, floor)| json!({
        "floor": floor.name, "universe": output.universe as usize + number,
        "channels": CHANNELS.iter().enumerate().map(|(index, channel)| {
            let addresses: Vec<usize> = (0..FIXTURES).map(|fixture| fixture_address(output, index, fixture)).collect();
            json!({"name": channel, "address": addresses[0], "addresses": addresses})
        }).collect::<Vec<_>>(),
    })).collect::<Vec<_>>())
}

/// Gives GET /api/lighting.
pub fn get() -> Value {
    let mut state_guard = state();
    let time = now_seconds();
    let output = state_guard.out.clone();
    let mut answer = state_guard.desk.json(time);
    let patch = patch_json(&state_guard.desk, &output);
    if let Some(map) = answer.as_object_mut() {
        for (key, value) in [
            ("enabled", json!(output.enabled)), ("protocol", json!(PROTOCOLS[usize::from(output.art_net)])), ("protocols", json!(PROTOCOLS)), ("universe", json!(output.universe)), ("address", json!(output.address)),
            ("footprint", json!(FOOTPRINTS[output.footprint - 1])), ("priority", json!(output.priority)), ("dest", json!(output.destination)),
            ("interface", json!(output.interface)),
            ("interfaces", json!(wbs_sys::version_4_interfaces().into_iter().map(|(name, address)| json!({"name": name, "address": address.to_string()})).collect::<Vec<_>>())),
            ("name", json!(output.name)), ("cid", json!(output.cid)), ("running", json!(RUNNING.load(Ordering::Relaxed))),
            ("sent", json!(SENT.load(Ordering::Relaxed))), ("packets_per_s", json!(RATE.load(Ordering::Relaxed))), ("does", json!(DOES)), ("refused", json!(wbs_common::profile::refuse_transmit())), ("error", json!(*last_error())), ("patch", patch),
            ("footprints", json!(FOOTPRINTS)),
        ] {
            map.insert(key.into(), value);
        }
    }
    answer
}

/// Finds a scene by index or name.
fn scene_of(desk: &Desk, value: &Value) -> Result<usize, String> {
    if let Some(index) = value.as_u64() {
        return ((index as usize) < desk.scenes.len()).then_some(index as usize).ok_or_else(|| format!("no scene {index}"));
    }
    let name = value.as_str().ok_or("a scene: its number or its name")?;
    desk.scenes.iter().position(|scene| scene.name.eq_ignore_ascii_case(name)).ok_or_else(|| format!("no scene {name}"))
}

/// Applies POST /api/lighting. A body is checked whole before anything changes; then it is saved.
pub fn post(fields: &Map<String, Value>) -> Result<Value, String> {
    let time = now_seconds();
    {
        let mut state_guard = state();
        let mut desk = state_guard.desk.clone();
        let mut output = state_guard.out.clone();
        let number_of = |key: &str, low: f64, high: f64| -> Result<Option<f64>, String> {
            match fields.get(key) {
                None => Ok(None),
                Some(value) => value.as_f64().filter(|number| (low..=high).contains(number)).map(Some).ok_or_else(|| format!("{key}: a number {low} … {high}")),
            }
        };
        if let Some(value) = fields.get("enabled") {
            output.enabled = value.as_bool().ok_or("enabled: true or false")?;
        }
        if let Some(value) = fields.get("protocol") {
            let protocol_index = value.as_str().and_then(|text| PROTOCOLS.iter().position(|protocol| protocol.eq_ignore_ascii_case(text))).ok_or("protocol: SACN or ART-NET")?;
            output.art_net = protocol_index == 1;
        }
        if let Some(number) = number_of("universe", 1.0, wbs_sacn::UNIVERSE_MAXIMUM as f64)? {
            output.universe = number as u16;
        }
        if let Some(number) = number_of("address", 1.0, 512.0)? {
            output.address = number as usize;
        }
        if let Some(value) = fields.get("footprint") {
            let footprint_index = value.as_str().and_then(|text| FOOTPRINTS.iter().position(|footprint| footprint.eq_ignore_ascii_case(text))).ok_or("footprint: DIM or DIM+CCT")?;
            output.footprint = footprint_index + 1;
        }
        if let Some(number) = number_of("priority", 0.0, wbs_sacn::PRIORITY_MAXIMUM as f64)? {
            output.priority = number as u8;
        }
        if let Some(value) = fields.get("dest") {
            let scene = value.as_str().ok_or("dest: text")?;
            wbs_sacn::Destination::parse(scene)?;
            output.destination = if scene.trim().eq_ignore_ascii_case("multicast") { String::new() } else { scene.trim().into() };
        }
        if let Some(value) = fields.get("interface") {
            let text = value.as_str().ok_or("interface: text")?;
            wbs_sys::find_interface(text, &wbs_sys::version_4_interfaces())?;
            output.interface = wbs_sys::interface_setting(text);
        }
        if let Some(value) = fields.get("name") {
            output.name = value.as_str().ok_or("name: text")?.chars().take(63).collect();
        }
        if let Some(number) = number_of("fade_s", 0.0, 60.0)? {
            desk.fade_seconds = number;
        }
        if let Some(number) = number_of("master", 0.0, 1.0)? {
            desk.master = number;
        }
        if let Some(value) = fields.get("floors") {
            let names: Vec<&str> = value.as_array().ok_or("floors: a list of names")?.iter().filter_map(|name| name.as_str()).collect();
            if names.is_empty() || names.len() > desk::MAXIMUM_FLOORS {
                return Err(format!("floors: 1 … {} names", desk::MAXIMUM_FLOORS));
            }
            let mut fresh = Desk::new(&names);
            for (index, floor) in fresh.floors.iter_mut().enumerate() {
                if let Some(old) = desk.floors.get(index) {
                    floor.channels = old.channels.clone();
                }
            }
            desk.floors = fresh.floors;
        }
        if fields.contains_key("ch") {
            let floor_index = fields.get("floor").and_then(|value| value.as_u64()).ok_or("floor: its number, from 0")? as usize;
            let channel_index = fields.get("ch").and_then(|value| value.as_u64()).ok_or("ch: 0 KEY, 1 FILL, 2 BACK, 3 SET")? as usize;
            if let Some(number) = number_of("level", 0.0, 1.0)? {
                match fields.get("fixture") {
                    Some(value) => desk.set_fixture(floor_index, channel_index, value.as_u64().ok_or("fixture: 0 … 23")? as usize, number)?,
                    None => desk.set(floor_index, channel_index, number)?,
                }
            }
            if let Some(value) = fields.get("bump") {
                let fixture = fields.get("fixture").and_then(|number| number.as_u64()).map(|number| number as usize);
                desk.bump(floor_index, channel_index, fixture, value.as_bool().ok_or("bump: true or false")?, time)?;
            }
            if let Some(number) = number_of("cct", 0.0, 1.0)? {
                let channel = desk.floors.get_mut(floor_index).and_then(|floor| floor.channels.get_mut(channel_index)).ok_or("no such floor or channel")?;
                channel.colour_temperature = number;
            }
        }
        if let Some(value) = fields.get("armed") {
            desk.armed = scene_of(&desk, value)?;
        }
        if let Some(value) = fields.get("goto") {
            let index = scene_of(&desk, value)?;
            desk.goto(index, time);
        }
        if fields.get("go") == Some(&Value::Bool(true)) {
            desk.go(time);
        }
        if fields.get("back") == Some(&Value::Bool(true)) {
            desk.back(time);
        }
        if let Some(value) = fields.get("store") {
            let index = value.as_u64().ok_or("store: a scene number (past the end: a new scene)")? as usize;
            let floor = fields.get("floor").and_then(|value| value.as_u64()).unwrap_or(0) as usize;
            let name = fields.get("scene_name").and_then(|value| value.as_str());
            desk.store(floor, index, name, time)?;
        }
        state_guard.desk = desk;
        state_guard.out = output;
        if !cfg!(test) {
            save(&mut state_guard, time);
        }
    }
    Ok(get())
}

/// The path of lighting.json, beside the Tap log.
fn path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("lighting.json")
}

/// Loads the desk and the output; makes the CID the first time.
fn load() -> State {
    let saved: Value = std::fs::read_to_string(path()).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or(Value::Null);
    let names: Vec<String> = saved["floors"].as_array().into_iter().flatten().filter_map(|floor| floor["name"].as_str().map(String::from)).collect();
    let name_references: Vec<&str> = names.iter().map(|name| name.as_str()).collect();
    let mut desk = if name_references.is_empty() { Desk::default() } else { Desk::new(&name_references) };
    for (floor, floor_value) in desk.floors.iter_mut().zip(saved["floors"].as_array().into_iter().flatten()) {
        for (channel, channel_value) in floor.channels.iter_mut().zip(floor_value["channels"].as_array().into_iter().flatten()) {
            channel.level = channel_value["level"].as_f64().unwrap_or(channel.level).clamp(0.0, 1.0);
            channel.colour_temperature = channel_value["cct"].as_f64().unwrap_or(channel.colour_temperature).clamp(0.0, 1.0);
            for (fixture, saved_level) in channel.fixtures.iter_mut().zip(channel_value["fixtures"].as_array().into_iter().flatten()) {
                *fixture = saved_level.as_f64().unwrap_or(1.0).clamp(0.0, 1.0);
            }
        }
    }
    let scenes: Vec<Scene> = saved["scenes"].as_array().into_iter().flatten().filter_map(|scene| {
        let levels: Vec<f64> = scene["levels"].as_array()?.iter().filter_map(|value| value.as_f64()).collect();
        (levels.len() == 4).then(|| Scene { name: scene["name"].as_str().unwrap_or("SCENE").into(), levels: [levels[0], levels[1], levels[2], levels[3]] })
    }).collect();
    if !scenes.is_empty() {
        desk.scenes = scenes;
    }
    desk.armed = (saved["armed"].as_u64().unwrap_or(1) as usize).min(desk.scenes.len() - 1);
    desk.live = saved["live"].as_u64().map(|live| live as usize).filter(|live_index| *live_index < desk.scenes.len());
    desk.fade_seconds = saved["fade_s"].as_f64().unwrap_or(3.0).clamp(0.0, 60.0);
    desk.master = saved["master"].as_f64().unwrap_or(1.0).clamp(0.0, 1.0);
    let output = &saved["out"];
    let mut out = Out {
        enabled: output["enabled"].as_bool().unwrap_or(false),
        art_net: output["protocol"].as_str() == Some(PROTOCOLS[1]),
        universe: output["universe"].as_u64().filter(|universe| wbs_sacn::valid_universe(*universe as u16) && *universe <= 63999).unwrap_or(101) as u16,
        address: output["address"].as_u64().unwrap_or(1).clamp(1, 512) as usize,
        footprint: output["footprint"].as_u64().unwrap_or(2).clamp(1, 2) as usize,
        priority: output["priority"].as_u64().unwrap_or(100).min(200) as u8,
        // kept even when it cannot be used: the send thread then says why and sends nothing
        destination: output["dest"].as_str().unwrap_or("").into(),
        // kept in the same way when the interface is away
        interface: wbs_sys::interface_setting(output["interface"].as_str().unwrap_or("")),
        name: output["name"].as_str().unwrap_or("WBS LIGHTING").into(),
        cid: output["cid"].as_str().filter(|text| wbs_sacn::Cid::parse(text).is_some()).unwrap_or("").into(),
    };
    let mut scene = State { desk, out: Out::default() };
    if out.cid.is_empty() {
        out.cid = wbs_sacn::Cid::random().to_string();
        scene.out = out;
        save(&mut scene, 0.0);
    } else {
        scene.out = out;
    }
    scene
}

/// Saves the desk and the output (a write error is ignored).
fn save(state: &mut State, time: f64) {
    let mut value = state.desk.json(time);
    let output = &state.out;
    value["out"] = json!({"enabled": output.enabled, "protocol": PROTOCOLS[usize::from(output.art_net)], "universe": output.universe, "address": output.address, "footprint": output.footprint, "priority": output.priority, "dest": output.destination, "interface": output.interface, "name": output.name, "cid": output.cid});
    let _ = std::fs::write(path(), value.to_string());
}

/// Gives the DMX (Digital Multiplex lighting control) of each floor's universe at time `time`.
pub fn frames(desk: &mut Desk, output: &Out, time: f64) -> Vec<(u16, [u8; 512])> {
    let outputs = desk.outputs(time);
    let master = desk.master;
    outputs.iter()
        .enumerate()
        .filter_map(|(floor_index, levels)| {
            let universe = output.universe as usize + floor_index;
            if universe > wbs_sacn::UNIVERSE_MAXIMUM as usize {
                return None;
            }
            let mut dmx = [0u8; 512];
            for (index, level) in levels.iter().enumerate() {
                let channel = &desk.floors[floor_index].channels[index];
                for (fixture, own_level) in channel.fixtures.iter().enumerate() {
                    let at = fixture_address(output, index, fixture) - 1;
                    if at + output.footprint > 512 {
                        break;
                    }
                    let bumped = channel.bumped_until > time || channel.fixtures_bumped_until[fixture] > time;
                    dmx[at] = desk::dmx(if bumped { master } else { *level * own_level });
                    if output.footprint == 2 {
                        dmx[at + 1] = desk::dmx(channel.colour_temperature);
                    }
                }
            }
            Some((universe as u16, dmx))
        })
        .collect()
}

/// Starts the send thread (idle while SACN is off). A second call does nothing.
pub fn start() {
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    // held until the streams are terminated: the exit waits (Ward-Beck-Audio-Tap#120)
    let hold = wbs_common::exit_hold::hold_exit();
    wbs_plugin::spawn_named("lighting-sacn", move || {
        let mut sender: Option<wbs_sacn::Sender> = None;
        let mut art_net_sender: Option<artnet::Sender> = None;
        // the packets of the senders that are gone
        let mut sent_before = 0u64;
        let mut previous_universes: Vec<u16> = Vec::new();
        let mut chosen_interface = wbs_sys::ChosenInterface::default();
        let (mut rate_at, mut rate_from) = (Instant::now(), 0u64);
        // the universes this source sends, so that the meters' output keeps off them (Ward-Beck-Audio-Tap#85)
        let mut claim = wbs_sacn::Claim::new(wbs_log::log_path().parent().unwrap_or(std::path::Path::new("")), "lighting");
        while !wbs_common::is_shutting_down() {
            let time = now_seconds();
            let (output, frames) = {
                let mut scene = state();
                let output = scene.out.clone();
                let frames_now = if output.enabled { frames(&mut scene.desk, &output, time) } else { Vec::new() };
                (output, frames_now)
            };
            let refused = wbs_common::profile::refuse_transmit();
            match (&refused, output.enabled) {
                (Some(r), true) => *last_error() = format!("refused: {r}"),
                (_, false) => last_error().clear(),
                _ => {}
            }
            let off = !output.enabled || refused.is_some();
            if off || output.art_net {
                if let Some(mut number) = sender.take() {
                    number.terminate_all();
                    sent_before += number.sent;
                    previous_universes.clear();
                    wbs_log::information("lighting", "SACN off: the streams are terminated");
                }
            }
            if off || output.art_net {
                claim.release();
            }
            if off || !output.art_net {
                sent_before += art_net_sender.take().map_or(0, |number| number.sent);
            }
            if off {
                RUNNING.store(false, Ordering::Relaxed);
                RATE.store(0, Ordering::Relaxed);
                previous_universes.clear();
                std::thread::sleep(Duration::from_millis(250));
                continue;
            }
            let now = Instant::now();
            let mut error_text = String::new();
            let sent_now = if output.art_net {
                let node = match art_net_node(&output.destination) {
                    Ok(node) => node,
                    Err(error) => {
                        *last_error() = error;
                        RUNNING.store(false, Ordering::Relaxed);
                        RATE.store(0, Ordering::Relaxed);
                        std::thread::sleep(Duration::from_millis(250));
                        continue;
                    }
                };
                if art_net_sender.is_none() {
                    match artnet::Sender::new(node) {
                        Ok(number) => art_net_sender = Some(number),
                        Err(error) => {
                            *last_error() = format!("socket: {error}");
                            std::thread::sleep(Duration::from_secs(1));
                            continue;
                        }
                    }
                }
                let sender_now = art_net_sender.as_mut().expect("made");
                sender_now.set_node(node);
                for (universe, frame) in &frames {
                    if let Err(error) = sender_now.offer(*universe, frame, now) {
                        error_text = format!("universe {universe}: {error}");
                    }
                }
                sender_now.sent
            } else {
                // a saved destination or interface that cannot be used sends nothing and says why: it never becomes
                // multicast, and multicast never goes out on another interface
                let wanted = wbs_sacn::Destination::parse(&output.destination).and_then(|destination| {
                    let interface = match destination {
                        wbs_sacn::Destination::Multicast => chosen_interface.address(&output.interface, now)?,
                        wbs_sacn::Destination::Unicast(_) => None,
                    };
                    Ok((destination, interface))
                });
                let (destination, interface) = match wanted {
                    Ok(wanted) => wanted,
                    Err(error) => {
                        if let Some(mut transmitter) = sender.take() {
                            transmitter.terminate_all();
                            sent_before += transmitter.sent;
                        }
                        previous_universes.clear();
                        *last_error() = error;
                        RUNNING.store(false, Ordering::Relaxed);
                        RATE.store(0, Ordering::Relaxed);
                        std::thread::sleep(Duration::from_millis(250));
                        continue;
                    }
                };
                if sender.is_none() {
                    let cid = wbs_sacn::Cid::parse(&output.cid).unwrap_or_else(wbs_sacn::Cid::random);
                    match wbs_sacn::Sender::new(cid, &output.name, destination) {
                        Ok(number) => sender = Some(number),
                        Err(error) => {
                            *last_error() = format!("socket: {error}");
                            std::thread::sleep(Duration::from_secs(1));
                            continue;
                        }
                    }
                }
                let sender_now = sender.as_mut().expect("made");
                sender_now.set_destination(destination);
                if let Err(error) = sender_now.set_interface(interface) {
                    // dropped, so that nothing leaves on another interface
                    sent_before += sender_now.sent;
                    sender = None;
                    previous_universes.clear();
                    *last_error() = format!("interface {}: {error}", output.interface);
                    RUNNING.store(false, Ordering::Relaxed);
                    RATE.store(0, Ordering::Relaxed);
                    std::thread::sleep(Duration::from_millis(250));
                    continue;
                }
                sender_now.set_priority(output.priority);
                sender_now.set_name(&output.name);
                let universes: Vec<u16> = frames.iter().map(|(universe, _)| *universe).collect();
                for universe in previous_universes.iter().filter(|universe_value| !universes.contains(universe_value)) {
                    let _ = sender_now.terminate(*universe);
                }
                // claimed before the first packet
                claim.hold(&universes, now);
                previous_universes = universes;
                for (universe, frame) in &frames {
                    if let Err(error) = sender_now.offer(*universe, frame, now) {
                        error_text = format!("universe {universe}: {error}");
                    }
                }
                if let Err(error) = sender_now.announce(now) {
                    error_text = format!("universe discovery: {error}");
                }
                sender_now.sent
            };
            let sent = sent_before + sent_now;
            SENT.store(sent, Ordering::Relaxed);
            if now.duration_since(rate_at) >= Duration::from_secs(1) {
                let seconds = now.duration_since(rate_at).as_secs_f64();
                RATE.store((sent.saturating_sub(rate_from) as f64 / seconds).round() as u64, Ordering::Relaxed);
                (rate_at, rate_from) = (now, sent);
            }
            RUNNING.store(true, Ordering::Relaxed);
            *last_error() = error_text;
            std::thread::sleep(wbs_sacn::MINIMUM_INTERVAL);
        }
        claim.release();
        if let Some(mut transmitter) = sender {
            transmitter.terminate_all();
            wbs_log::information("lighting", "the Tap stops: the streams are terminated");
        }
        drop(hold);
    });
}

/// Gives the plugin's devices: the desk (its floors' universes).
pub fn devices() -> Vec<wbs_plugin::Device> {
    let scene = state();
    vec![wbs_plugin::Device {
        id: "lighting".into(),
        label: if scene.out.art_net { "LIGHTING · Art-Net" } else { "LIGHTING · sACN" }.into(),
        kind: if scene.out.art_net { "artnet-source" } else { "sacn-source" }.into(),
        on: scene.out.enabled && RUNNING.load(Ordering::Relaxed),
        endpoints: vec!["/api/lighting".into()],
        extra: json!({"does": DOES, "enabled": scene.out.enabled, "packets_per_s": RATE.load(Ordering::Relaxed), "universes": (0..scene.desk.floors.len()).map(|name| scene.out.universe as usize + name).collect::<Vec<_>>(), "floors": scene.desk.floors.iter().map(|floor| floor.name.clone()).collect::<Vec<_>>()}),
        ..Default::default()
    }]
}

/// Gives the start-up check line: what it does and its state.
pub fn check_line() -> String {
    let scene = state();
    if scene.out.enabled {
        format!("\u{2714} {DOES}: ON, universes {} \u{2026} {}.", scene.out.universe, scene.out.universe as usize + scene.desk.floors.len().max(1) - 1)
    } else {
        format!("\u{2714} {DOES}: OFF (LIGHTING bucket \u{25b8} X782 sACN OUT).")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// OFF by default; a bad field changes nothing; GO arms the next; a fader moves; the patch has a universe a floor.
    #[test]
    fn get_post_and_patch() {
        let value = get();
        assert_eq!(value["enabled"], false);
        assert_eq!(value["patch"][1]["universe"], 102);
        assert_eq!(value["patch"][0]["channels"][3]["address"], 145);
        assert_eq!(value["patch"][0]["channels"][0]["addresses"][23], 47);
        assert!(post(json!({"master": 0.5, "priority": 999}).as_object().unwrap()).is_err());
        assert_eq!(get()["master"], 1.0);
        let answer = post(json!({"armed": "WIDE"}).as_object().unwrap()).unwrap();
        assert_eq!(answer["armed_name"], "WIDE");
        let answer = post(json!({"go": true}).as_object().unwrap()).unwrap();
        assert_eq!((answer["live_name"].as_str(), answer["armed_name"].as_str()), (Some("WIDE"), Some("DRAMATIC")));
        let answer = post(json!({"floor": 1, "ch": 2, "level": 0.25}).as_object().unwrap()).unwrap();
        assert_eq!(answer["floors"][1]["channels"][2]["level"], 0.25);
        let answer = post(json!({"floor": 1, "ch": 2, "fixture": 5, "level": 0.5}).as_object().unwrap()).unwrap();
        assert_eq!((answer["floors"][1]["channels"][2]["fixtures"][5].as_f64(), answer["floors"][1]["channels"][2]["level"].as_f64()), (Some(0.5), Some(0.25)));
        assert!(post(json!({"floor": 1, "ch": 2, "fixture": 24, "level": 0.5}).as_object().unwrap()).is_err());
    }

    /// The DMX of a floor: intensity then colour temperature at each channel's address; a floor a universe.
    #[test]
    fn frames_of_the_floors() {
        let mut desk = Desk::default();
        let output = Out { universe: 7, address: 10, ..Out::default() };
        let universe_frames = frames(&mut desk, &output, 0.0);
        assert_eq!(universe_frames.iter().map(|(universe, _)| *universe).collect::<Vec<_>>(), [7, 8]);
        // the first fixture of each zone: 24 fixtures of 2 slots apart
        let firsts = |frame: &[u8; 512], footprint: usize| (0..4).flat_map(|zone| (0..footprint).map(move |slot| 9 + zone * FIXTURES * footprint + slot)).map(|at| frame[at]).collect::<Vec<_>>();
        assert_eq!(firsts(&universe_frames[0].1, 2), [217, 128, 115, 128, 179, 128, 153, 128]);
        assert_eq!(universe_frames[0].1[55..57], [217, 128], "the 24th KEY fixture");
        desk.set_fixture(0, 0, 0, 0.0).unwrap();
        let universe_frames = frames(&mut desk, &Out { footprint: 1, ..output }, 0.0);
        assert_eq!(firsts(&universe_frames[0].1, 1), [0, 115, 179, 153]);
    }

    /// A bump gives full while it is held, one fixture or a zone, and ends by itself.
    #[test]
    fn a_bump_is_full_and_ends() {
        let mut desk = Desk::default();
        let output = Out { footprint: 1, ..Out::default() };
        desk.bump(0, 1, Some(2), true, 10.0).unwrap();
        let first = |desk: &mut Desk, time: f64| frames(desk, &output, time)[0].1[24..28].to_vec();
        assert_eq!(first(&mut desk, 10.1), [115, 115, 255, 115]);
        assert_eq!(first(&mut desk, 10.0 + BUMP_SECONDS), [115, 115, 115, 115]);
        desk.bump(0, 1, None, true, 20.0).unwrap();
        assert_eq!(first(&mut desk, 20.1), [255, 255, 255, 255]);
        desk.bump(0, 1, None, false, 20.2).unwrap();
        assert_eq!(first(&mut desk, 20.3), [115, 115, 115, 115]);
    }

    /// The protocol is SACN unless ART-NET is chosen; another word changes nothing; Art-Net needs one IPv4 address.
    #[test]
    fn protocol_and_node() {
        assert!(post(json!({"protocol": "KNX"}).as_object().unwrap()).is_err());
        assert_eq!(post(json!({"protocol": "art-net"}).as_object().unwrap()).unwrap()["protocol"], "ART-NET");
        assert_eq!(post(json!({"protocol": "SACN"}).as_object().unwrap()).unwrap()["protocol"], "SACN");
        assert!(art_net_node("").is_err() && art_net_node("127.0.0.1").is_ok());
        assert!(post(json!({"dest": "fe80::1"}).as_object().unwrap()).unwrap_err().contains("IPv6 address cannot be used"));
        assert_eq!(get()["dest"], "");
        assert!(post(json!({"interface": "192.0.2.1"}).as_object().unwrap()).unwrap_err().contains("192.0.2.1"));
        assert_eq!(post(json!({"interface": "127.0.0.1"}).as_object().unwrap()).unwrap()["interface"], "127.0.0.1");
        assert_eq!(post(json!({"interface": ""}).as_object().unwrap()).unwrap()["interface"], "");
    }

    /// The whole path on the wire: the floors' universes arrive at a receiver on 127.0.0.1 (never the multicast group).
    #[test]
    fn frames_arrive_over_sacn() {
        let receiver = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        receiver.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
        let port = receiver.local_addr().unwrap().port();
        let mut sender = wbs_sacn::Sender::new(wbs_sacn::Cid::random(), "WBS LIGHTING", wbs_sacn::Destination::Unicast("127.0.0.1".parse().unwrap())).unwrap().with_port(port);
        let mut desk = Desk::default();
        for (universe, dmx) in frames(&mut desk, &Out::default(), 0.0) {
            sender.offer(universe, &dmx, Instant::now()).unwrap();
        }
        let mut buffer = [0u8; 700];
        let length = receiver.recv(&mut buffer).unwrap();
        let packet = wbs_sacn::parse(&buffer[..length]).unwrap();
        assert_eq!((packet.universe, packet.slots[0], packet.source_name.as_str()), (101, 217, "WBS LIGHTING"));
    }
}
