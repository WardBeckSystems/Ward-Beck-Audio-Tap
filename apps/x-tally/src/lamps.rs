// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! TALLY LAMPS (X749): lamp devices lit from the tally map over sACN (Streaming Architecture for Control Networks,
//! ANSI (American National Standards Institute) E1.31) and MQTT (Message Queuing Telemetry Transport), and their
//! health read back (XTM (Ward-Beck XTM console) issue WardBeckSystems/XTM.WBSps.ca#298).
//!
//! No firmware of our own (the owner's choice): the sACN channel map and the MQTT topics are told in
//! docs/TALLY-LAMPS.md, for any device or gateway (also a radio gateway) that follows them.
//!
//! What a lamp follows: a TALLY MASTER lamp ("lamp 3") or a TSL (Television Systems Limited tally protocol) display
//! ("display 0.5": its left and right lamps go to the device's two lights). `record_from`, an IS-07 tally, gives the
//! record state while the lamp is not on programme.
//!
//! A lamp can also follow a venue ("venue arena"): it is the ON AIR light of that venue (XTM issue 450). It reads the
//! tally `venue/<name>/state`, which the shows plugin makes from the shows of the venue. It is red for the whole time
//! that a show of the venue is ON AIR, amber in REHEARSE and never red then, and dark OFF AIR. Microphones, faders,
//! cameras and TEST ALL do not change it. `record_from` is ignored for it.
//!
//! API (Application Programming Interface):
//! ```text
//! GET  /api/tally/lamps {sacn: {on, universe, priority, destination, error}, mqtt: {on, host, port, username,
//!                        password_set, prefix, connected, error}, fail_safe, venue_fail_safe, stale_seconds, low_volts,
//!                        lamps: [{number, name, follow, brightness, universe, record_from, state, left, right,
//!                        identify, heard_seconds (-1: never), battery_volts, signal_decibel_milliwatts, firmware, address, stale,
//!                        low_battery, known}],
//!                        venues: [{name, state, lamps: [number], unproven: [number]}]}
//!                       each lamp also has `test`; `tested`: 32 booleans by lamp number; `walk`: {lamp, position,
//!                       count, seconds, running, not_received: [number]}
//!                       {test: lamp, on, holder?} (a held TEST, wbs_tally::holds) | {walk: {on, seconds?}} |
//! POST /api/tally/lamps {sacn: {…}} | {mqtt: {…, password?}} | {fail_safe: "off"|"programme"} |
//!                       {venue_fail_safe: "off"|"programme"} | {stale_seconds} |
//!                       {low_volts} | {lamp, name?, follow? ("": removed), brightness?, universe?, record_from?} |
//!                       {identify: lamp} | {health: lamp, battery_volts?, signal_decibel_milliwatts?, firmware?, address?}
//! ```

use crate::display::key_of;
use crate::mqtt;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::io::{Read as _, Write as _};
use std::net::{TcpStream, ToSocketAddrs};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use wbs_tsl::Colour;

/// The most lamp devices. Why: 32 × 8 channels fit one universe.
pub const DEVICES: usize = 32;
/// The sACN channels of one device.
pub const CHANNELS: usize = 8;
const IDENTIFY_TIME: Duration = Duration::from_secs(5);

#[derive(Clone, Debug, PartialEq)]
struct Sacn {
    on: bool,
    universe: u16,
    priority: u8,
    /// "multicast" or an IPv4 (Internet Protocol version 4) address
    destination: String,
    /// kept, so that a receiver sees the same source after a restart
    identifier: String,
}

#[derive(Clone, Debug, PartialEq)]
struct Broker {
    on: bool,
    host: String,
    port: u16,
    username: String,
    password: String,
    prefix: String,
}

#[derive(Clone, Debug, PartialEq)]
struct Device {
    name: String,
    follow: String,
    brightness: u8,
    /// 0: in the shared universe
    universe: u16,
    record_from: String,
}

#[derive(Clone, Default)]
struct Health {
    heard: Option<Instant>,
    battery_volts: Option<f64>,
    signal_decibel_milliwatts: Option<f64>,
    firmware: String,
    address: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum State {
    #[default]
    Off,
    Preview,
    Programme,
    Record,
    /// Only a venue lamp: the show of its venue is in REHEARSE.
    Rehearse,
}

impl State {
    fn name(self) -> &'static str {
        match self {
            State::Off => "off",
            State::Preview => "preview",
            State::Programme => "programme",
            State::Record => "record",
            State::Rehearse => "rehearse",
        }
    }

    /// The code in sACN channel 7.
    fn code(self) -> u8 {
        match self {
            State::Off => 0,
            State::Preview => 64,
            State::Programme => 128,
            State::Record => 192,
            State::Rehearse => 96,
        }
    }
}

/// What one lamp shows.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
struct Light {
    state: State,
    left: [u8; 3],
    right: [u8; 3],
}

struct Lamps {
    sacn: Sacn,
    broker: Broker,
    fail_safe: String,
    /// The fail state of the venue lamps, apart from the camera lamps: "programme" keeps an ON AIR light red when
    /// the Tap is lost during a show.
    venue_fail_safe: String,
    /// The venue lamps whose venue state was read at least once since the start.
    venue_known: HashMap<usize, bool>,
    /// The lamps under a held TEST, by their number as text (wbs_tally::holds, XTM issue 449). Never saved.
    tests: wbs_tally::holds::Holds,
    /// The lamps whose show or venue is in REHEARSE now: their TEST is amber, never red.
    rehearsal: HashMap<usize, bool>,
    /// WALK: the TEST of each lamp in turn.
    walk: crate::walk::Walk,
    stale_seconds: u64,
    low_volts: f64,
    devices: BTreeMap<usize, Device>,
    health: HashMap<usize, Health>,
    identify: HashMap<usize, Instant>,
    lights: HashMap<usize, Light>,
    sacn_error: String,
    connected: bool,
    mqtt_error: String,
    /// counts up when the broker's settings change: the session ends and starts again
    broker_generation: u64,
}

impl Lamps {
    fn new() -> Lamps {
        Lamps {
            sacn: Sacn { on: false, universe: 1, priority: 100, destination: "multicast".into(), identifier: wbs_sacn::Cid::random().to_string() },
            broker: Broker { on: false, host: String::new(), port: 1883, username: String::new(), password: String::new(), prefix: "wbs/tally".into() },
            fail_safe: "off".into(),
            venue_fail_safe: "programme".into(),
            venue_known: HashMap::new(),
            tests: wbs_tally::holds::Holds::default(),
            rehearsal: HashMap::new(),
            walk: crate::walk::Walk::default(),
            stale_seconds: 30,
            low_volts: 3.4,
            devices: BTreeMap::new(),
            health: HashMap::new(),
            identify: HashMap::new(),
            lights: HashMap::new(),
            sacn_error: String::new(),
            connected: false,
            mqtt_error: String::new(),
            broker_generation: 0,
        }
    }

    fn stale(&self, number: usize, now: Instant) -> bool {
        self.health.get(&number).and_then(|health| health.heard).is_some_and(|heard| now.saturating_duration_since(heard) > Duration::from_secs(self.stale_seconds))
    }

    fn low_battery(&self, number: usize) -> bool {
        self.health.get(&number).and_then(|health| health.battery_volts).is_some_and(|volts| volts < self.low_volts)
    }

    fn identifying(&self, number: usize, now: Instant) -> bool {
        self.identify.get(&number).is_some_and(|until| *until > now)
    }
}

/// The one state, from tally_lamps.json.
fn lock() -> MutexGuard<'static, Lamps> {
    static LAMPS: OnceLock<Mutex<Lamps>> = OnceLock::new();
    LAMPS.get_or_init(|| {
        let mut lamps = Lamps::new();
        if let Some(saved) = std::fs::read_to_string(path()).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()) {
            for body in saved.as_array().into_iter().flatten().filter_map(Value::as_object) {
                let _ = apply(&mut lamps, body, Instant::now());
            }
            if let Some(identifier) = saved[0]["identifier"].as_str() {
                lamps.sacn.identifier = identifier.to_string();
            }
        }
        Mutex::new(lamps)
    }).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("tally_lamps.json")
}

/// The settings as they are saved: POST bodies. The first also keeps the sACN source identifier.
fn saved(lamps: &Lamps) -> Value {
    let (sacn, broker) = (&lamps.sacn, &lamps.broker);
    let mut bodies = vec![
        json!({"sacn": {"on": sacn.on, "universe": sacn.universe, "priority": sacn.priority, "destination": sacn.destination}, "identifier": sacn.identifier}),
        json!({"mqtt": {"on": broker.on, "host": broker.host, "port": broker.port, "username": broker.username, "password": broker.password, "prefix": broker.prefix}}),
        json!({"fail_safe": lamps.fail_safe}),
        json!({"venue_fail_safe": lamps.venue_fail_safe}),
        json!({"stale_seconds": lamps.stale_seconds}),
        json!({"low_volts": lamps.low_volts}),
    ];
    bodies.extend(lamps.devices.iter().map(|(number, device)| json!({"lamp": number, "name": device.name, "follow": device.follow, "brightness": device.brightness, "universe": device.universe, "record_from": device.record_from})));
    Value::Array(bodies)
}

/// Writes the file, readable by this user alone: it holds the broker's password.
fn save(text: &str) {
    if wbs_common::guard::write_private(&path(), text).is_err() {
        wbs_log::warn("tally", "tally_lamps.json could not be written");
    }
}

fn whole(value: &Value, what: &str, minimum: u64, maximum: u64) -> Result<u64, String> {
    value.as_f64().map(f64::round).filter(|number| *number >= minimum as f64 && *number <= maximum as f64).map(|number| number as u64).ok_or_else(|| format!("{what} must be {minimum} … {maximum}"))
}

fn short_text(value: &Value, what: &str) -> Result<String, String> {
    value.as_str().filter(|text| text.len() <= 128 && !text.chars().any(char::is_control)).map(str::to_string).ok_or_else(|| format!("{what} must be text of at most 128 characters"))
}

/// Gives the venue that `follow` names ("venue arena"), if it names one: a word of small letters.
///
/// Why: the list of venues belongs to the shows plugin, and no plugin depends on another. A venue that the shows
/// plugin does not have gives no tally, so its lamp stays dark and says that it is not known.
fn venue_of(follow: &str) -> Option<&str> {
    follow.strip_prefix("venue ").filter(|name| !name.is_empty() && name.len() <= 40 && name.chars().all(|letter| letter.is_ascii_lowercase()))
}

/// Tells if `follow` names a TALLY MASTER lamp, a TSL display or a venue.
fn follows(follow: &str) -> bool {
    follow.strip_prefix("lamp ").is_some_and(|number| number.parse::<usize>().is_ok_and(|number| (1..=crate::LAMPS).contains(&number)))
        || follow.strip_prefix("display ").is_some_and(|key| key_of(key).is_some())
        || venue_of(follow).is_some()
}

/// Gives what a venue lamp shows from the state of its venue: red ON AIR, amber in REHEARSE, dark OFF AIR.
/// None: the word is not a state, so the lamp keeps its last light.
///
/// Why: REHEARSE has a state of its own here. A device that reads only the state must never show red in rehearsal.
fn venue_light(state: &str) -> Option<Light> {
    let both = |state: State, colour: Colour| Light { state, left: red_green_blue(colour), right: red_green_blue(colour) };
    match state {
        "on_air" => Some(both(State::Programme, Colour::Red)),
        "rehearse" => Some(both(State::Rehearse, Colour::Amber)),
        "off_air" => Some(Light::default()),
        _ => None,
    }
}

/// Makes, changes or removes one lamp device (an empty `follow` removes it).
///
/// Why a function of its own: `apply` only picks the part of the settings that a POST names.
fn apply_lamp(lamps: &mut Lamps, number: usize, body: &Map<String, Value>) -> Result<(), String> {
    let mut device = lamps.devices.get(&number).cloned().unwrap_or(Device { name: format!("LAMP {number}"), follow: String::new(), brightness: 100, universe: 0, record_from: String::new() });
    if let Some(name) = body.get("name") { device.name = short_text(name, "name")?; }
    if let Some(follow) = body.get("follow") { device.follow = short_text(follow, "follow")?; }
    if let Some(brightness) = body.get("brightness") { device.brightness = whole(brightness, "brightness", 0, 100)? as u8; }
    if let Some(universe) = body.get("universe") { device.universe = whole(universe, "universe", 0, u64::from(wbs_sacn::UNIVERSE_MAXIMUM))? as u16; }
    if let Some(record_from) = body.get("record_from") { device.record_from = short_text(record_from, "record_from")?; }
    if device.follow.is_empty() {
        lamps.devices.remove(&number);
        lamps.lights.remove(&number);
        lamps.health.remove(&number);
        lamps.venue_known.remove(&number);
    } else if follows(&device.follow) {
        // a lamp that follows something new starts dark and not known, not with the light of what it followed
        if lamps.devices.get(&number).is_some_and(|before| before.follow != device.follow) {
            lamps.lights.remove(&number);
            lamps.venue_known.remove(&number);
        }
        lamps.devices.insert(number, device);
    } else {
        return Err("follow is \"lamp 1\" … \"lamp 16\", \"display screen.index\" or \"venue name\"".into());
    }
    Ok(())
}

fn apply(lamps: &mut Lamps, body: &Map<String, Value>, now: Instant) -> Result<(), String> {
    if let Some(settings) = body.get("sacn").and_then(Value::as_object) {
        let mut sacn = lamps.sacn.clone();
        if let Some(on) = settings.get("on") { sacn.on = on.as_bool().ok_or("on is true or false")?; }
        if let Some(universe) = settings.get("universe") { sacn.universe = whole(universe, "universe", 1, u64::from(wbs_sacn::UNIVERSE_MAXIMUM))? as u16; }
        if let Some(priority) = settings.get("priority") { sacn.priority = whole(priority, "priority", 0, u64::from(wbs_sacn::PRIORITY_MAXIMUM))? as u8; }
        if let Some(destination) = settings.get("destination") {
            sacn.destination = short_text(destination, "destination")?;
            wbs_sacn::Destination::parse(&sacn.destination)?;
        }
        lamps.sacn = sacn;
    } else if let Some(settings) = body.get("mqtt").and_then(Value::as_object) {
        let mut broker = lamps.broker.clone();
        if let Some(on) = settings.get("on") { broker.on = on.as_bool().ok_or("on is true or false")?; }
        if let Some(host) = settings.get("host") { broker.host = short_text(host, "host")?; }
        if let Some(port) = settings.get("port") { broker.port = whole(port, "port", 1, 65535)? as u16; }
        if let Some(username) = settings.get("username") { broker.username = short_text(username, "username")?; }
        if let Some(password) = settings.get("password") { broker.password = short_text(password, "password")?; }
        if let Some(prefix) = settings.get("prefix") {
            broker.prefix = short_text(prefix, "prefix")?.trim_matches('/').to_string();
            if broker.prefix.is_empty() || broker.prefix.contains(['+', '#']) { return Err("prefix is a topic with no + or #".into()); }
        }
        if broker != lamps.broker {
            lamps.broker = broker;
            lamps.broker_generation += 1;
        }
    } else if let Some(fail_safe) = body.get("fail_safe") {
        lamps.fail_safe = fail_safe.as_str().filter(|state| ["off", "programme"].contains(state)).ok_or("fail_safe is off or programme")?.to_string();
    } else if let Some(fail_safe) = body.get("venue_fail_safe") {
        lamps.venue_fail_safe = fail_safe.as_str().filter(|state| ["off", "programme"].contains(state)).ok_or("venue_fail_safe is off or programme")?.to_string();
    } else if let Some(seconds) = body.get("stale_seconds") {
        lamps.stale_seconds = whole(seconds, "stale_seconds", 2, 3600)?;
    } else if let Some(volts) = body.get("low_volts") {
        lamps.low_volts = volts.as_f64().filter(|volts| (0.0..=60.0).contains(volts)).ok_or("low_volts is 0 … 60")?;
    } else if let Some(number) = body.get("lamp") {
        apply_lamp(lamps, whole(number, "lamp", 1, DEVICES as u64)? as usize, body)?;
    } else if let Some(number) = body.get("test") {
        let number = whole(number, "test", 1, DEVICES as u64)? as usize;
        apply_test(lamps, number, body, now)?;
    } else if let Some(walk) = body.get("walk").and_then(Value::as_object) {
        if walk.get("on").and_then(Value::as_bool).ok_or("walk: on is true or false")? {
            let seconds = walk.get("seconds").map_or(Ok(2), |seconds| whole(seconds, "seconds", crate::walk::SECONDS_MINIMUM, crate::walk::SECONDS_MAXIMUM))?;
            lamps.walk.start(lamps.devices.keys().copied().collect(), seconds, now);
        } else {
            lamps.walk.stop();
        }
    } else if let Some(number) = body.get("identify") {
        let number = whole(number, "identify", 1, DEVICES as u64)? as usize;
        lamps.identify.insert(number, now + IDENTIFY_TIME);
    } else if let Some(number) = body.get("health") {
        let number = whole(number, "health", 1, DEVICES as u64)? as usize;
        take_health(lamps, number, body, now)?;
    } else {
        return Err("give sacn, mqtt, fail_safe, venue_fail_safe, stale_seconds, low_volts, lamp, identify, test, walk or health".into());
    }
    Ok(())
}

/// Holds or releases the TEST of one lamp device: `{"test": 4, "on": true, "holder": "window-7c1f"}`.
///
/// Why: one press proves the lamp at the far end. The page repeats the hold each second; it ends by itself.
fn apply_test(lamps: &mut Lamps, number: usize, body: &Map<String, Value>, now: Instant) -> Result<(), String> {
    if !lamps.devices.contains_key(&number) {
        return Err(format!("no lamp {number}"));
    }
    let holder = body.get("holder").map_or(Ok(String::new()), |holder| short_text(holder, "holder"))?;
    if body.get("on").and_then(Value::as_bool).ok_or("on is true or false")? {
        lamps.tests.hold(&number.to_string(), &holder, now, wbs_tally::holds::lasts_for(&holder));
    } else {
        lamps.tests.release(&number.to_string(), &holder, now);
    }
    Ok(())
}

/// Tells if a TEST lies over lamp `number`: a held TEST, or the step of the WALK.
fn tested(lamps: &Lamps, number: usize) -> bool {
    lamps.tests.active(&number.to_string()) || lamps.walk.lamp() == Some(number)
}

/// Gives what lamp `number` shows: its real light, or under TEST `programme` in red (amber while its show or venue is
/// in REHEARSE, so that nothing red goes out in rehearsal).
///
/// Why: sACN, MQTT and GET send this. `lights` and the tally `tally/device/<n>/state` keep the real state, so the
/// real state is back at once when the test ends, also when it changed meanwhile.
fn shown_light(lamps: &Lamps, number: usize) -> Light {
    let light = lamps.lights.get(&number).copied().unwrap_or_default();
    if !tested(lamps, number) {
        return light;
    }
    let (state, colour) = if lamps.rehearsal.get(&number).copied().unwrap_or(false) { (State::Rehearse, Colour::Amber) } else { (State::Programme, Colour::Red) };
    Light { state, left: red_green_blue(colour), right: red_green_blue(colour) }
}

/// Takes a health report of a configured lamp.
fn take_health(lamps: &mut Lamps, number: usize, report: &Map<String, Value>, now: Instant) -> Result<(), String> {
    if !lamps.devices.contains_key(&number) {
        return Err(format!("no lamp {number}"));
    }
    let health = lamps.health.entry(number).or_default();
    health.heard = Some(now);
    let number_of = |key: &str| report.get(key).and_then(Value::as_f64);
    health.battery_volts = number_of("battery_volts").or(health.battery_volts);
    health.signal_decibel_milliwatts = number_of("signal_decibel_milliwatts").or(health.signal_decibel_milliwatts);
    for (key, kept) in [("firmware", &mut health.firmware), ("address", &mut health.address)] {
        if let Some(text) = report.get(key).and_then(|value| short_text(value, key).ok()) {
            *kept = text;
        }
    }
    Ok(())
}

fn red_green_blue(colour: Colour) -> [u8; 3] {
    match colour {
        Colour::Off => [0, 0, 0],
        Colour::Red => [255, 0, 0],
        Colour::Green => [0, 255, 0],
        Colour::Amber => [255, 160, 0],
    }
}

/// Gives what a lamp shows from the two colours it follows and its record tally.
fn light_of(left: Colour, right: Colour, record: bool) -> Light {
    let has = |wanted: &[Colour]| wanted.contains(&left) || wanted.contains(&right);
    let state = if has(&[Colour::Red, Colour::Amber]) { State::Programme } else if record { State::Record } else if has(&[Colour::Green]) { State::Preview } else { State::Off };
    if state == State::Record {
        return Light { state, left: [0, 0, 255], right: [0, 0, 255] };
    }
    Light { state, left: red_green_blue(left), right: red_green_blue(right) }
}

/// The 8 channels of a device: left red, green, blue; right red, green, blue; state code; brightness. The colours are
/// already dimmed. While identified, both lights blink white twice a second.
fn channels(light: Light, brightness: u8, identify_lit: Option<bool>) -> [u8; CHANNELS] {
    let (left, right, level) = match identify_lit {
        Some(lit) => (if lit { [255; 3] } else { [0; 3] }, if lit { [255; 3] } else { [0; 3] }, 100),
        None => (light.left, light.right, brightness),
    };
    let dim = |value: u8| (u16::from(value) * u16::from(level) / 100) as u8;
    [dim(left[0]), dim(left[1]), dim(left[2]), dim(right[0]), dim(right[1]), dim(right[2]), light.state.code(), (u16::from(level) * 255 / 100) as u8]
}

fn hexadecimal(colour: [u8; 3]) -> String {
    format!("#{:02x}{:02x}{:02x}", colour[0], colour[1], colour[2])
}

/// Gives the fail state that a lamp is told: what it shows when the Tap or the broker is lost.
///
/// Why: a venue lamp has its own setting, so that the camera lamps keep theirs. It is told `programme` only while its
/// venue is ON AIR: a Tap that is lost during a show leaves the light red, and a Tap that is lost in rehearsal or
/// off air never makes it red.
fn fail_state<'lamps>(lamps: &'lamps Lamps, device: &Device, light: Light) -> &'lamps str {
    if venue_of(&device.follow).is_none() {
        return &lamps.fail_safe;
    }
    if lamps.venue_fail_safe == "programme" && light.state == State::Programme { "programme" } else { "off" }
}

/// The retained MQTT state of a lamp.
fn state_message(lamps: &Lamps, number: usize, now: Instant) -> Option<String> {
    let device = lamps.devices.get(&number)?;
    // the fail state is that of the real light: a test never changes what the lamp does when the Tap is lost
    let (real, light) = (lamps.lights.get(&number).copied().unwrap_or_default(), shown_light(lamps, number));
    let mut message = json!({"state": light.state.name(), "left": hexadecimal(light.left), "right": hexadecimal(light.right), "brightness": device.brightness, "identify": lamps.identifying(number, now), "fail_safe": fail_state(lamps, device, real)});
    if tested(lamps, number) {
        message["test"] = json!(true);
    }
    Some(message.to_string())
}

/// True when nothing proves that lamp `number` is there: it never reported, or its reports stopped.
fn unproven(lamps: &Lamps, number: usize, now: Instant) -> bool {
    lamps.health.get(&number).and_then(|health| health.heard).is_none() || lamps.stale(number, now)
}

/// Gives the venues that have a lamp: the state that their lamps show, the lamps, and those that are not proven.
///
/// Why: the face says for each venue whether its ON AIR light is lit, and whether a lamp confirmed it.
fn venues_of(lamps: &Lamps, now: Instant) -> Vec<Value> {
    let mut venues: BTreeMap<&str, Vec<usize>> = BTreeMap::new();
    for (number, device) in &lamps.devices {
        if let Some(name) = venue_of(&device.follow) {
            venues.entry(name).or_default().push(*number);
        }
    }
    venues
        .into_iter()
        .map(|(name, numbers)| {
            let known = numbers.iter().any(|number| lamps.venue_known.get(number).copied().unwrap_or(false));
            let state = match numbers.first().and_then(|number| lamps.lights.get(number)).map(|light| light.state) {
                _ if !known => "",
                Some(State::Programme) => "on_air",
                Some(State::Rehearse) => "rehearse",
                _ => "off_air",
            };
            let unproven: Vec<usize> = numbers.iter().copied().filter(|number| unproven(lamps, *number, now)).collect();
            json!({"name": name, "state": state, "lamps": numbers, "unproven": unproven})
        })
        .collect()
}

/// GET /api/tally/lamps.
pub fn status() -> Value {
    reply(&lock(), Instant::now())
}

fn reply(lamps: &Lamps, now: Instant) -> Value {
    let list: Vec<Value> = lamps.devices.iter().map(|(number, device)| {
        let light = shown_light(lamps, *number);
        let health = lamps.health.get(number).cloned().unwrap_or_default();
        json!({"number": number, "name": device.name, "follow": device.follow, "brightness": device.brightness, "universe": device.universe, "record_from": device.record_from,
            "state": light.state.name(), "left": hexadecimal(light.left), "right": hexadecimal(light.right), "identify": lamps.identifying(*number, now), "test": tested(lamps, *number),
            "heard_seconds": health.heard.map_or(-1, |heard| now.saturating_duration_since(heard).as_secs() as i64), "battery_volts": health.battery_volts, "signal_decibel_milliwatts": health.signal_decibel_milliwatts,
            "firmware": health.firmware, "address": health.address, "stale": lamps.stale(*number, now), "low_battery": lamps.low_battery(*number),
            "known": venue_of(&device.follow).is_none() || lamps.venue_known.get(number).copied().unwrap_or(false)})
    }).collect();
    let (sacn, broker) = (&lamps.sacn, &lamps.broker);
    json!({
        "sacn": {"on": sacn.on, "universe": sacn.universe, "priority": sacn.priority, "destination": sacn.destination, "error": lamps.sacn_error},
        "mqtt": {"on": broker.on, "host": broker.host, "port": broker.port, "username": broker.username, "password_set": !broker.password.is_empty(), "prefix": broker.prefix, "connected": lamps.connected, "error": lamps.mqtt_error},
        "fail_safe": lamps.fail_safe, "venue_fail_safe": lamps.venue_fail_safe, "stale_seconds": lamps.stale_seconds, "low_volts": lamps.low_volts, "lamps": list,
        "venues": venues_of(lamps, now),
        "tested": (1..=DEVICES).map(|number| tested(lamps, number)).collect::<Vec<bool>>(), "walk": lamps.walk.json(),
    })
}

/// POST /api/tally/lamps.
pub fn post(body: &Map<String, Value>) -> Result<Value, String> {
    {
        let mut lamps = lock();
        let before = saved(&lamps);
        apply(&mut lamps, body, Instant::now())?;
        let after = saved(&lamps);
        if after != before {
            save(&after.to_string());
        }
    }
    Ok(status())
}

/// Tells if a POST stays out of the log: it holds the password, or it is a lamp's health report.
pub fn quiet(body: &str) -> bool {
    body.contains("password") || body.contains("\"health\"") || body.contains("\"holder\"")
}

/// What one round keeps between rounds.
#[derive(Default)]
pub struct Output {
    sender: Option<(wbs_sacn::Sender, Sacn)>,
    written: HashMap<String, Value>,
}

/// One round: each lamp's light from what it follows, the health tallies, and sACN. MQTT has its own thread.
pub fn tick(output: &mut Output) {
    let now = Instant::now();
    let follows: Vec<(usize, Device)> = lock().devices.iter().map(|(number, device)| (*number, device.clone())).collect();
    // read without the lock: the master and the displays have their own, and the store can be in another process
    let master = if follows.iter().any(|(_, device)| device.follow.starts_with("lamp ")) { crate::status() } else { Value::Null };
    let control = if follows.iter().any(|(_, device)| device.follow.starts_with("display ")) { crate::control::status() } else { Value::Null };
    // one read of the venue states for each round
    let venues = if follows.iter().any(|(_, device)| venue_of(&device.follow).is_some()) { wbs_tally::values_under("venue/") } else { HashMap::new() };
    let lights: Vec<(usize, Option<Light>)> = follows.iter().map(|(number, device)| {
        if let Some(name) = venue_of(&device.follow) {
            // no answer from the store: the lamp keeps its last light
            return (*number, venues.get(&format!("venue/{name}/state")).and_then(Value::as_str).and_then(venue_light));
        }
        let colour = |name: &Value| match name.as_str() { Some("red") => Colour::Red, Some("green") => Colour::Green, Some("amber") => Colour::Amber, _ => Colour::Off };
        let (left, right) = if let Some(lamp) = device.follow.strip_prefix("lamp ").and_then(|lamp| lamp.parse::<usize>().ok()) {
            let shown = colour(&master["lamps"][lamp - 1]["colour"]);
            (shown, shown)
        } else {
            let shown = &control["displays"][device.follow.trim_start_matches("display ")];
            (colour(&shown["left"]), colour(&shown["right"]))
        };
        let record = !device.record_from.is_empty() && wbs_tally::value(&device.record_from) == Some(Value::Bool(true));
        (*number, Some(light_of(left, right, record)))
    }).collect();
    let rehearsal: HashMap<usize, bool> = follows.iter().map(|(number, device)| {
        let rehearses = match (venue_of(&device.follow), device.follow.strip_prefix("lamp ").and_then(|lamp| lamp.parse::<usize>().ok())) {
            (Some(name), _) => venues.get(&format!("venue/{name}/state")).and_then(Value::as_str) == Some("rehearse"),
            (None, Some(lamp)) => crate::rehearses(lamp),
            _ => false,
        };
        (*number, rehearses)
    }).collect();
    let mut tallies = Vec::new();
    {
        let mut lamps = lock();
        lamps.rehearsal = rehearsal;
        settle_tests(&mut lamps, now);
        for (number, light) in lights {
            let Some(device) = lamps.devices.get(&number) else { continue };
            let venue = venue_of(&device.follow).is_some();
            if let Some(light) = light {
                lamps.lights.insert(number, light);
                if venue {
                    lamps.venue_known.insert(number, true);
                }
            }
        }
        let numbers: Vec<usize> = lamps.devices.keys().copied().collect();
        for number in &numbers {
            let name = &lamps.devices[number].name;
            for (field, words, value) in [
                ("state", "STATE", json!(lamps.lights.get(number).copied().unwrap_or_default().state.name())),
                ("stale", "STALE", json!(lamps.stale(*number, now))),
                ("low_battery", "LOW BATTERY", json!(lamps.low_battery(*number))),
            ] {
                let tally = format!("tally/device/{number}/{field}");
                if output.written.get(&tally) != Some(&value) {
                    output.written.insert(tally.clone(), value.clone());
                    tallies.push((tally, format!("{name} · {words}"), value));
                }
            }
        }
        send_sacn(&mut lamps, output, now);
    }
    for (tally, label, value) in tallies {
        wbs_tally::set(&tally, &label, "TALLY", value, "tap");
    }
}

/// Ends the tests whose holds have passed, and moves the WALK on. A lamp counts as received when it reported and its
/// reports have not stopped.
fn settle_tests(lamps: &mut Lamps, now: Instant) {
    lamps.tests.settle(now);
    let not_proven: Vec<usize> = lamps.devices.keys().copied().filter(|number| unproven(lamps, *number, now)).collect();
    lamps.walk.advance(now, &|number| !not_proven.contains(&number));
}

/// Offers the universes of the lamps to the sACN sender; it ends the streams when sACN is off.
fn send_sacn(lamps: &mut Lamps, output: &mut Output, now: Instant) {
    let wanted = lamps.sacn.clone();
    if output.sender.as_ref().is_some_and(|(_, settings)| *settings != wanted || !wanted.on) {
        if let Some((mut sender, _)) = output.sender.take() {
            sender.terminate_all();
        }
    }
    if !wanted.on {
        lamps.sacn_error.clear();
        return;
    }
    if output.sender.is_none() {
        let opened = wbs_sacn::Destination::parse(&wanted.destination).and_then(|destination| {
            let cid = wbs_sacn::Cid::parse(&wanted.identifier).unwrap_or_else(wbs_sacn::Cid::random);
            wbs_sacn::Sender::new(cid, "WBS TALLY LAMPS", destination).map_err(|error| error.to_string())
        });
        match opened {
            Ok(mut sender) => {
                sender.set_priority(wanted.priority);
                output.sender = Some((sender, wanted.clone()));
            }
            Err(error) => {
                lamps.sacn_error = error;
                return;
            }
        }
    }
    let blink = ((now.elapsed().as_millis() + std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_millis()) / 250).is_multiple_of(2);
    let mut universes: BTreeMap<u16, Vec<u8>> = BTreeMap::new();
    for (number, device) in &lamps.devices {
        // a lamp with its own universe is at channels 1 … 8 of it
        let (universe, start) = if device.universe > 0 { (device.universe, 0) } else { (wanted.universe, (number - 1) * CHANNELS) };
        let slots = universes.entry(universe).or_insert_with(|| vec![0; wbs_sacn::SLOTS]);
        // TEST wins over IDENTIFY: the blink would hide the state that the test proves
        let identify_lit = (lamps.identifying(*number, now) && !tested(lamps, *number)).then_some(blink);
        slots[start..start + CHANNELS].copy_from_slice(&channels(shown_light(lamps, *number), device.brightness, identify_lit));
    }
    let (sender, _) = output.sender.as_mut().expect("opened above");
    lamps.sacn_error.clear();
    for (universe, slots) in universes {
        if let Err(error) = sender.offer(universe, &slots, now) {
            lamps.sacn_error = error.to_string();
        }
    }
}

/// One connection to the broker: the will, the retained states, the health reports. Returns when the settings change or
/// the connection ends.
fn session(broker: &Broker, generation: u64) -> Result<(), String> {
    let address = (broker.host.as_str(), broker.port).to_socket_addrs().map_err(|error| error.to_string())?.next().ok_or("no address")?;
    let mut stream = TcpStream::connect_timeout(&address, Duration::from_secs(3)).map_err(|error| error.to_string())?;
    let _ = stream.set_read_timeout(Some(Duration::from_millis(50)));
    let _ = stream.set_write_timeout(Some(Duration::from_secs(3)));
    let alive_topic = format!("{}/tap", broker.prefix);
    let client = format!("wbs-tally-{}", std::process::id());
    let fields = mqtt::Connect { client: &client, will_topic: &alive_topic, will: "offline", username: &broker.username, password: &broker.password, keep_alive_seconds: 30 };
    stream.write_all(&mqtt::connect(&fields)).map_err(|error| error.to_string())?;
    let (mut received, mut buffer) = (Vec::new(), [0u8; 2048]);
    let mut published: HashMap<usize, String> = HashMap::new();
    let (mut accepted, start, mut pinged, mut heard) = (false, Instant::now(), Instant::now(), Instant::now());
    loop {
        match stream.read(&mut buffer) {
            Ok(0) => return Err("the broker closed the connection".into()),
            Ok(length) => {
                received.extend_from_slice(&buffer[..length]);
                heard = Instant::now();
            }
            Err(error) if matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(error) => return Err(error.to_string()),
        }
        while let Some((first, body)) = mqtt::take(&mut received)? {
            if first == 0x20 {
                if body.get(1) != Some(&0) {
                    return Err(format!("the broker refused the connection (code {})", body.get(1).copied().unwrap_or(255)));
                }
                accepted = true;
                stream.write_all(&mqtt::publish(&alive_topic, "online")).map_err(|error| error.to_string())?;
                stream.write_all(&mqtt::subscribe(&format!("{}/+/health", broker.prefix))).map_err(|error| error.to_string())?;
                let mut lamps = lock();
                lamps.connected = true;
                lamps.mqtt_error.clear();
            } else if first & 0xF0 == 0x30 {
                // a retained report is old news: it must not make a silent lamp look heard
                if first & 0x01 == 0 {
                    health_message(&mut lock(), &broker.prefix, &body, Instant::now());
                }
            }
        }
        if !accepted {
            if start.elapsed() > Duration::from_secs(5) {
                return Err("no answer to CONNECT".into());
            }
            continue;
        }
        let messages: Vec<(usize, String)> = {
            let lamps = lock();
            if lamps.broker_generation != generation {
                drop(lamps);
                let _ = stream.write_all(&mqtt::publish(&alive_topic, "offline"));
                let _ = stream.write_all(&[0xE0, 0]);
                return Ok(());
            }
            let now = Instant::now();
            // a lamp that was taken away: its retained state goes
            let gone = published.keys().filter(|number| !lamps.devices.contains_key(number)).map(|number| (*number, String::new()));
            gone.chain(lamps.devices.keys().filter_map(|number| state_message(&lamps, *number, now).map(|message| (*number, message))))
                .filter(|(number, message)| published.get(number) != Some(message))
                .collect()
        };
        for (number, message) in messages {
            stream.write_all(&mqtt::publish(&format!("{}/{number}/state", broker.prefix), &message)).map_err(|error| error.to_string())?;
            if message.is_empty() {
                published.remove(&number);
            } else {
                published.insert(number, message);
            }
        }
        if pinged.elapsed() > Duration::from_secs(10) {
            stream.write_all(&mqtt::PING).map_err(|error| error.to_string())?;
            pinged = Instant::now();
        }
        if heard.elapsed() > Duration::from_secs(45) {
            return Err("the broker went silent".into());
        }
    }
}

/// Takes a message of `<prefix>/<lamp>/health`.
fn health_message(lamps: &mut Lamps, prefix: &str, body: &[u8], now: Instant) {
    let Some((topic, payload)) = mqtt::published(body) else { return };
    let number = topic.strip_prefix(prefix).and_then(|rest| rest.strip_prefix('/')).and_then(|rest| rest.strip_suffix("/health")).and_then(|number| number.parse::<usize>().ok());
    if let (Some(number), Ok(Value::Object(report))) = (number, serde_json::from_slice::<Value>(payload)) {
        let _ = take_health(lamps, number, &report, now);
    }
}

/// The MQTT thread: a session while MQTT is on, again 3 seconds after one ends.
fn broker_loop() {
    loop {
        let (broker, generation) = {
            let lamps = lock();
            (lamps.broker.clone(), lamps.broker_generation)
        };
        if broker.on && !broker.host.is_empty() {
            let result = session(&broker, generation);
            let mut lamps = lock();
            lamps.connected = false;
            if let Err(error) = result {
                if lamps.mqtt_error != error {
                    wbs_log::warn("tally", &format!("lamps, MQTT {}:{}: {error}", broker.host, broker.port));
                }
                lamps.mqtt_error = error;
                drop(lamps);
                std::thread::sleep(Duration::from_secs(3));
            }
        } else {
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}

/// Starts the two threads of the lamps.
pub fn start() {
    wbs_plugin::spawn_named("tally-lamps", || {
        let mut output = Output::default();
        loop {
            tick(&mut output);
            // with no lamp there is nothing to watch closely; the store can be in another process (Audio Tap issue 38)
            let idle = lock().devices.is_empty();
            std::thread::sleep(Duration::from_millis(if idle { 500 } else { 40 }));
        }
    });
    wbs_plugin::spawn_named("tally-lamps-mqtt", broker_loop);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::{TcpListener, UdpSocket};

    fn set(lamps: &mut Lamps, body: Value) {
        apply(lamps, body.as_object().unwrap(), Instant::now()).unwrap();
    }

    #[test]
    fn states_channels_and_health() {
        assert_eq!(light_of(Colour::Red, Colour::Off, true).state, State::Programme, "programme wins over record");
        assert_eq!(light_of(Colour::Green, Colour::Green, true).state, State::Record);
        let light = light_of(Colour::Red, Colour::Green, false);
        assert_eq!(channels(light, 50, None), [127, 0, 0, 0, 127, 0, 128, 127]);
        assert_eq!(channels(light, 50, Some(true)), [255, 255, 255, 255, 255, 255, 128, 255]);
        let mut lamps = Lamps::new();
        set(&mut lamps, json!({"lamp": 2, "follow": "lamp 3"}));
        let now = Instant::now();
        assert!(!lamps.stale(2, now + Duration::from_secs(100)), "never heard is not stale");
        set(&mut lamps, json!({"health": 2, "battery_volts": 3.1, "signal_decibel_milliwatts": -70, "firmware": "1.2", "address": "aa:bb"}));
        assert!(lamps.low_battery(2) && !lamps.stale(2, now));
        assert!(lamps.stale(2, now + Duration::from_secs(31)), "a lamp that stops reporting is stale");
        assert!(apply(&mut lamps, json!({"health": 9}).as_object().unwrap(), now).is_err());
        assert!(apply(&mut lamps, json!({"lamp": 1, "follow": "lamp 17"}).as_object().unwrap(), now).is_err());
        set(&mut lamps, json!({"mqtt": {"host": "broker", "username": "u", "password": "p"}}));
        let mut again = Lamps::new();
        for body in saved(&lamps).as_array().unwrap() {
            set(&mut again, body.clone());
        }
        assert_eq!((again.broker.clone(), again.devices.clone()), (lamps.broker.clone(), lamps.devices.clone()));
        let shown = reply(&lamps, now).to_string();
        assert!(shown.contains("\"password_set\":true") && !shown.contains("\"password\":"), "the password is never given out");
        assert!(quiet(r#"{"mqtt": {"password": "p"}}"#));
    }

    /// Stand-in lamps: a socket that reads the sACN, and a broker that reads the MQTT and sends a health report. The
    /// lamp follows programme and preview from the tally map both ways.
    #[test]
    fn a_stand_in_lamp_follows_the_map() {
        let _alone = alone();
        let lamp = UdpSocket::bind("127.0.0.1:0").unwrap();
        lamp.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let broker = TcpListener::bind("127.0.0.1:0").unwrap();
        let port = broker.local_addr().unwrap().port();
        wbs_tally::set("vmix/src/1/program", "t", "t", json!(true), "tap");
        post(json!({"lamp": 1, "follow": "lamp 1"}).as_object().unwrap()).unwrap();
        post(json!({"mqtt": {"on": true, "host": "127.0.0.1", "port": port, "username": "tally", "password": "secret"}}).as_object().unwrap()).unwrap();
        let mut output = Output::default();
        tick(&mut output);
        // sACN to the stand-in lamp's port
        {
            let mut lamps = lock();
            lamps.sacn.on = true;
            lamps.sacn.destination = "127.0.0.1".into();
        }
        let wanted = lock().sacn.clone();
        let sender = wbs_sacn::Sender::new(wbs_sacn::Cid::random(), "test", wbs_sacn::Destination::Unicast("127.0.0.1".parse().unwrap())).unwrap().with_port(lamp.local_addr().unwrap().port());
        output.sender = Some((sender, wanted));
        tick(&mut output);
        let mut buffer = [0u8; 1024];
        let length = lamp.recv(&mut buffer).unwrap();
        // 126 bytes of header, then the slots
        let slots = &buffer[126..length];
        assert_eq!(&slots[..8], &[255, 0, 0, 255, 0, 0, 128, 255]);
        assert_eq!(wbs_tally::value("tally/device/1/state"), Some(json!("programme")));

        let current = lock().broker.clone();
        let generation = lock().broker_generation;
        let client = std::thread::spawn(move || session(&current, generation));
        let (mut connection, _) = broker.accept().unwrap();
        connection.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut received = Vec::new();
        let mut next = |connection: &mut TcpStream| loop {
            if let Some(found) = mqtt::take(&mut received).unwrap() {
                return found;
            }
            let mut chunk = [0u8; 1024];
            let length = connection.read(&mut chunk).unwrap();
            assert!(length > 0);
            received.extend_from_slice(&chunk[..length]);
        };
        let (first, body) = next(&mut connection);
        let text = String::from_utf8_lossy(&body).into_owned();
        assert!(first == 0x10 && body[7] == 0xE6 && text.contains("wbs/tally/tap") && text.contains("offline") && text.contains("secret"));
        connection.write_all(&[0x20, 2, 0, 0]).unwrap();
        let (_, body) = next(&mut connection);
        assert_eq!(mqtt::published(&body), Some(("wbs/tally/tap", &b"online"[..])));
        assert_eq!(next(&mut connection).0, 0x82);
        let (first, body) = next(&mut connection);
        let (topic, payload) = mqtt::published(&body).unwrap();
        assert_eq!((first, topic), (0x31, "wbs/tally/1/state"), "retained");
        let payload: Value = serde_json::from_slice(payload).unwrap();
        assert_eq!((payload["state"].as_str(), payload["left"].as_str(), payload["fail_safe"].as_str()), (Some("programme"), Some("#ff0000"), Some("off")));
        // preview now
        wbs_tally::set("vmix/src/1/program", "t", "t", json!(false), "tap");
        wbs_tally::set("vmix/src/1/preview", "t", "t", json!(true), "tap");
        std::thread::sleep(MINIMUM);
        tick(&mut output);
        let (_, body) = next(&mut connection);
        assert!(String::from_utf8_lossy(mqtt::published(&body).unwrap().1).contains("preview"));
        let mut report = mqtt::publish("wbs/tally/1/health", r#"{"battery_volts": 3.9, "firmware": "7"}"#);
        report[0] = 0x30; // as a live message, not a retained one
        connection.write_all(&report).unwrap();
        for _ in 0..100 {
            if status()["lamps"][0]["firmware"] == "7" {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(status()["lamps"][0]["battery_volts"], 3.9);
        post(json!({"mqtt": {"on": false}}).as_object().unwrap()).unwrap();
        client.join().unwrap().unwrap();
        post(json!({"lamp": 1, "follow": ""}).as_object().unwrap()).unwrap();
    }

    /// TEST of a lamp device: red while held, the real state kept and back at release, also when it changed meanwhile;
    /// amber in rehearsal; above IDENTIFY; MQTT says `test`. Then WALK lights each lamp in turn (XTM issue 449).
    #[test]
    fn a_test_lies_over_the_real_state_and_ends_by_itself() {
        let (mut lamps, start) = (Lamps::new(), Instant::now());
        let at = |milliseconds: u64| start + Duration::from_millis(milliseconds);
        set(&mut lamps, json!({"lamp": 2, "follow": "lamp 3"}));
        set(&mut lamps, json!({"lamp": 5, "follow": "venue arena"}));
        assert!(apply(&mut lamps, json!({"test": 9, "on": true}).as_object().unwrap(), start).is_err(), "no such lamp");
        // dark, then TEST
        apply(&mut lamps, json!({"test": 2, "on": true, "holder": "window-1"}).as_object().unwrap(), at(0)).unwrap();
        assert_eq!(shown_light(&lamps, 2), Light { state: State::Programme, left: [255, 0, 0], right: [255, 0, 0] });
        let message: Value = serde_json::from_str(&state_message(&lamps, 2, at(0)).unwrap()).unwrap();
        assert_eq!((message["state"].as_str(), message["test"].as_bool(), message["fail_safe"].as_str()), (Some("programme"), Some(true), Some("off")));
        // the real state changes to preview meanwhile: kept, not shown
        lamps.lights.insert(2, light_of(Colour::Green, Colour::Green, false));
        assert_eq!(shown_light(&lamps, 2).state, State::Programme);
        let shown = reply(&lamps, at(0));
        assert_eq!((shown["lamps"][0]["state"].as_str(), shown["lamps"][0]["test"].as_bool(), shown["tested"][1].as_bool(), shown["tested"][4].as_bool()), (Some("programme"), Some(true), Some(true), Some(false)));
        // TEST wins over IDENTIFY
        set(&mut lamps, json!({"identify": 2}));
        assert!(lamps.identifying(2, at(100)) && tested(&lamps, 2));
        // release: green at once (it had shown for more than half a second)
        apply(&mut lamps, json!({"test": 2, "on": false, "holder": "window-1"}).as_object().unwrap(), at(900)).unwrap();
        settle_tests(&mut lamps, at(900));
        assert_eq!(shown_light(&lamps, 2), light_of(Colour::Green, Colour::Green, false));
        assert!(!state_message(&lamps, 2, at(900)).unwrap().contains("test"));
        // the page goes away while holding: the test ends after 3 seconds
        apply(&mut lamps, json!({"test": 2, "on": true, "holder": "window-1"}).as_object().unwrap(), at(1_000)).unwrap();
        settle_tests(&mut lamps, at(3_900));
        assert!(tested(&lamps, 2));
        settle_tests(&mut lamps, at(4_000));
        assert!(!tested(&lamps, 2));
        // a venue in REHEARSE: the test is amber and says rehearse, never red or programme
        lamps.rehearsal.insert(5, true);
        apply(&mut lamps, json!({"test": 5, "on": true}).as_object().unwrap(), at(5_000)).unwrap();
        assert_eq!(shown_light(&lamps, 5), Light { state: State::Rehearse, left: [255, 160, 0], right: [255, 160, 0] });
        settle_tests(&mut lamps, at(15_000));
        assert!(!tested(&lamps, 5), "without a holder it lasts 10 seconds");
        // WALK: lamp 2, then lamp 5, each 1 second; lamp 5 reports, lamp 2 never did
        lamps.rehearsal.clear();
        apply(&mut lamps, json!({"walk": {"on": true, "seconds": 1}}).as_object().unwrap(), at(20_000)).unwrap();
        take_health(&mut lamps, 5, &Map::new(), at(20_000)).unwrap();
        assert!(tested(&lamps, 2) && !tested(&lamps, 5));
        settle_tests(&mut lamps, at(21_000));
        assert!(!tested(&lamps, 2) && tested(&lamps, 5));
        assert_eq!(reply(&lamps, at(21_000))["walk"], json!({"lamp": 5, "position": 2, "count": 2, "seconds": 1, "running": true, "not_received": [2]}));
        settle_tests(&mut lamps, at(22_000));
        assert_eq!(reply(&lamps, at(22_000))["walk"], json!({"lamp": 0, "position": 0, "count": 2, "seconds": 1, "running": false, "not_received": [2]}));
        apply(&mut lamps, json!({"walk": {"on": true}}).as_object().unwrap(), at(23_000)).unwrap();
        apply(&mut lamps, json!({"walk": {"on": false}}).as_object().unwrap(), at(23_100)).unwrap();
        assert!(!tested(&lamps, 2), "STOP gives the real state back");
        assert_eq!(saved(&lamps).to_string().contains("test"), false, "a restart ends every test: nothing of it is saved");
    }

    const MINIMUM: Duration = Duration::from_millis(30);

    /// Holds the one lamp table of the crate for one test. Why: two tests that change the broker's settings at the
    /// same time end each other's session.
    fn alone() -> MutexGuard<'static, ()> {
        static ALONE: Mutex<()> = Mutex::new(());
        ALONE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    fn venue_state(name: &str, state: &str) {
        wbs_tally::set(&format!("venue/{name}/state"), "t", "SHOWS", json!(state), "tap");
    }

    /// Reads the next MQTT packet of a connection.
    fn next_packet(connection: &mut TcpStream, received: &mut Vec<u8>) -> (u8, Vec<u8>) {
        loop {
            if let Some(found) = mqtt::take(received).unwrap() {
                return found;
            }
            let mut chunk = [0u8; 1024];
            let length = connection.read(&mut chunk).unwrap();
            assert!(length > 0);
            received.extend_from_slice(&chunk[..length]);
        }
    }

    /// The rules of a venue lamp with no socket: the light of each state, the follow text, the fail state.
    #[test]
    fn a_venue_lamp_and_its_fail_state() {
        assert_eq!(venue_light("on_air").unwrap(), Light { state: State::Programme, left: [255, 0, 0], right: [255, 0, 0] });
        let rehearse = venue_light("rehearse").unwrap();
        assert_eq!((rehearse.state.name(), rehearse.state.code(), rehearse.left), ("rehearse", 96, [255, 160, 0]));
        assert_eq!(venue_light("off_air").unwrap(), Light::default());
        assert!(venue_light("").is_none(), "no state: the lamp keeps its light");
        assert_eq!(channels(rehearse, 100, None), [255, 160, 0, 255, 160, 0, 96, 255]);
        assert!(follows("venue arena") && !follows("venue ") && !follows("venue Arena 2") && !follows("venue a/b"));
        let mut lamps = Lamps::new();
        assert_eq!(lamps.venue_fail_safe, "programme", "a Tap lost during a show leaves the light red");
        set(&mut lamps, json!({"lamp": 4, "follow": "venue arena"}));
        set(&mut lamps, json!({"lamp": 5, "follow": "lamp 1"}));
        set(&mut lamps, json!({"fail_safe": "programme"}));
        let now = Instant::now();
        let fail_of = |lamps: &Lamps, number: usize| serde_json::from_str::<Value>(&state_message(lamps, number, now).unwrap()).unwrap()["fail_safe"].as_str().unwrap().to_string();
        // nothing heard since the start: dark, not known, and no red when the Tap is lost
        assert_eq!(fail_of(&lamps, 4), "off");
        assert_eq!(reply(&lamps, now)["lamps"][0]["known"], false);
        assert_eq!(reply(&lamps, now)["venues"], json!([{"name": "arena", "state": "", "lamps": [4], "unproven": [4]}]));
        for (state, fail) in [("on_air", "programme"), ("rehearse", "off"), ("off_air", "off")] {
            lamps.lights.insert(4, venue_light(state).unwrap());
            lamps.venue_known.insert(4, true);
            assert_eq!(fail_of(&lamps, 4), fail, "{state}");
            let message = state_message(&lamps, 4, now).unwrap();
            assert!(state != "rehearse" || (!message.contains("#ff0000") && !message.contains("programme")), "nothing in rehearsal says red or programme: {message}");
            assert_eq!(reply(&lamps, now)["venues"][0]["state"], state);
        }
        assert_eq!(fail_of(&lamps, 5), "programme", "a camera lamp keeps the setting of the camera lamps");
        lamps.lights.insert(4, venue_light("on_air").unwrap());
        set(&mut lamps, json!({"venue_fail_safe": "off"}));
        assert_eq!(fail_of(&lamps, 4), "off");
        // a lamp that reports is proven; a lamp that follows something new starts dark
        set(&mut lamps, json!({"health": 4, "battery_volts": 3.9}));
        assert_eq!(reply(&lamps, now)["venues"][0]["unproven"], json!([]));
        set(&mut lamps, json!({"lamp": 4, "follow": "venue studio"}));
        assert!(!lamps.lights.contains_key(&4) && !lamps.venue_known.contains_key(&4));
        let mut again = Lamps::new();
        for body in saved(&lamps).as_array().unwrap() {
            set(&mut again, body.clone());
        }
        assert_eq!((again.venue_fail_safe.as_str(), again.devices[&4].follow.as_str()), ("off", "venue studio"));
    }

    /// A stand-in ON AIR light: a socket that reads the sACN and a broker that reads the MQTT. It goes red, amber and
    /// dark with the state of its venue. A microphone or a camera changes nothing: only the venue state is read.
    /// With no answer from the store the light keeps its last state.
    #[test]
    fn a_stand_in_on_air_light_follows_its_venue() {
        let _alone = alone();
        let light = UdpSocket::bind("127.0.0.1:0").unwrap();
        light.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut output = Output::default();
        let sender = wbs_sacn::Sender::new(wbs_sacn::Cid::random(), "test", wbs_sacn::Destination::Unicast("127.0.0.1".parse().unwrap())).unwrap().with_port(light.local_addr().unwrap().port());
        // lamp 9, with a universe of its own: channels 1 to 8 of it
        let mut lamps = Lamps::new();
        set(&mut lamps, json!({"lamp": 9, "follow": "venue concerthall", "universe": 7, "record_from": "vmix/src/1/program"}));
        lamps.sacn.on = true;
        lamps.sacn.destination = "127.0.0.1".into();
        output.sender = Some((sender, lamps.sacn.clone()));
        let shown = |lamps: &mut Lamps, output: &mut Output, state: Option<&str>| {
            if let Some(light) = state.and_then(venue_light) {
                lamps.lights.insert(9, light);
            }
            // each send is a new moment, so that the sender does not hold unchanged data back
            std::thread::sleep(MINIMUM);
            send_sacn(lamps, output, Instant::now());
            let mut buffer = [0u8; 1024];
            let length = light.recv(&mut buffer).unwrap();
            buffer[126..length][..8].to_vec()
        };
        assert_eq!(shown(&mut lamps, &mut output, Some("on_air")), [255, 0, 0, 255, 0, 0, 128, 255]);
        assert_eq!(shown(&mut lamps, &mut output, Some("rehearse")), [255, 160, 0, 255, 160, 0, 96, 255], "amber, and the state code of rehearsal");
        assert_eq!(shown(&mut lamps, &mut output, Some("off_air")), [0, 0, 0, 0, 0, 0, 0, 255]);

        // the whole round, with the store: the shared lamp table of the crate
        venue_state("concerthall", "on_air");
        wbs_tally::set("vmix/src/1/program", "t", "t", json!(false), "tap");
        post(json!({"lamp": 9, "follow": "venue concerthall", "record_from": "vmix/src/1/preview"}).as_object().unwrap()).unwrap();
        post(json!({"lamp": 10, "follow": "venue openfield"}).as_object().unwrap()).unwrap();
        let mut round = Output::default();
        tick(&mut round);
        let lamp = |number: u64| status()["lamps"].as_array().unwrap().iter().find(|lamp| lamp["number"] == number).cloned().unwrap();
        assert_eq!((lamp(9)["state"].as_str(), lamp(9)["known"].as_bool()), (Some("programme"), Some(true)));
        assert_eq!((lamp(10)["state"].as_str(), lamp(10)["known"].as_bool()), (Some("off"), Some(false)), "nothing heard of this venue: dark and not known");
        assert_eq!(wbs_tally::value("tally/device/9/state"), Some(json!("programme")));
        venue_state("concerthall", "rehearse");
        tick(&mut round);
        assert_eq!(lamp(9)["state"], "rehearse");
        assert_eq!(lamp(9)["left"], "#ffa000");
        venue_state("concerthall", "off_air");
        wbs_tally::set("vmix/src/1/preview", "t", "t", json!(true), "tap");
        tick(&mut round);
        assert_eq!(lamp(9)["state"], "off", "the record tally is ignored for a venue lamp");
        venue_state("concerthall", "on_air");
        tick(&mut round);
        // a word that is no state (the store has not answered properly): the light keeps its last state
        venue_state("concerthall", "?");
        tick(&mut round);
        assert_eq!(lamp(9)["state"], "programme");
        let venues = status()["venues"].clone();
        assert_eq!(venues[0], json!({"name": "concerthall", "state": "on_air", "lamps": [9], "unproven": [9]}));

        // MQTT: the retained state says programme and the fail state programme only while ON AIR
        let broker = TcpListener::bind("127.0.0.1:0").unwrap();
        let settings = Broker { on: true, host: "127.0.0.1".into(), port: broker.local_addr().unwrap().port(), username: String::new(), password: String::new(), prefix: "wbs/venue-test".into() };
        let generation = lock().broker_generation;
        let session_settings = settings.clone();
        let client = std::thread::spawn(move || session(&session_settings, generation));
        let (mut connection, _) = broker.accept().unwrap();
        connection.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut received = Vec::new();
        assert_eq!(next_packet(&mut connection, &mut received).0, 0x10);
        connection.write_all(&[0x20, 2, 0, 0]).unwrap();
        let mut state_of_nine = |connection: &mut TcpStream| loop {
            let (_, body) = next_packet(connection, &mut received);
            if let Some(("wbs/venue-test/9/state", payload)) = mqtt::published(&body) {
                return serde_json::from_slice::<Value>(payload).unwrap();
            }
        };
        let message = state_of_nine(&mut connection);
        assert_eq!((message["state"].as_str(), message["left"].as_str(), message["fail_safe"].as_str()), (Some("programme"), Some("#ff0000"), Some("programme")));
        venue_state("concerthall", "rehearse");
        tick(&mut round);
        let message = state_of_nine(&mut connection);
        assert_eq!((message["state"].as_str(), message["fail_safe"].as_str()), (Some("rehearse"), Some("off")));
        assert!(!message.to_string().contains("#ff0000") && !message.to_string().contains("programme"), "no message in rehearsal says red or programme");
        lock().broker_generation += 1;
        client.join().unwrap().unwrap();
        post(json!({"lamp": 9, "follow": ""}).as_object().unwrap()).unwrap();
        post(json!({"lamp": 10, "follow": ""}).as_object().unwrap()).unwrap();
    }
}
