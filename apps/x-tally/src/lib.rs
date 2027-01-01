// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! TALLY (MXL (Media eXchange Layer) VIDEO ▸ TALLY BUCKET, XTM.WBSps.ca#203): who is on air, to everything that lights.
//!
//! Modules:
//!   X738 TALLY MASTER  LIVE / REH, the source-to-lamp map (16 lamps), TEST ALL
//!   X739 TSL OUT       per destination (8): TSL (Television Systems Limited tally protocol) v3.1 / v5 key, UDP (User Datagram Protocol) / TCP (Transmission Control Protocol), address, host, port, ON lamp
//!   X749 TALLY LAMPS   lamp devices over sACN (Streaming Architecture for Control Networks) and MQTT (Message Queuing Telemetry Transport), health read back (lamps.rs)
//!   X748 TSL CONTROL   TSL taken in (8 inputs), each display an IS-12 object and IS-07 tallies, routes out (control.rs)
//!
//! Where the tally comes from: the VISION MIXER's tallies in the Tap's IS-07 store (and those of switchers outside the
//! console, `tally/external/src/<n>/…`, apps/x-blackmagic): (`vmix/src/<n>/program`,
//! `vmix/src/<n>/preview`, `vmix/src/<n>/name`; apps/x-vmix), read with `wbs_tally::value`, so the two plugins never
//! depend on each other and may run in separate processes. Where it goes:
//! - the Tap's IS-07 store: `tally/lamp/<n>/program`, `tally/lamp/<n>/preview` (boolean), `tally/lamp/<n>/colour`
//!   (off / red / green / amber), `tally/mode`;
//! - TSL UMD (Under-Monitor Display) v3.1 / v5.0 over UDP or TCP to each destination that is ON: at each change and once a second;
//! - the PTZ (Pan-Tilt-Zoom) cameras' keys: a lamp given a camera lights that camera's key red / green (`POST /api/ptz {tally}`); the
//!   lamp → camera map is kept in the STATEBASE (`tally.cams`; cams.rs, XTM.WBSps.ca#203),
//!   as are the lamp → source map (`tally.map`) and the destinations' names (`tally.names`).
//!
//! API (Application Programming Interface):
//! ```text
//! GET  /api/tally   {mode, test, map, cams, sources: [{n, name}], lamps: [{n, source, camera, name, colour}], `dests`: [{n, name, host,
//!                      port, `proto`, version, address, screen, on, sent, error}], vmix: boolean (the mixer's tallies are there)}
//! POST /api/tally   {mode: "live"|"reh"} | {test: boolean} | {test_lamp, on, holder?} (a held TEST of one lamp) | {lamp, source?, camera?} | {`dest`, name|host|port|`proto`|version|
//!                      address|screen|on}. The reply is the new GET. (camera: the PTZ camera the lamp lights, 0 none)
//! ```
//!
//! Files: control.rs (TSL CONTROL, /api/tally/tsl), display.rs (its table), master.rs (the rules, no I/O), utils/tsl (the TSL bytes, written and read), cams.rs (the PTZ lamps and their STATEBASE key),
//! plugin.rs (the host).

pub mod cams;
pub mod control;
mod display;
pub mod lamps;
mod master;
mod mqtt;
mod plugin;
mod walk;
pub use wbs_tsl as tsl;

pub use master::{CAMERAS, DESTINATIONS, LAMPS, SHOW_SLOTS, SOURCES};
pub use plugin::plug;

use master::{Destination, Lamp, Master, Version};
use serde_json::{json, Map, Value};
use std::io::Write as _;
use std::net::{TcpStream, ToSocketAddrs, UdpSocket};
use std::collections::{BTreeMap, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// What one destination did. Why: the ON lamp is lit only while packets go out without error.
#[derive(Clone, Debug, Default)]
struct Out {
    sent: u64,
    error: String,
}

/// Gives TSL OUT destination `number` (1 …). Why: the routes of TSL CONTROL send to the same destinations.
pub(crate) fn destination(number: usize) -> Option<Destination> {
    lock().master.destinations.get(number.checked_sub(1)?).cloned()
}

/// The shared state.
struct State {
    master: Master,
    out: [Out; DESTINATIONS],
    /// the lamps last sent, and when
    last: Vec<Lamp>,
    at: Option<Instant>,
    /// the mixer's tallies were found in the store
    vmix: bool,
    /// what each PTZ camera's key was last sent, and when all were last sent (cams.rs)
    ptz: BTreeMap<u32, cams::Lit>,
    ptz_at: Option<Instant>,
    /// a LIVE or REH key was passed to the shows: the lamps wait for these states to change, at most until this time
    hold: Option<(master::ShowStates, Instant)>,
    /// The lamps under a held TEST, by their number as text. Why: a TEST of one lamp ends by itself, and is never
    /// saved (wbs_tally::holds, XTM #449).
    tests: wbs_tally::holds::Holds,
}

/// The one state, from tally.json. Why: the API, the loop and the tallies share it.
fn lock() -> MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| {
        let master = std::fs::read_to_string(path()).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()).map(|saved| master::from_json(&saved)).unwrap_or_default();
        Mutex::new(State { master, out: Default::default(), last: Vec::new(), at: None, vmix: false, ptz: BTreeMap::new(), ptz_at: None, hold: None, tests: wbs_tally::holds::Holds::default() })
    })
    .lock()
    .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// tally.json beside the log.
fn path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("tally.json")
}

/// The mixer's tallies in the store: path to value. Why: one read of the store for each round. A read for each source and
/// name, each 100 milliseconds, was some hundred calls a second to the process that holds the store (Tap #38).
fn mixer_tallies() -> HashMap<String, Value> {
    let mut tallies = wbs_tally::values_under("vmix/src/");
    // switchers outside the console (the BLACKMAGIC plugin) write beside the vision mixer: on air in either is on air
    for (path, value) in wbs_tally::values_under("tally/external/src/") {
        let mixer_path = path.replacen("tally/external/", "vmix/", 1);
        let here = tallies.get(&mixer_path);
        let empty = here.is_none_or(|here| *here == json!(false) || here.as_str() == Some(""));
        if value == json!(true) || (empty && (value.is_string() && value != json!("") || here.is_none())) {
            tallies.insert(mixer_path, value);
        }
    }
    tallies
}

/// What is on air in the mixer's tallies: (programme, preset, found). Why: `lamps_now` colours the lamps from it.
fn on_air(mixer: &HashMap<String, Value>) -> (Vec<usize>, Vec<usize>, bool) {
    let (mut program, mut preview, mut found) = (Vec::new(), Vec::new(), false);
    for source in 1..=SOURCES {
        if let Some(value) = mixer.get(&format!("vmix/src/{source}/program")) {
            found = true;
            if *value == json!(true) {
                program.push(source);
            }
        }
        if mixer.get(&format!("vmix/src/{source}/preview")) == Some(&json!(true)) {
            preview.push(source);
        }
    }
    (program, preview, found)
}

/// The name of `source` in the mixer's tallies ("SRC n" when the mixer has none).
fn name_of(mixer: &HashMap<String, Value>, source: usize) -> String {
    mixer.get(&format!("vmix/src/{source}/name")).and_then(Value::as_str).map(str::to_string).unwrap_or_else(|| format!("SRC {source}"))
}

/// Gives the lamps now, with the held tests laid over them. Why: GET and the loop.
fn lamps_now(master: &Master, mixer: &HashMap<String, Value>, tested: &[usize]) -> (Vec<Lamp>, bool) {
    let (program, preview, found) = on_air(mixer);
    let mut lamps = master.lamps(&program, &preview, &|source| name_of(mixer, source));
    // a tested lamp shows what TEST ALL shows: red, amber in rehearsal. All that the lamp feeds follows.
    for number in tested {
        if let Some(lamp) = lamps.get_mut(number - 1) {
            lamp.colour = if master.rehearse[number - 1] { tsl::Colour::Amber } else { tsl::Colour::Red };
        }
    }
    (lamps, found)
}

/// Tells if the show of lamp `number` (1 …) is in REHEARSE. Why: the TEST of a lamp device that follows it is amber then.
pub(crate) fn rehearses(number: usize) -> bool {
    number.checked_sub(1).and_then(|index| lock().master.rehearse.get(index).copied()).unwrap_or(false)
}

/// Ends the lamp tests whose holds have passed, and gives the numbers of the lamps still under TEST.
fn tested_lamps(state: &mut State) -> Vec<usize> {
    state.tests.settle(Instant::now());
    state.tests.held().iter().filter_map(|number| number.parse().ok()).collect()
}

/// Holds or releases the TEST of one lamp: `{"test_lamp": 3, "on": true, "holder": "window-7c1f"}`.
///
/// Why not `{"lamp": 3, "test": true}`: that body turns TEST ALL on. The page repeats the hold each second; without a
/// holder (LOGIC, a control protocol) it lasts 10 seconds.
fn test_lamp(request: &Map<String, Value>) -> Result<(), String> {
    let number = request.get("test_lamp").and_then(Value::as_u64).filter(|number| (1..=LAMPS as u64).contains(number)).ok_or(format!("test_lamp: 1 … {LAMPS}"))?;
    let on = request.get("on").and_then(Value::as_bool).ok_or("on: true or false")?;
    let holder = request.get("holder").and_then(Value::as_str).unwrap_or(wbs_tally::holds::NOBODY);
    if holder.len() > 64 {
        return Err("holder: at most 64 characters".into());
    }
    let mut state = lock();
    let now = Instant::now();
    if on {
        state.tests.hold(&number.to_string(), holder, now, wbs_tally::holds::lasts_for(holder));
    } else {
        state.tests.release(&number.to_string(), holder, now);
    }
    state.at = None; // send at once
    Ok(())
}

/// GET /api/tally.
pub fn status() -> Value {
    let mixer = mixer_tallies();
    let (master, tested) = {
        let mut state = lock();
        (state.master.clone(), tested_lamps(&mut state))
    };
    let (lamps, found) = lamps_now(&master, &mixer, &tested);
    let state = lock();
    reply(&state, &lamps, found, &mixer)
}

fn reply(state: &State, lamps: &[Lamp], found: bool, mixer: &HashMap<String, Value>) -> Value {
    let master = &state.master;
    json!({
        "mode": if master.mode == master::Mode::Reh { "reh" } else { "live" }, "test": master.test, "map": master.map, "cams": master.cams, "shows": master.shows, "vmix": found,
        "sources": (1..=SOURCES).map(|number| json!({"n": number, "name": name_of(mixer, number)})).collect::<Vec<_>>(),
        "lamps": lamps.iter().enumerate().map(|(index, lamp)| json!({"n": index + 1, "source": lamp.source, "camera": master.cams[index], "show": master.shows[index], "name": lamp.name, "colour": lamp.colour.name(), "test": state.tests.active(&(index + 1).to_string())})).collect::<Vec<_>>(),
        "dests": master.destinations.iter().enumerate().map(|(index, destination)| json!({"n": index + 1, "name": destination.name, "host": destination.host, "port": destination.port,
            "proto": if destination.tcp { "tcp" } else { "udp" }, "version": if destination.version == Version::V31 { "3.1" } else { "5" },
            "address": destination.address, "screen": destination.screen, "on": destination.on, "sent": state.out[index].sent, "error": state.out[index].error,
            "ok": destination.on && state.out[index].error.is_empty() && state.out[index].sent > 0})).collect::<Vec<_>>(),
    })
}

/// How long the lamps wait for the shows after a LIVE or REH key went to them. Why: the store answers within some
/// hundred milliseconds; until then the lamps must not go back to the states from before the key.
const HOLD: Duration = Duration::from_millis(1500);

/// How long one read of the show states is used. Why: the store can be in another process (Tap #38).
const SHOW_STATES_AGE: Duration = Duration::from_millis(250);

/// Gives the states of the shows from the tally store, read at most each `SHOW_STATES_AGE`. None: the store does not
/// have them.
fn show_states() -> Option<master::ShowStates> {
    static LAST: Mutex<Option<(Instant, Option<master::ShowStates>)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((read_at, states)) = last.as_ref() {
        if read_at.elapsed() < SHOW_STATES_AGE {
            return states.clone();
        }
    }
    let states = master::ShowStates::from_store(&wbs_tally::values_under("shows/"));
    *last = Some((Instant::now(), states.clone()));
    states
}

/// Passes a LIVE or REH key to the shows that the lamps follow, and holds the lamps until the shows answer.
/// Gives true when the shows are known, so that the mode is theirs and not the master's.
fn pass_mode_to_shows(mode: master::Mode) -> bool {
    let Some(states) = show_states().filter(master::ShowStates::known) else { return false };
    let moves = lock().master.mode_moves(mode, &states);
    for (slot, state) in &moves {
        let body = json!({"action": "state", "slot": slot, "state": state});
        if !matches!(wbs_plugin::route_post("/api/shows", &body.to_string()), Some(Ok(_))) {
            wbs_log::warn("tally", &format!("the show in slot {slot} did not take {state}"));
        }
    }
    if !moves.is_empty() {
        lock().hold = Some((states, Instant::now() + HOLD));
    }
    true
}

/// Makes the master follow the shows, and keeps tally.json when that changed something. A REH that was saved before
/// the shows were in the Tap passes to the first shows once.
fn follow_shows() {
    let Some(states) = show_states() else { return };
    if !states.known() {
        return;
    }
    let (joined, mode) = {
        let state = lock();
        (state.master.shows_joined, state.master.mode)
    };
    if !joined {
        lock().master.shows_joined = true;
        if mode == master::Mode::Reh && states.console != "rehearse" {
            pass_mode_to_shows(master::Mode::Reh);
        }
        let _ = std::fs::write(path(), master::to_json(&lock().master).to_string());
        return;
    }
    let mut state = lock();
    if state.hold.as_ref().is_some_and(|(held, until)| *held == states && Instant::now() < *until) {
        return;
    }
    state.hold = None;
    if state.master.follow_shows(&states) {
        let _ = std::fs::write(path(), master::to_json(&state.master).to_string());
    }
}

/// POST /api/tally. Why: each key of the two faces, each parameter.
pub fn post(request: &Map<String, Value>) -> Result<Value, String> {
    if request.contains_key("test_lamp") {
        test_lamp(request)?;
        tick(&mut sender());
        return Ok(status());
    }
    let mut request = request.clone();
    let asked_mode = match request.get("mode").and_then(Value::as_str) {
        Some("live") => Some(master::Mode::Live),
        Some("reh") => Some(master::Mode::Reh),
        _ => None,
    };
    // the mode is the shows' while a show is declared: the key goes to them, and the master follows (XTM (Ward-Beck XTM console) #399)
    if asked_mode.is_some_and(pass_mode_to_shows) {
        request.remove("mode");
    }
    let request = &request;
    let kept = {
        let mut state = lock();
        let before = cams::body(&state.master);
        state.master.apply(request)?;
        let after = cams::body(&state.master);
        let kept = (after != before).then_some(after);
        let _ = std::fs::write(path(), master::to_json(&state.master).to_string());
        state.at = None; // send at once
        if let Some(number) = request.get("dest").and_then(Value::as_u64) {
            if let Some(output) = state.out.get_mut(number as usize - 1) {
                *output = Out::default();
            }
        }
        kept
    };
    if let Some(body) = kept {
        if !cams::save(&body) {
            wbs_log::warn("tally", "the lamp maps and names did not reach the STATEBASE");
        }
    }
    tick(&mut sender());
    Ok(status())
}

/// The sockets. Why: one UDP socket for all, one TCP stream per TCP destination, kept open.
#[derive(Default)]
pub struct Sender {
    udp: Option<UdpSocket>,
    tcp: [Option<(String, TcpStream)>; DESTINATIONS],
    /// the last failed TCP connect, so a dead host is tried every 5 seconds, not 10 times a second
    tried: [Option<Instant>; DESTINATIONS],
}

fn sender() -> MutexGuard<'static, Sender> {
    static SENDER: OnceLock<Mutex<Sender>> = OnceLock::new();
    SENDER.get_or_init(|| Mutex::new(Sender::default())).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The datagrams (or stream chunks) of a destination for these lamps. Why: `send_destination` sends them; the tests read them.
pub fn packets(destination: &Destination, lamps: &[Lamp]) -> Result<Vec<Vec<u8>>, String> {
    let displays: Vec<tsl::Umd> = lamps.iter().enumerate().map(|(index, lamp)| tsl::Umd { index: destination.address + index as u16, colour: lamp.colour, text: lamp.name.clone() }).collect();
    match destination.version {
        Version::V31 => displays.iter().map(|display| tsl::version_31_message(display, tsl::BRIGHT).map(|bytes| bytes.to_vec())).collect(),
        Version::V5 => Ok(tsl::version_5_packets(destination.screen, &displays, tsl::BRIGHT).into_iter().map(|packet| if destination.tcp { tsl::version_5_tcp(&packet) } else { packet }).collect()),
    }
}

/// Sends one destination's lamps. Gives the number of packets sent, or the error.
pub fn send_destination(index: usize, destination: &Destination, lamps: &[Lamp], sender: &mut Sender) -> Result<u64, String> {
    let outgoing = packets(destination, lamps)?;
    let to = format!("{}:{}", destination.host, destination.port);
    if destination.tcp {
        if sender.tcp[index].as_ref().is_some_and(|(connected_to, _)| *connected_to != to) {
            sender.tcp[index] = None;
        }
        if sender.tcp[index].is_none() {
            if sender.tried[index].is_some_and(|tried_at| tried_at.elapsed() < Duration::from_secs(5)) {
                return Err("not connected".into());
            }
            sender.tried[index] = Some(Instant::now());
            let address = to.to_socket_addrs().map_err(|error| error.to_string())?.next().ok_or("no address")?;
            let stream = TcpStream::connect_timeout(&address, Duration::from_millis(300)).map_err(|error| error.to_string())?;
            let _ = stream.set_write_timeout(Some(Duration::from_millis(300)));
            let _ = stream.set_nodelay(true);
            sender.tcp[index] = Some((to.clone(), stream));
        }
        let (_, stream) = sender.tcp[index].as_mut().unwrap();
        for packet in &outgoing {
            if let Err(error) = stream.write_all(packet) {
                sender.tcp[index] = None;
                return Err(error.to_string());
            }
        }
    } else {
        if sender.udp.is_none() {
            sender.udp = Some(UdpSocket::bind("0.0.0.0:0").map_err(|error| error.to_string())?);
        }
        refuse_send(&to)?;
        let socket = sender.udp.as_ref().unwrap();
        for packet in &outgoing {
            socket.send_to(packet, &to).map_err(|error| error.to_string())?;
        }
    }
    Ok(outgoing.len() as u64)
}

/// Gives an error when a packet to `to` (`host:port`) would leave by a local only adapter, such as Wi-Fi. Why: the send
/// gate of wbs-net takes an address; the name is looked up only on a machine with such an adapter.
pub(crate) fn refuse_send(to: &str) -> Result<(), String> {
    if !wbs_net::any_local_only() {
        return Ok(());
    }
    let address = to.to_socket_addrs().map_err(|error| error.to_string())?.next().ok_or("no address")?;
    wbs_net::refuse_send(address.ip()).map_or(Ok(()), Err)
}

/// How long unchanged lamps stay unsaid. Why: a store that started again gets them back within this time.
const PUBLISH_AGAIN: Duration = Duration::from_secs(2);

/// Tells if the lamps must go to the store: the mode or a colour changed, or `PUBLISH_AGAIN` has passed. Why: the store
/// is in another process; 49 calls each 100 milliseconds for unchanged lamps were the Tap's largest idle traffic (Tap #38).
fn publish_due(master: &Master, lamps: &[Lamp]) -> bool {
    static LAST: Mutex<Option<(Instant, master::Mode, Vec<tsl::Colour>)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let colours: Vec<tsl::Colour> = lamps.iter().map(|lamp| lamp.colour).collect();
    if last.as_ref().is_some_and(|(sent_at, mode, sent)| sent_at.elapsed() < PUBLISH_AGAIN && *mode == master.mode && *sent == colours) {
        return false;
    }
    *last = Some((Instant::now(), master.mode, colours));
    true
}

/// Publishes the lamps as IS-07 tallies (only the changes go out). Why: every lamp a tally (#185).
fn publish(master: &Master, lamps: &[Lamp]) {
    wbs_tally::set("tally/mode", "TALLY · MODE", "TALLY", json!(if master.mode == master::Mode::Reh { "reh" } else { "live" }), "tap");
    for (index, lamp) in lamps.iter().enumerate() {
        let number = index + 1;
        let red = matches!(lamp.colour, tsl::Colour::Red | tsl::Colour::Amber);
        wbs_tally::set(&format!("tally/lamp/{number}/program"), &format!("TALLY · LAMP {number} · PGM"), "TALLY", json!(red), "tap");
        wbs_tally::set(&format!("tally/lamp/{number}/preview"), &format!("TALLY · LAMP {number} · PVW"), "TALLY", json!(lamp.colour == tsl::Colour::Green), "tap");
        wbs_tally::set(&format!("tally/lamp/{number}/colour"), &format!("TALLY · LAMP {number}"), "TALLY", json!(lamp.colour.name()), "tap");
    }
}

/// The owner of the TSL (Television Systems Limited) outputs in the book of receipts.
const DESTINATIONS_OWNER: &str = "tally-tsl-out";

/// Gives the TSL outputs that are ON as receivers of the lamp colours. Their proof is `sent`: a TSL display never
/// answers, so it is never shown as received (XTM (Ward-Beck XTM console) issue 451).
fn destination_receivers(master: &Master, lamp_count: usize) -> Vec<wbs_tally::receipts::Receiver> {
    let paths: Vec<String> = (1..=lamp_count).map(|number| format!("tally/lamp/{number}/colour")).collect();
    master
        .destinations
        .iter()
        .enumerate()
        .filter(|(_, destination)| destination.on && !destination.host.is_empty())
        .map(|(index, destination)| wbs_tally::receipts::Receiver { name: format!("tsl-out-{}", index + 1), label: format!("TSL OUT {}", destination.name), can: wbs_tally::receipts::Proof::Sent, paths: paths.clone() })
        .collect()
}

/// Puts the picks and names kept in the STATEBASE into the master. Why: cams.rs restores them at the start.
pub(crate) fn restore_kept(statebase: &Value) {
    cams::apply_kept(statebase, &mut lock().master);
}

/// Sends the PTZ (Pan-Tilt-Zoom) cameras' keys what their lamps show: the changes, and all of them every `cams::RESEND`.
fn push_ptz(master: &Master, lamps: &[Lamp]) {
    let want = cams::wants(lamps, &master.cams);
    let (last, all) = {
        let state = lock();
        (state.ptz.clone(), state.ptz_at.is_none_or(|sent_at| sent_at.elapsed() >= cams::RESEND))
    };
    let send = cams::changes(&want, &last, all);
    if send.is_empty() {
        return;
    }
    for (camera, lit) in &send {
        cams::send(*camera, *lit);
    }
    let mut state = lock();
    state.ptz = want;
    if all {
        state.ptz_at = Some(Instant::now());
    }
}

/// One round: the lamps from the store, the tallies, and TSL to each destination that is ON when something changed
/// or a second has passed. Why: the loop and each POST call it.
fn tick(sockets: &mut Sender) {
    follow_shows();
    let (master, tested) = {
        let mut state = lock();
        (state.master.clone(), tested_lamps(&mut state))
    };
    let (lamps, found) = lamps_now(&master, &mixer_tallies(), &tested);
    if publish_due(&master, &lamps) {
        publish(&master, &lamps);
        // with the lamps, so at each change and each 2 seconds: a store that started later learns them
        wbs_tally::receipts::set_receivers(DESTINATIONS_OWNER, &destination_receivers(&master, lamps.len()));
    }
    push_ptz(&master, &lamps);
    let due = {
        let mut state = lock();
        state.vmix = found;
        let due = state.last != lamps || state.at.is_none_or(|sent_at| sent_at.elapsed() >= Duration::from_secs(1));
        if due {
            state.last = lamps.clone();
            state.at = Some(Instant::now());
        }
        due
    };
    if !due {
        return;
    }
    let results: Vec<(usize, Result<u64, String>)> = master.destinations.iter().enumerate().filter(|(_, destination)| destination.on && !destination.host.is_empty()).map(|(index, destination)| (index, send_destination(index, destination, &lamps, sockets))).collect();
    let mut state = lock();
    for (index, result) in results {
        match result {
            Ok(count) => {
                state.out[index].sent += count;
                state.out[index].error.clear();
            }
            Err(error) => {
                if state.out[index].error != error {
                    wbs_log::warn("tally", &format!("TSL {}: {error}", master.destinations[index].name));
                }
                state.out[index].error = error;
            }
        }
    }
}

static STARTED: AtomicBool = AtomicBool::new(false);

/// Starts the loop: every 100 milliseconds. Why: a cut must reach the cameras within a few frames.
pub fn start() {
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    cams::restore_later();
    wbs_plugin::spawn_named("tally-tsl", || loop {
        tick(&mut sender());
        std::thread::sleep(Duration::from_millis(100));
    });
    control::start();
    lamps::start();
    wbs_plugin::spawn_named("tally-tsl-control", || {
        let mut sockets = control::Sockets::default();
        loop {
            control::tick(&mut sockets, &control::sender_of);
            std::thread::sleep(Duration::from_millis(50));
        }
    });
}

/// The destinations as devices. Why: GET /api/plugins and BCP-008 show each TSL output and whether it works.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let state = lock();
    let mut devices = vec![wbs_plugin::Device {
        id: "tally-master".into(),
        label: "X738 TALLY MASTER".into(),
        kind: "tally".into(),
        on: state.vmix,
        endpoints: vec!["/api/tally".into()],
        extra: json!({"mode": if state.master.mode == master::Mode::Reh { "reh" } else { "live" }}),
        ..Default::default()
    }];
    for (index, destination) in state.master.destinations.iter().enumerate() {
        devices.push(wbs_plugin::Device {
            id: format!("tsl-{}", index + 1),
            label: format!("X739 TSL OUT {}", destination.name),
            kind: "tsl-sender".into(),
            on: destination.on && state.out[index].error.is_empty(),
            endpoints: vec![format!("/api/tally#dest{}", index + 1)],
            extra: json!({"to": format!("{}:{}", destination.host, destination.port), "proto": if destination.tcp { "tcp" } else { "udp" }, "version": if destination.version == Version::V31 { "3.1" } else { "5" }}),
            ..Default::default()
        });
    }
    devices
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read as _;
    use tsl::Colour;

    fn lamps() -> Vec<Lamp> {
        (0..LAMPS).map(|index| Lamp { source: index + 1, name: format!("CAM {}", index + 1), colour: if index == 0 { Colour::Red } else if index == 1 { Colour::Green } else { Colour::Off } }).collect()
    }

    /// A TSL output that is ON is a receiver of each lamp colour with the proof `sent`; one that is off or has no
    /// host is none. Why: a display that cannot answer is never shown as received.
    #[test]
    fn a_destination_that_is_on_is_a_receiver_that_only_gets_sent() {
        let mut master = Master::default();
        for destination in &mut master.destinations {
            destination.on = false;
        }
        master.destinations[1] = Destination { name: "MV".into(), host: "127.0.0.1".into(), port: 8900, tcp: false, version: Version::V5, address: 0, screen: 0, on: true };
        master.destinations[2] = Destination { name: "NONE".into(), host: String::new(), port: 8900, tcp: false, version: Version::V5, address: 0, screen: 0, on: true };
        let receivers = destination_receivers(&master, 2);
        assert_eq!(receivers.len(), 1);
        assert_eq!((receivers[0].name.as_str(), receivers[0].label.as_str(), receivers[0].can), ("tsl-out-2", "TSL OUT MV", wbs_tally::receipts::Proof::Sent));
        assert_eq!(receivers[0].paths, ["tally/lamp/1/colour", "tally/lamp/2/colour"]);
    }

    /// v5 over UDP: one datagram with 16 displays arrives, byte for byte the encoder's.
    #[test]
    fn udp_version_5_arrives() {
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        receiver.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let destination = Destination { name: "MV".into(), host: "127.0.0.1".into(), port: receiver.local_addr().unwrap().port(), tcp: false, version: Version::V5, address: 10, screen: 0, on: true };
        let mut sender = Sender::default();
        assert_eq!(send_destination(0, &destination, &lamps(), &mut sender).unwrap(), 1);
        let mut buffer = [0u8; 2048];
        let length = receiver.recv(&mut buffer).unwrap();
        assert_eq!(&buffer[..length], &packets(&destination, &lamps()).unwrap()[0][..]);
        // the first display: index 10, red on all three tallies at brightness 3, "CAM 1"
        assert_eq!(&buffer[6..17], &[10, 0, 0xD5, 0, 5, 0, b'C', b'A', b'M', b' ', b'1']);
    }

    /// v3.1 over UDP: 16 datagrams of 18 bytes, addresses from the base.
    #[test]
    fn udp_version_31_arrives() {
        let receiver = UdpSocket::bind("127.0.0.1:0").unwrap();
        receiver.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let destination = Destination { name: "CAMS".into(), host: "127.0.0.1".into(), port: receiver.local_addr().unwrap().port(), tcp: false, version: Version::V31, address: 4, screen: 0, on: true };
        let mut sender = Sender::default();
        assert_eq!(send_destination(0, &destination, &lamps(), &mut sender).unwrap(), 16);
        let mut buffer = [0u8; 64];
        let length = receiver.recv(&mut buffer).unwrap();
        assert_eq!(&buffer[..length], b"\x84\x31CAM 1           ");
        let length = receiver.recv(&mut buffer).unwrap();
        assert_eq!(&buffer[..2], &[0x85, 0x32]);
        assert_eq!(length, 18);
    }

    /// v5 over TCP: DLE STX framed.
    #[test]
    fn tcp_version_5_arrives() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let destination = Destination { name: "REPLAY".into(), host: "127.0.0.1".into(), port, tcp: true, version: Version::V5, address: 0, screen: 2, on: true };
        let expected = packets(&destination, &lamps()).unwrap()[0].clone();
        let handle = std::thread::spawn(move || {
            let (mut connection, _) = listener.accept().unwrap();
            let mut received = vec![0u8; expected.len()];
            connection.read_exact(&mut received).unwrap();
            assert_eq!(received, expected);
        });
        let mut sender = Sender::default();
        send_destination(0, &destination, &lamps(), &mut sender).unwrap();
        handle.join().unwrap();
        assert_eq!(&packets(&destination, &lamps()).unwrap()[0][..2], &[0xFE, 0x02]);
    }

    /// A held TEST of one lamp: red while held, and the real state is back at release, also when it changed meanwhile.
    /// Without a repeat it ends by itself (XTM #449).
    #[test]
    fn a_lamp_test_lies_over_the_real_state() {
        let mixer: HashMap<String, Value> = [("vmix/src/9/preview".to_string(), json!(true))].into_iter().collect();
        let mut master = Master::default();
        let (lamps, _) = lamps_now(&master, &mixer, &[9, 12]);
        assert_eq!((lamps[8].colour, lamps[11].colour, lamps[9].colour), (Colour::Red, Colour::Red, Colour::Off));
        assert_eq!(lamps_now(&master, &mixer, &[]).0[8].colour, Colour::Green, "the real state is back");
        master.rehearse[8] = true;
        assert_eq!(lamps_now(&master, &mixer, &[9]).0[8].colour, Colour::Amber, "nothing red in rehearsal");
        // through the API: lamp 14 is held, GET says so, the release ends it after the half second
        let held = post(json!({"test_lamp": 14, "on": true, "holder": "window-1"}).as_object().unwrap()).unwrap();
        assert_eq!((held["lamps"][13]["test"].as_bool(), held["lamps"][13]["colour"].as_str(), held["test"].as_bool()), (Some(true), Some("red"), Some(false)));
        assert_eq!(wbs_tally::value("tally/lamp/14/program"), Some(json!(true)), "all that the lamp feeds follows");
        std::thread::sleep(wbs_tally::holds::SHOWN_AT_LEAST);
        let released = post(json!({"test_lamp": 14, "on": false, "holder": "window-1"}).as_object().unwrap()).unwrap();
        assert_eq!((released["lamps"][13]["test"].as_bool(), released["lamps"][13]["colour"].as_str()), (Some(false), Some("off")));
        assert!(post(json!({"test_lamp": 17, "on": true}).as_object().unwrap()).is_err());
        assert!(post(json!({"test_lamp": 3}).as_object().unwrap()).is_err());
    }

    /// The lamps follow the mixer's tallies in the store; the IS-07 lamp tallies are set.
    #[test]
    fn lamps_follow_the_store() {
        wbs_tally::set("vmix/src/3/program", "t", "t", json!(true), "tap");
        wbs_tally::set("vmix/src/3/name", "t", "t", json!("JIB"), "tap");
        wbs_tally::set("vmix/src/4/preview", "t", "t", json!(true), "tap");
        let state = status();
        assert_eq!(state["lamps"][2]["colour"], "red");
        assert_eq!(state["lamps"][2]["name"], "JIB");
        assert_eq!(state["lamps"][3]["colour"], "green");
        assert_eq!(state["vmix"], true);
        tick(&mut Sender::default());
        assert_eq!(wbs_tally::value("tally/lamp/3/program"), Some(json!(true)));
        assert_eq!(wbs_tally::value("tally/lamp/4/colour"), Some(json!("green")));
        // a switcher outside the console adds to the mixer: its on-air source lights too, its "off" takes nothing away
        wbs_tally::set("tally/external/src/3/program", "t", "t", json!(false), "tap");
        wbs_tally::set("tally/external/src/6/program", "t", "t", json!(true), "tap");
        wbs_tally::set("tally/external/src/6/name", "t", "t", json!("REMOTE"), "tap");
        let state = status();
        assert_eq!((state["lamps"][2]["colour"].as_str(), state["lamps"][5]["colour"].as_str(), state["lamps"][5]["name"].as_str()), (Some("red"), Some("red"), Some("REMOTE")));
        wbs_tally::set("tally/external/src/6/program", "t", "t", json!(false), "tap");
    }
}
