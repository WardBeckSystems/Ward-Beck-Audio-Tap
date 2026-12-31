// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! TSL CONTROL (X748): TSL (Television Systems Limited tally protocol) taken in from switchers and other video
//! devices, each display an IS-12 object and IS-07 tallies, and displays sent on by TSL (XTM (Ward-Beck XTM console)
//! issue WardBeckSystems/XTM.WBSps.ca#296).
//!
//! - In: 8 inputs, each off until turned on: UDP (User Datagram Protocol) or TCP (Transmission Control Protocol), its
//!   own port, priority and screen. v3.1 and v5.0 are told apart by their bytes.
//! - Model: display.rs (priority, stale, at most 512). A new display declares its parameters
//!   `tsl/<screen>/<index>/…` (IS-12) and writes the same paths as IS-07 tallies when they change.
//! - Drive: an IS-12 (or API (Application Programming Interface)) set holds the display by hand until RELEASE; an
//!   IS-07 tally can drive its lamps (`program_from`, `preview_from`).
//! - Out: up to 32 routes: a display to (TSL OUT destination, address, screen). With an IS-05 receiver on the route,
//!   the display shown there is the one whose `picture` is the sender that the receiver takes now: the tally follows
//!   the picture and not the port.
//!
//! API:
//! ```text
//! GET  /api/tally/tsl {inputs: [{number, name, on, protocol, port, address, priority, screen, packets, error,
//!                      connections}], outputs: [{number, destination, address, screen, receiver, show, sender,
//!                      display, sent, error}], displays: {"screen.index": {screen, index, text, left, text_lamp,
//!                      right, brightness, source, stale, heard, picture, program_from, preview_from}},
//!                      stale_seconds, dropped}
//! POST /api/tally/tsl {input, name?, on?, protocol?, port?, address?, priority?, screen? (-1: the packet's)} |
//!                     {display: "0.5", text?, left?, text_lamp?, right?, brightness?, picture?, program_from?,
//!                      preview_from?} | {display, release: true} | {display, forget: true} | {test: "0.5"} |
//!                     {output, destination (0: removed), address?, screen?, receiver?, show?} | {stale_seconds}
//! ```

use crate::display::{key_of, key_text, Content, Key, Table, DISPLAYS, FOLLOWED, HAND};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read as _, Write as _};
use std::net::{TcpListener, TcpStream, ToSocketAddrs, UdpSocket};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use wbs_plugin::params::Parameter;
use wbs_tsl::{Colour, Display, Stream};

pub const INPUTS: usize = 8;
pub const OUTPUTS: usize = 32;
/// The most TCP connections of one input.
const CONNECTIONS: usize = 8;
const ROUTE: &str = "/api/tally/tsl";
const MODULE: &str = "xtally";
/// How long a listener waits before it looks whether it was turned off.
const LISTEN_WAIT: Duration = Duration::from_millis(200);
/// How long a TCP connection can say nothing before it gives its place to a new one. Why: a sender can be silent while
/// nothing changes, so it is closed only when all the places are taken and another one asks.
const SILENT: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 60 });
/// How long a TEST shows.
const TEST_TIME: Duration = Duration::from_secs(3);

/// One input's settings.
#[derive(Clone, Debug, PartialEq)]
struct Input {
    name: String,
    on: bool,
    tcp: bool,
    /// 0: any free port (tests).
    port: u16,
    /// The local address listened on.
    address: String,
    priority: u8,
    /// The screen of every display of this input; None: the packet's (0 for v3.1).
    screen: Option<u16>,
}

/// What an input does now.
#[derive(Default)]
struct Listening {
    /// Counts up when the input is opened again: the older threads end.
    generation: u64,
    port: u16,
    packets: u64,
    error: String,
    connections: usize,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Binding {
    picture: String,
    program_from: String,
    preview_from: String,
}

#[derive(Clone, Debug, Default, PartialEq)]
struct Route {
    destination: usize,
    address: u16,
    screen: u16,
    receiver: String,
    show: Option<Key>,
}

#[derive(Default)]
struct RouteState {
    sender: String,
    display: Option<Key>,
    sent: u64,
    error: String,
    last: Vec<u8>,
    at: Option<Instant>,
}

struct Control {
    inputs: [Input; INPUTS],
    listening: [Listening; INPUTS],
    bindings: BTreeMap<Key, Binding>,
    routes: [Route; OUTPUTS],
    routed: [RouteState; OUTPUTS],
    table: Table,
    stale_seconds: u64,
    /// The displays that have their parameters. Why: a parameter is declared once, and no more than the table holds.
    declared: HashSet<Key>,
    /// What each tally was last written with.
    written: HashMap<String, Value>,
    tests: Vec<(Key, Instant)>,
}

impl Control {
    fn new() -> Control {
        Control {
            inputs: std::array::from_fn(|number| Input { name: format!("TSL IN {}", number + 1), on: false, tcp: false, port: 8900 + number as u16 + 1, address: "0.0.0.0".into(), priority: 1, screen: None }),
            listening: Default::default(),
            bindings: BTreeMap::new(),
            routes: std::array::from_fn(|_| Route::default()),
            routed: std::array::from_fn(|_| RouteState::default()),
            table: Table::default(),
            stale_seconds: 10,
            declared: HashSet::new(),
            written: HashMap::new(),
            tests: Vec::new(),
        }
    }

    fn stale_after(&self) -> Duration {
        Duration::from_secs(self.stale_seconds)
    }
}

/// The one state, from tsl.json.
fn lock() -> MutexGuard<'static, Control> {
    static CONTROL: OnceLock<Mutex<Control>> = OnceLock::new();
    CONTROL.get_or_init(|| {
        let mut control = Control::new();
        if let Some(saved) = std::fs::read_to_string(path()).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()) {
            restore(&mut control, &saved);
        }
        Mutex::new(control)
    }).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("tsl.json")
}

/// The settings as they are saved: each entry is a POST body, so that `apply` reads it back.
fn saved(control: &Control) -> Value {
    let mut bodies = vec![json!({"stale_seconds": control.stale_seconds})];
    bodies.extend(control.inputs.iter().enumerate().map(|(number, input)| json!({"input": number + 1, "name": input.name, "protocol": if input.tcp { "tcp" } else { "udp" }, "port": input.port, "address": input.address, "priority": input.priority, "screen": input.screen.map_or(-1, i64::from), "on": input.on})));
    bodies.extend(control.routes.iter().enumerate().filter(|(_, route)| route.destination > 0).map(|(number, route)| json!({"output": number + 1, "destination": route.destination, "address": route.address, "screen": route.screen, "receiver": route.receiver, "show": route.show.map_or_else(String::new, key_text)})));
    bodies.extend(control.bindings.iter().map(|(key, binding)| json!({"display": key_text(*key), "picture": binding.picture, "program_from": binding.program_from, "preview_from": binding.preview_from})));
    Value::Array(bodies)
}

fn restore(control: &mut Control, saved: &Value) {
    for body in saved.as_array().into_iter().flatten().filter_map(Value::as_object) {
        let _ = apply(control, body, Instant::now());
    }
}

fn colour_name(colour: Colour) -> &'static str {
    colour.name()
}

fn colour_of(value: &Value) -> Result<Colour, String> {
    match value.as_str() {
        Some("off") => Ok(Colour::Off),
        Some("red") => Ok(Colour::Red),
        Some("green") => Ok(Colour::Green),
        Some("amber") => Ok(Colour::Amber),
        _ => Err("a lamp is off, red, green or amber".into()),
    }
}

fn number_in(body: &Map<String, Value>, key: &str, minimum: i64, maximum: i64) -> Result<Option<i64>, String> {
    body.get(key).map(|value| value.as_f64().map(|number| number.round() as i64).filter(|number| (minimum..=maximum).contains(number)).ok_or_else(|| format!("{key} must be {minimum} … {maximum}"))).transpose()
}

fn text_in(body: &Map<String, Value>, key: &str) -> Result<Option<String>, String> {
    body.get(key).map(|value| value.as_str().map(|text| text.chars().filter(|character| !character.is_control()).take(200).collect()).ok_or_else(|| format!("{key} must be text"))).transpose()
}

/// Applies one POST body. Why pure of sockets: the listeners are opened by the caller when an input changed (the
/// return value is that input).
fn apply(control: &mut Control, body: &Map<String, Value>, now: Instant) -> Result<Option<usize>, String> {
    let stale_after = control.stale_after();
    if let Some(number) = number_in(body, "input", 1, INPUTS as i64)? {
        let place = number as usize - 1;
        let mut input = control.inputs[place].clone();
        if let Some(name) = text_in(body, "name")? { input.name = name; }
        if let Some(on) = body.get("on") { input.on = on.as_bool().ok_or("on is true or false")?; }
        if let Some(protocol) = body.get("protocol") { input.tcp = match protocol.as_str() { Some("tcp") => true, Some("udp") => false, _ => return Err("protocol is udp or tcp".into()) }; }
        if let Some(port) = number_in(body, "port", 0, 65535)? { input.port = port as u16; }
        if let Some(address) = text_in(body, "address")? { input.address = address.parse::<std::net::IpAddr>().map_err(|_| "address is a local IP (Internet Protocol) address")?.to_string(); }
        if let Some(priority) = number_in(body, "priority", 0, 200)? { input.priority = priority as u8; }
        if let Some(screen) = number_in(body, "screen", -1, 65534)? { input.screen = u16::try_from(screen).ok(); }
        let reopen = input != control.inputs[place] || (input.on && !control.listening[place].error.is_empty());
        control.inputs[place] = input;
        return Ok(reopen.then_some(place));
    }
    if let Some(number) = number_in(body, "output", 1, OUTPUTS as i64)? {
        let place = number as usize - 1;
        let mut route = control.routes[place].clone();
        if let Some(destination) = number_in(body, "destination", 0, crate::DESTINATIONS as i64)? { route.destination = destination as usize; }
        if let Some(address) = number_in(body, "address", 0, 65534)? { route.address = address as u16; }
        if let Some(screen) = number_in(body, "screen", 0, 65534)? { route.screen = screen as u16; }
        if let Some(receiver) = text_in(body, "receiver")? {
            if !receiver.chars().all(|character| character.is_ascii_alphanumeric() || character == '-') { return Err("receiver is an IS-04 receiver id".into()); }
            route.receiver = receiver;
        }
        if let Some(show) = text_in(body, "show")? { route.show = if show.is_empty() { None } else { Some(key_of(&show).ok_or("show is screen.index")?) }; }
        if route.destination == 0 { route = Route::default(); }
        control.routes[place] = route;
        control.routed[place] = RouteState::default();
        return Ok(None);
    }
    if let Some(test) = text_in(body, "test")? {
        let key = key_of(&test).ok_or("test is screen.index")?;
        let content = Content { left: Colour::Red, middle: Colour::Red, right: Colour::Red, brightness: 3, text: "TEST".into() };
        control.table.report(key, HAND, 255, content, now, stale_after);
        control.tests.push((key, now + TEST_TIME));
        return Ok(None);
    }
    if let Some(display) = text_in(body, "display")? {
        let key = key_of(&display).ok_or("display is screen.index")?;
        if body.get("release") == Some(&Value::Bool(true)) {
            control.table.release(key, HAND);
            return Ok(None);
        }
        if body.get("forget") == Some(&Value::Bool(true)) {
            control.table.forget(key);
            control.bindings.remove(&key);
            return Ok(None);
        }
        let mut content = control.table.shown(key, now, stale_after).map_or_else(|| Content { brightness: 3, ..Content::default() }, |shown| shown.content);
        let mut by_hand = false;
        if let Some(text) = text_in(body, "text")? { content.text = text; by_hand = true; }
        for (field, lamp) in [("left", &mut content.left), ("text_lamp", &mut content.middle), ("right", &mut content.right)] {
            if let Some(value) = body.get(field) { *lamp = colour_of(value)?; by_hand = true; }
        }
        if let Some(brightness) = number_in(body, "brightness", 0, 3)? { content.brightness = brightness as u8; by_hand = true; }
        let mut binding = control.bindings.get(&key).cloned().unwrap_or_default();
        if let Some(picture) = text_in(body, "picture")? { binding.picture = picture; }
        if let Some(program_from) = text_in(body, "program_from")? { binding.program_from = program_from; }
        if let Some(preview_from) = text_in(body, "preview_from")? { binding.preview_from = preview_from; }
        if binding.program_from.is_empty() && binding.preview_from.is_empty() { control.table.release(key, FOLLOWED); }
        if by_hand { control.table.report(key, HAND, 255, content, now, stale_after); }
        if binding == Binding::default() {
            control.bindings.remove(&key);
        } else if control.bindings.len() >= DISPLAYS && !control.bindings.contains_key(&key) {
            return Err(format!("{DISPLAYS} displays have a picture or follow a tally: forget one first"));
        } else {
            control.bindings.insert(key, binding);
        }
        return Ok(None);
    }
    if let Some(seconds) = number_in(body, "stale_seconds", 1, 3600)? {
        control.stale_seconds = seconds as u64;
        return Ok(None);
    }
    Err("give input, output, display, test or stale_seconds".into())
}

/// Takes the displays of one packet of input `place`.
fn take(control: &mut Control, place: usize, packet: &[u8], now: Instant) {
    let found: Vec<Display> = wbs_tsl::parse(packet);
    if found.is_empty() {
        return;
    }
    control.listening[place].packets += 1;
    let (priority, screen, stale_after) = (control.inputs[place].priority, control.inputs[place].screen, control.stale_after());
    // The last "every display" of each screen in this packet. Why: it covers the ones before it, and each one is a write
    // of every display.
    let mut every: HashMap<u16, usize> = HashMap::new();
    for (position, display) in found.iter().enumerate().filter(|(_, display)| display.index == u16::MAX) {
        every.insert(screen.unwrap_or(display.screen), position);
    }
    for (position, display) in found.into_iter().enumerate() {
        if display.index == u16::MAX && every.get(&screen.unwrap_or(display.screen)) != Some(&position) {
            continue;
        }
        // index 0xFFFF means every display
        let keys = if display.index == u16::MAX { control.table.keys().into_iter().filter(|key| key.0 == screen.unwrap_or(display.screen)).collect() } else { vec![(screen.unwrap_or(display.screen), display.index)] };
        let content = Content { left: display.left, middle: display.middle, right: display.right, brightness: display.brightness, text: display.text };
        for key in keys {
            control.table.report(key, place as u8 + 1, priority, content.clone(), now, stale_after);
        }
    }
}

/// Closes an input's listener and opens it again when the input is on.
fn open(place: usize) {
    let (input, generation) = {
        let mut control = lock();
        let listening = &mut control.listening[place];
        *listening = Listening { generation: listening.generation + 1, ..Listening::default() };
        let generation = listening.generation;
        (control.inputs[place].clone(), generation)
    };
    if !input.on {
        return;
    }
    let opened = if input.tcp { open_tcp(place, generation, &input) } else { open_udp(place, generation, &input) };
    let mut control = lock();
    match opened {
        Ok(port) => control.listening[place].port = port,
        Err(error) => {
            wbs_log::warn("tally", &format!("{}: {error}", input.name));
            control.listening[place].error = error;
        }
    }
}

/// Tells if the listener of this generation is still wanted.
fn wanted(place: usize, generation: u64) -> bool {
    lock().listening[place].generation == generation
}

/// Binds again for a moment when the port is still held by the listener that is ending.
fn bind_patiently<Socket>(bind: impl Fn() -> std::io::Result<Socket>) -> Result<Socket, String> {
    let start = Instant::now();
    loop {
        match bind() {
            Ok(socket) => return Ok(socket),
            Err(error) if start.elapsed() > LISTEN_WAIT * 3 => return Err(error.to_string()),
            Err(_) => std::thread::sleep(Duration::from_millis(50)),
        }
    }
}

fn open_udp(place: usize, generation: u64, input: &Input) -> Result<u16, String> {
    let socket = bind_patiently(|| UdpSocket::bind((input.address.as_str(), input.port)))?;
    socket.set_read_timeout(Some(LISTEN_WAIT)).map_err(|error| error.to_string())?;
    let port = socket.local_addr().map_err(|error| error.to_string())?.port();
    wbs_plugin::spawn_named("tally-tsl-in", move || {
        let mut buffer = [0u8; 4096];
        while wanted(place, generation) {
            if let Ok(length) = socket.recv(&mut buffer) {
                let mut control = lock();
                if control.listening[place].generation == generation {
                    take(&mut control, place, &buffer[..length], Instant::now());
                }
            }
        }
    });
    Ok(port)
}

fn open_tcp(place: usize, generation: u64, input: &Input) -> Result<u16, String> {
    let listener = bind_patiently(|| TcpListener::bind((input.address.as_str(), input.port)))?;
    listener.set_nonblocking(true).map_err(|error| error.to_string())?;
    let port = listener.local_addr().map_err(|error| error.to_string())?.port();
    wbs_plugin::spawn_named("tally-tsl-in", move || {
        let open_connections = Arc::new(AtomicUsize::new(0));
        // 1 when a connection was refused: one silent connection then closes
        let refused = Arc::new(AtomicUsize::new(0));
        while wanted(place, generation) {
            match listener.accept() {
                Ok((connection, _)) if open_connections.load(Ordering::Acquire) < CONNECTIONS => {
                    open_connections.fetch_add(1, Ordering::AcqRel);
                    let (open_connections, refused) = (open_connections.clone(), refused.clone());
                    wbs_plugin::spawn_named("tally-tsl-connection", move || {
                        read_connection(place, generation, connection, &refused);
                        open_connections.fetch_sub(1, Ordering::AcqRel);
                    });
                }
                // all the places are taken: the next silent connection closes, and the sender comes again
                Ok(_) => refused.store(1, Ordering::Release),
                Err(_) => std::thread::sleep(Duration::from_millis(50)),
            }
            let mut control = lock();
            if control.listening[place].generation == generation {
                control.listening[place].connections = open_connections.load(Ordering::Acquire);
            }
        }
    });
    Ok(port)
}

fn read_connection(place: usize, generation: u64, mut connection: TcpStream, refused: &AtomicUsize) {
    let _ = connection.set_nonblocking(false);
    let _ = connection.set_read_timeout(Some(LISTEN_WAIT));
    let (mut stream, mut buffer) = (Stream::default(), [0u8; 4096]);
    let mut heard = Instant::now();
    while wanted(place, generation) {
        if heard.elapsed() > SILENT && refused.swap(0, Ordering::AcqRel) > 0 {
            return;
        }
        match connection.read(&mut buffer) {
            Ok(0) => return,
            Ok(length) => {
                heard = Instant::now();
                for packet in stream.push(&buffer[..length]) {
                    take(&mut lock(), place, &packet, Instant::now());
                }
            }
            Err(error) if matches!(error.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut) => {}
            Err(_) => return,
        }
    }
}

/// GET /api/tally/tsl.
pub fn status() -> Value {
    reply(&lock(), Instant::now())
}

fn reply(control: &Control, now: Instant) -> Value {
    let stale_after = control.stale_after();
    let since_epoch = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    let displays: Map<String, Value> = control.table.keys().into_iter().filter_map(|key| control.table.shown(key, now, stale_after).map(|shown| {
        let binding = control.bindings.get(&key).cloned().unwrap_or_default();
        let source = match shown.source {
            HAND => "HAND".to_string(),
            FOLLOWED => "IS-07".to_string(),
            number => control.inputs.get(number as usize - 1).map_or_else(String::new, |input| input.name.clone()),
        };
        (key_text(key), json!({"screen": key.0, "index": key.1, "text": shown.content.text, "left": colour_name(shown.content.left), "text_lamp": colour_name(shown.content.middle), "right": colour_name(shown.content.right),
            "brightness": shown.content.brightness, "source": source, "stale": shown.stale, "heard": since_epoch.saturating_sub(shown.age).as_secs(),
            "picture": binding.picture, "program_from": binding.program_from, "preview_from": binding.preview_from}))
    })).collect();
    json!({
        "inputs": control.inputs.iter().zip(&control.listening).enumerate().map(|(number, (input, listening))| json!({"number": number + 1, "name": input.name, "on": input.on, "protocol": if input.tcp { "tcp" } else { "udp" },
            "port": if listening.port > 0 { listening.port } else { input.port }, "address": input.address, "priority": input.priority, "screen": input.screen.map_or(-1, i64::from),
            "packets": listening.packets, "error": listening.error, "connections": listening.connections})).collect::<Vec<_>>(),
        "outputs": control.routes.iter().zip(&control.routed).enumerate().map(|(number, (route, routed))| json!({"number": number + 1, "destination": route.destination, "address": route.address, "screen": route.screen,
            "receiver": route.receiver, "show": route.show.map_or_else(String::new, key_text), "sender": routed.sender, "display": routed.display.map_or_else(String::new, key_text), "sent": routed.sent, "error": routed.error})).collect::<Vec<_>>(),
        "displays": displays, "stale_seconds": control.stale_seconds, "dropped": control.table.dropped,
    })
}

/// POST /api/tally/tsl.
pub fn post(body: &Map<String, Value>) -> Result<Value, String> {
    let reopen = {
        let mut control = lock();
        let before = saved(&control);
        let reopen = apply(&mut control, body, Instant::now())?;
        let after = saved(&control);
        if after != before {
            let _ = std::fs::write(path(), after.to_string());
        }
        reopen
    };
    if let Some(place) = reopen {
        open(place);
    }
    tick(&mut Sockets::default(), &no_sender);
    Ok(status())
}

/// The parameters of one display. Why: "one IS-12 object for each display".
fn parameters_of(key: Key) -> Vec<Parameter> {
    let (screen, index) = key;
    let parameter_path = |field: &str| format!("tsl/{screen}/{index}/{field}");
    let label = |field: &str| format!("TSL {screen}.{index} · {field}");
    let pointer = |field: &str| format!("/displays/{screen}.{index}/{field}");
    let body = |field: &str| format!(r#"{{"display": "{screen}.{index}", "{field}": $v}}"#);
    let mut parameters = vec![
        Parameter::text(MODULE, parameter_path("text"), label("TEXT")).read(ROUTE, pointer("text")).write(ROUTE, body("text")).on_air(),
        Parameter::number(MODULE, parameter_path("brightness"), label("BRIGHTNESS"), 0.0, 3.0, "", 1.0).read(ROUTE, pointer("brightness")).write(ROUTE, body("brightness")).on_air(),
        Parameter::text(MODULE, parameter_path("source"), label("SOURCE")).read(ROUTE, pointer("source")),
        Parameter::boolean(MODULE, parameter_path("stale"), label("STALE")).read(ROUTE, pointer("stale")),
        Parameter::number(MODULE, parameter_path("heard"), label("LAST HEARD"), 0.0, 1e11, "s", 1.0).read(ROUTE, pointer("heard")),
    ];
    for (field, name) in [("left", "LEFT LAMP"), ("text_lamp", "TEXT LAMP"), ("right", "RIGHT LAMP")] {
        parameters.push(Parameter::options(MODULE, parameter_path(field), label(name), &["off", "red", "green", "amber"]).read(ROUTE, pointer(field)).write(ROUTE, body(field)).on_air());
    }
    parameters
}

/// The sockets of the routes.
#[derive(Default)]
pub struct Sockets {
    udp: Option<UdpSocket>,
    tcp: HashMap<String, TcpStream>,
    /// the last failed TCP connect to each
    tried: HashMap<String, Instant>,
    /// the senders of the receivers, and when they were read
    senders: HashMap<String, String>,
    senders_at: Option<Instant>,
}

impl Sockets {
    fn send(&mut self, to: &str, tcp: bool, bytes: &[u8]) -> Result<(), String> {
        if !tcp {
            if self.udp.is_none() {
                self.udp = Some(UdpSocket::bind("0.0.0.0:0").map_err(|error| error.to_string())?);
            }
            crate::refuse_send(to)?;
            return self.udp.as_ref().unwrap().send_to(bytes, to).map(|_| ()).map_err(|error| error.to_string());
        }
        if !self.tcp.contains_key(to) {
            if self.tried.get(to).is_some_and(|tried_at| tried_at.elapsed() < Duration::from_secs(5)) {
                return Err("not connected".into());
            }
            self.tried.insert(to.to_string(), Instant::now());
            let address = to.to_socket_addrs().map_err(|error| error.to_string())?.next().ok_or("no address")?;
            let stream = TcpStream::connect_timeout(&address, Duration::from_millis(300)).map_err(|error| error.to_string())?;
            let _ = stream.set_write_timeout(Some(Duration::from_millis(300)));
            self.tcp.insert(to.to_string(), stream);
        }
        self.tcp.get_mut(to).unwrap().write_all(bytes).map_err(|error| {
            self.tcp.remove(to);
            error.to_string()
        })
    }
}

/// No receiver is looked up. Why: a POST does not wait for the IS-04 rack; the loop does.
fn no_sender(_receiver: &str) -> Option<String> {
    None
}

/// The sender that an IS-04 receiver takes now.
pub fn sender_of(receiver: &str) -> Option<String> {
    let query = format!("kind=receivers&rows=1&open=receivers/{receiver}");
    let Some(Ok(wbs_plugin::Reply::Json(_, body))) = wbs_plugin::route_get("/api/is04", &query) else { return None };
    let answer: Value = serde_json::from_slice(&body).ok()?;
    Some(answer["open"]["json"]["subscription"]["sender_id"].as_str().unwrap_or("").to_string())
}

/// How often the receivers are asked again.
const SENDERS_AGAIN: Duration = Duration::from_millis(500);

/// One round: follows, ended tests, new displays, changed tallies, and the routes. `lookup` gives the sender of a
/// receiver (None: not known now, keep what was read before).
pub fn tick(sockets: &mut Sockets, lookup: &dyn Fn(&str) -> Option<String>) {
    let now = Instant::now();
    // the followed tallies are read without the lock: the store can be in another process
    let follows: Vec<(Key, Binding)> = lock().bindings.iter().filter(|(_, binding)| !binding.program_from.is_empty() || !binding.preview_from.is_empty()).map(|(key, binding)| (*key, binding.clone())).collect();
    let is_true = |tally: &str| !tally.is_empty() && wbs_tally::value(tally) == Some(Value::Bool(true));
    let lamps: Vec<(Key, Colour)> = follows.iter().map(|(key, binding)| (*key, if is_true(&binding.program_from) { Colour::Red } else if is_true(&binding.preview_from) { Colour::Green } else { Colour::Off })).collect();
    let receivers: Vec<String> = lock().routes.iter().filter(|route| route.destination > 0 && !route.receiver.is_empty()).map(|route| route.receiver.clone()).collect();
    if !receivers.is_empty() && sockets.senders_at.is_none_or(|read_at| read_at.elapsed() >= SENDERS_AGAIN) {
        let found: Vec<(String, String)> = receivers.iter().filter_map(|receiver| lookup(receiver).map(|sender| (receiver.clone(), sender))).collect();
        if !found.is_empty() {
            sockets.senders.extend(found);
            sockets.senders_at = Some(now);
        }
    }
    let mut new_displays = Vec::new();
    let mut tallies = Vec::new();
    let wanted_routes = {
        let mut control = lock();
        let stale_after = control.stale_after();
        for (key, lamp) in lamps {
            let mut content = control.table.shown(key, now, stale_after).map_or_else(|| Content { brightness: 3, text: key_text(key), ..Content::default() }, |shown| shown.content);
            (content.left, content.middle, content.right) = (lamp, lamp, lamp);
            control.table.report(key, FOLLOWED, 254, content, now, stale_after);
        }
        let ended: Vec<Key> = control.tests.iter().filter(|(_, until)| *until <= now).map(|(key, _)| *key).collect();
        control.tests.retain(|(_, until)| *until > now);
        for key in ended {
            control.table.release(key, HAND);
        }
        for key in control.table.keys() {
            if !control.declared.contains(&key) {
                // A display past the last place has no parameters and no tallies: each new one took places in the store
                // that every module shares, and it never gave them back.
                if control.declared.len() >= crate::display::DISPLAYS {
                    continue;
                }
                control.declared.insert(key);
                new_displays.push(key);
            }
            let Some(shown) = control.table.shown(key, now, stale_after) else { continue };
            for (field, value) in [("left", json!(colour_name(shown.content.left))), ("text_lamp", json!(colour_name(shown.content.middle))), ("right", json!(colour_name(shown.content.right))), ("text", json!(shown.content.text)), ("brightness", json!(shown.content.brightness)), ("stale", json!(shown.stale))] {
                let tally = format!("tsl/{}/{}/{field}", key.0, key.1);
                if control.written.get(&tally) != Some(&value) {
                    control.written.insert(tally.clone(), value.clone());
                    tallies.push((tally, format!("TSL {} · {}", key_text(key), field.to_uppercase().replace('_', " ")), value));
                }
            }
        }
        let mut wanted_routes = Vec::new();
        for place in 0..OUTPUTS {
            let route = control.routes[place].clone();
            if route.destination == 0 {
                continue;
            }
            let sender = sockets.senders.get(&route.receiver).cloned().unwrap_or_default();
            // the display of the picture that the receiver takes now; without a receiver, the chosen one
            let display = if route.receiver.is_empty() {
                route.show
            } else {
                control.bindings.iter().find(|(_, binding)| !sender.is_empty() && binding.picture == sender).map(|(key, _)| *key)
            };
            let content = display.and_then(|key| control.table.shown(key, now, stale_after)).map_or_else(Content::default, |shown| shown.content);
            control.routed[place].sender = sender;
            control.routed[place].display = display;
            wanted_routes.push((place, route, content));
        }
        wanted_routes
    };
    if !new_displays.is_empty() {
        wbs_plugin::params::declare(new_displays.into_iter().flat_map(parameters_of).collect());
    }
    for (tally, label, value) in tallies {
        wbs_tally::set(&tally, &label, "TSL", value, "tap");
    }
    for (place, route, content) in wanted_routes {
        let Some(destination) = crate::destination(route.destination) else { continue };
        if destination.host.is_empty() {
            continue;
        }
        let version_5 = destination.version == crate::master::Version::V5;
        let display = Display { version_5, screen: route.screen, index: route.address, left: content.left, middle: content.middle, right: content.right, brightness: content.brightness, text: content.text };
        let message = wbs_tsl::display_message(&display, route.screen, version_5).map(|message| if version_5 && destination.tcp { wbs_tsl::version_5_tcp(&message) } else { message });
        let due = message.as_ref().is_ok_and(|message| {
            let routed = &lock().routed[place];
            routed.last != *message || routed.at.is_none_or(|sent_at| sent_at.elapsed() >= Duration::from_secs(1))
        });
        let result = match &message {
            Ok(message) if due => sockets.send(&format!("{}:{}", destination.host, destination.port), destination.tcp, message),
            Ok(_) => continue,
            Err(error) => Err(error.clone()),
        };
        let mut control = lock();
        let routed = &mut control.routed[place];
        routed.at = Some(now);
        match result {
            Ok(()) => {
                routed.sent += 1;
                routed.error.clear();
                routed.last = message.unwrap_or_default();
            }
            Err(error) => routed.error = error,
        }
    }
}

/// Opens the inputs that are on. Why: at the start of the Tap.
pub fn start() {
    for place in 0..INPUTS {
        if lock().inputs[place].on {
            open(place);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(body: Value) -> Value {
        post(body.as_object().unwrap()).unwrap()
    }

    fn wait_for(what: impl Fn(&Value) -> bool) -> Value {
        for _ in 0..200 {
            tick(&mut Sockets::default(), &no_sender);
            let state = status();
            if what(&state) {
                return state;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("not reached: {}", status());
    }

    /// The whole way with real sockets: a test sender over UDP and TCP makes displays, which are IS-12 parameters and
    /// IS-07 tallies; a set of a parameter reaches a TSL receiver; a route follows the picture of a receiver.
    #[test]
    fn a_sender_makes_displays_and_a_set_reaches_a_receiver() {
        let state = set(json!({"input": 1, "address": "127.0.0.1", "port": 0, "on": true, "priority": 2}));
        let udp_port = state["inputs"][0]["port"].as_u64().unwrap() as u16;
        let state = set(json!({"input": 2, "address": "127.0.0.1", "port": 0, "protocol": "tcp", "screen": 3, "on": true}));
        let tcp_port = state["inputs"][1]["port"].as_u64().unwrap() as u16;
        let display = Display { version_5: true, screen: 1, index: 5, left: Colour::Red, middle: Colour::Off, right: Colour::Green, brightness: 3, text: "CAM 5".into() };
        let sender = UdpSocket::bind("127.0.0.1:0").unwrap();
        sender.send_to(&wbs_tsl::display_message(&display, 1, true).unwrap(), ("127.0.0.1", udp_port)).unwrap();
        let state = wait_for(|state| state["displays"]["1.5"]["text"] == "CAM 5");
        assert_eq!((state["displays"]["1.5"]["left"].as_str(), state["displays"]["1.5"]["right"].as_str(), state["displays"]["1.5"]["source"].as_str()), (Some("red"), Some("green"), Some("TSL IN 1")));
        let mut connection = TcpStream::connect(("127.0.0.1", tcp_port)).unwrap();
        connection.write_all(&wbs_tsl::version_5_tcp(&wbs_tsl::display_message(&display, 1, true).unwrap())).unwrap();
        wait_for(|state| state["displays"]["3.5"]["text"] == "CAM 5");
        tick(&mut Sockets::default(), &no_sender);
        assert_eq!(wbs_tally::value("tsl/1/5/left"), Some(json!("red")));
        assert_eq!(wbs_tally::value("tsl/1/5/text"), Some(json!("CAM 5")));
        let declared: Vec<String> = wbs_plugin::params::all().into_iter().map(|parameter| parameter.param.path.clone()).collect();
        assert!(["tsl/1/5/text", "tsl/1/5/left", "tsl/3/5/heard"].iter().all(|path| declared.iter().any(|found| found == path)));

        // out: a TSL receiver as destination 8, the route of address 9 showing the picture that "receiver-1" takes
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        receiver.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
        crate::post(json!({"dest": 8, "host": "127.0.0.1", "port": receiver.local_addr().unwrap().port(), "proto": "udp", "version": "5"}).as_object().unwrap()).unwrap();
        set(json!({"display": "1.5", "picture": "sender-b"}));
        set(json!({"output": 1, "destination": 8, "address": 9, "screen": 2, "receiver": "receiver-1"}));
        // what an IS-12 set of the parameter sends
        set(json!({"display": "1.5", "text": "BY IS-12"}));
        let mut sockets = Sockets::default();
        let receive = |sockets: &mut Sockets, taken: &str| {
            let taken = taken.to_string();
            tick(sockets, &move |_| Some(taken.clone()));
            let mut buffer = [0u8; 2048];
            let mut last = None;
            receiver.set_nonblocking(false).unwrap();
            while let Ok(length) = receiver.recv(&mut buffer) {
                last = wbs_tsl::parse(&buffer[..length]).pop();
                receiver.set_nonblocking(true).unwrap();
            }
            last.expect("a display arrives")
        };
        let arrived = receive(&mut sockets, "sender-b");
        assert_eq!((arrived.screen, arrived.index, arrived.text.as_str(), arrived.left), (2, 9, "BY IS-12", Colour::Red));
        // the route changes to another picture: the lamps of that place go out
        sockets.senders_at = None;
        std::thread::sleep(Duration::from_millis(20));
        let arrived = receive(&mut sockets, "sender-c");
        assert_eq!((arrived.text.as_str(), arrived.left), ("", Colour::Off));
        // Ever new displays: the tallies of the first ones stay, and no more than the limit are written.
        for round in 0..3u16 {
            let mut control = lock();
            for index in 0..400u16 {
                control.table.report((40 + round, index), 1, 1, Content::default(), Instant::now(), Duration::from_secs(60));
            }
            // the table makes room as a new input would: it forgets the displays of the round before
            drop(control);
            tick(&mut Sockets::default(), &no_sender);
            for index in 0..400u16 {
                lock().table.release((40 + round, index), 1);
            }
        }
        assert!(lock().declared.len() <= crate::display::DISPLAYS && lock().written.len() <= crate::display::DISPLAYS * 6, "{}", lock().written.len());

        // released by hand: the input's content again
        set(json!({"display": "1.5", "release": true}));
        assert_eq!(status()["displays"]["1.5"]["text"], "CAM 5");

        // an IS-07 tally drives the lamps
        set(json!({"display": "1.5", "program_from": "vmix/src/12/program"}));
        wbs_tally::set("vmix/src/12/program", "t", "t", json!(false), "tap");
        wait_for(|state| state["displays"]["1.5"]["left"] == "off" && state["displays"]["1.5"]["source"] == "IS-07");
        wbs_tally::set("vmix/src/12/program", "t", "t", json!(true), "tap");
        wait_for(|state| state["displays"]["1.5"]["left"] == "red");
        set(json!({"input": 1, "on": false}));
        set(json!({"input": 2, "on": false}));
        assert!(post(json!({"input": 9}).as_object().unwrap()).is_err());
        assert!(post(json!({"display": "1.5", "left": "blue"}).as_object().unwrap()).is_err());
    }

    /// Eight silent connections do not keep the ninth out: one of them closes, and the sender that comes again is heard.
    #[test]
    fn a_silent_connection_gives_its_place() {
        let state = set(json!({"input": 7, "address": "127.0.0.1", "port": 0, "protocol": "tcp", "on": true}));
        let port = state["inputs"][6]["port"].as_u64().unwrap() as u16;
        let _silent: Vec<TcpStream> = (0..CONNECTIONS).map(|_| TcpStream::connect(("127.0.0.1", port)).unwrap()).collect();
        let display = Display { version_5: true, screen: 70, index: 1, left: Colour::Red, middle: Colour::Off, right: Colour::Off, brightness: 3, text: "NINTH".into() };
        let bytes = wbs_tsl::version_5_tcp(&wbs_tsl::display_message(&display, 70, true).unwrap());
        let started = Instant::now();
        while status()["displays"]["70.1"]["text"] != "NINTH" {
            assert!(started.elapsed() < Duration::from_secs(10), "the ninth is never heard");
            if let Ok(mut connection) = TcpStream::connect(("127.0.0.1", port)) {
                let _ = connection.write_all(&bytes);
                std::thread::sleep(Duration::from_millis(200));
            }
        }
        set(json!({"input": 7, "on": false}));
    }

    #[test]
    fn the_last_word_for_every_display_counts_and_the_pictures_have_a_limit() {
        let mut control = Control::new();
        let (now, stale_after) = (Instant::now(), Duration::from_secs(60));
        for index in 0..3 {
            control.table.report((1, index), 1, 1, Content::default(), now, stale_after);
        }
        let display = |index: u16, left: Colour| Display { version_5: true, screen: 1, index, left, middle: Colour::Off, right: Colour::Off, brightness: 3, text: String::new() };
        // one packet with four displays: the head of the first, then each display after its own head of six bytes
        let messages = [display(u16::MAX, Colour::Red), display(1, Colour::Red), display(u16::MAX, Colour::Green), display(2, Colour::Red)].map(|display| wbs_tsl::display_message(&display, 1, true).unwrap());
        let mut packet = messages[0].clone();
        messages[1..].iter().for_each(|message| packet.extend_from_slice(&message[6..]));
        let length = (packet.len() - 2) as u16;
        packet[..2].copy_from_slice(&length.to_le_bytes());
        take(&mut control, 0, &packet, now);
        let left = |control: &Control, index: u16| control.table.shown((1, index), now, stale_after).unwrap().content.left;
        assert_eq!((left(&control, 0), left(&control, 1), left(&control, 2)), (Colour::Green, Colour::Green, Colour::Red));
        let mut bind = |index: usize| apply(&mut control, json!({"display": format!("2.{index}"), "picture": "a"}).as_object().unwrap(), now);
        assert!((0..DISPLAYS).all(|index| bind(index).is_ok()));
        assert!(bind(DISPLAYS).is_err() && bind(0).is_ok());
    }

    #[test]
    fn what_is_saved_is_restored() {
        let mut control = Control::new();
        for body in [json!({"input": 3, "on": true, "protocol": "tcp", "screen": 4, "priority": 9}), json!({"output": 2, "destination": 3, "address": 7, "show": "0.1"}), json!({"display": "0.1", "picture": "abc", "program_from": "a/b"})] {
            apply(&mut control, body.as_object().unwrap(), Instant::now()).unwrap();
        }
        let mut again = Control::new();
        restore(&mut again, &saved(&control));
        assert_eq!(saved(&again), saved(&control));
    }
}
