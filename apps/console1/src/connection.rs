// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MIDI (Musical Instrument Digital Interface) ports of the two units: the settings (which port the user picked),
//! their file console1.json, and the worker that attaches them.
//!
//! Why a separate file: the ports and the thread are the part that needs hardware.
//!
//! No port is picked at the start, and only a port with exactly the picked name is opened.

use crate::session::{json_of, Host, Session, UNITS};
use crate::Write;
use midir::{Ignore, MidiInput, MidiInputConnection, MidiOutput, MidiOutputConnection};
use serde_json::{json, Map as JsonObject, Value as Json};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// Our client name. Why the prefix: the MIDI layer (MIDI.WBSps.ca) takes each port that starts so as the Tap's own.
const CLIENT: &str = "WBS XTM MIDI Console 1";
/// Feedback and meters go to the units this often.
const TICK: Duration = Duration::from_millis(100);
/// The port lists are asked this often while a port is picked.
const SCAN: Duration = Duration::from_secs(2);

/// The ports that the user picked for one unit ("" for none).
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub(crate) struct Picked {
    pub input: String,
    pub output: String,
}

/// What the API (Application Programming Interface) and the worker share.
pub(crate) struct State {
    /// in the order of `UNITS`
    pub picked: [Picked; 2],
    /// the ports that are open now
    attached: [(bool, bool); 2],
    selected: Option<usize>,
    error: Option<String>,
}

pub(crate) fn state() -> MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(State { picked: load(), attached: [(false, false); 2], selected: None, error: None })).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn save_path() -> std::path::PathBuf {
    std::env::var("WBS_CONSOLE1_FILE").map(Into::into).unwrap_or_else(|_| wbs_log::log_path().with_file_name("console1.json"))
}

/// Gives the settings from JSON (JavaScript Object Notation); what is missing is not picked.
fn from_json(saved: &Json) -> [Picked; 2] {
    UNITS.map(|(_, unit)| {
        let named = |side: &str| saved[unit][side].as_str().unwrap_or_default().to_string();
        Picked { input: named("in"), output: named("out") }
    })
}

fn to_json(picked: &[Picked; 2]) -> Json {
    Json::Object(UNITS.iter().zip(picked).map(|((_, unit), ports)| (unit.to_string(), json!({"in": ports.input, "out": ports.output}))).collect())
}

fn load() -> [Picked; 2] {
    std::fs::read_to_string(save_path()).ok().and_then(|text| serde_json::from_str::<Json>(&text).ok()).map(|saved| from_json(&saved)).unwrap_or_default()
}

/// Gives the settings with a POST {"unit": "strip" | "fader", "in"?: name, "out"?: name} on them.
pub(crate) fn apply(picked: &[Picked; 2], request: &JsonObject<String, Json>) -> Result<[Picked; 2], String> {
    let unit = request.get("unit").and_then(Json::as_str).and_then(|wanted| UNITS.iter().position(|(_, unit)| *unit == wanted)).ok_or("unit: \"strip\" | \"fader\"")?;
    let mut changed = picked.clone();
    for (side, target) in [("in", &mut changed[unit].input), ("out", &mut changed[unit].output)] {
        if let Some(value) = request.get(side) {
            *target = value.as_str().ok_or(format!("{side}: a port's name, or \"\" for none"))?.to_string();
        }
    }
    Ok(changed)
}

/// Applies a POST and saves a change.
pub(crate) fn control(request: &JsonObject<String, Json>) -> Result<Json, String> {
    {
        let mut shared = state();
        let changed = apply(&shared.picked, request)?;
        if changed != shared.picked {
            std::fs::write(save_path(), to_json(&changed).to_string()).map_err(|error| format!("console1.json: {error}"))?;
            shared.picked = changed;
        }
    }
    Ok(status())
}

/// Gives the ports that the units are picked on, {"in": [names], "out": [names]}, for GET /api/console1/claimed.
///
/// Why: the MIDI (Musical Instrument Digital Interface) layer leaves these ports, so that one knob moves one target.
/// It asks often, so no port list of the computer is read here.
pub(crate) fn claimed() -> Json {
    claimed_of(&state().picked)
}

fn claimed_of(picked: &[Picked; 2]) -> Json {
    let names = |side: fn(&Picked) -> &String| picked.iter().map(side).filter(|name| !name.is_empty()).cloned().collect::<Vec<_>>();
    json!({"in": names(|ports| &ports.input), "out": names(|ports| &ports.output)})
}

/// Gives the port names of the computer that are not the Tap's own: (inputs, outputs).
fn port_names() -> (Vec<String>, Vec<String>) {
    let inputs = MidiInput::new(CLIENT).map(|client| client.ports().iter().filter_map(|port| client.port_name(port).ok()).filter(|name| !name.starts_with("WBS XTM MIDI")).collect()).unwrap_or_default();
    let outputs = MidiOutput::new(CLIENT).map(|client| client.ports().iter().filter_map(|port| client.port_name(port).ok()).filter(|name| !name.starts_with("WBS XTM MIDI")).collect()).unwrap_or_default();
    (inputs, outputs)
}

/// Gives the reply of GET /api/console1.
pub(crate) fn status() -> Json {
    let (inputs, outputs) = port_names();
    let shared = state();
    let mut reply = to_json(&shared.picked);
    for (place, (_, unit)) in UNITS.iter().enumerate() {
        reply[*unit]["attached"] = json!({"in": shared.attached[place].0, "out": shared.attached[place].1});
    }
    reply["selected"] = json!(shared.selected);
    reply["ins"] = json!(inputs);
    reply["outs"] = json!(outputs);
    reply["error"] = json!(shared.error);
    reply
}

/// One open port pair.
#[derive(Default)]
struct Link {
    picked: Picked,
    input: Option<MidiInputConnection<()>>,
    output: Option<MidiOutputConnection>,
}

fn open_input(name: &str, unit: usize, messages: Sender<(usize, Vec<u8>)>) -> Result<MidiInputConnection<()>, String> {
    let mut client = MidiInput::new(CLIENT).map_err(|error| error.to_string())?;
    client.ignore(Ignore::All);
    let port = client.ports().into_iter().find(|port| client.port_name(port).ok().as_deref() == Some(name)).ok_or(format!("{name}: not plugged in"))?;
    client.connect(&port, CLIENT, move |_, bytes, _| drop(messages.send((unit, bytes.to_vec()))), ()).map_err(|error| format!("{name}: {error}"))
}

fn open_output(name: &str) -> Result<MidiOutputConnection, String> {
    let client = MidiOutput::new(CLIENT).map_err(|error| error.to_string())?;
    let port = client.ports().into_iter().find(|port| client.port_name(port).ok().as_deref() == Some(name)).ok_or(format!("{name}: not plugged in"))?;
    client.connect(&port, CLIENT).map_err(|error| format!("{name}: {error}"))
}

/// Opens what is picked and there, and closes what was unpicked or unplugged. A unit whose ports changed gets all again.
fn attach(links: &mut [Link; 2], picked: &[Picked; 2], session: &mut Session, messages: &Sender<(usize, Vec<u8>)>) {
    let (inputs, outputs) = port_names();
    let mut problem = None;
    for (unit, (link, wanted)) in links.iter_mut().zip(picked).enumerate() {
        if link.picked != *wanted {
            *link = Link { picked: wanted.clone(), ..Link::default() };
        }
        if !inputs.contains(&wanted.input) {
            link.input = None;
        } else if link.input.is_none() {
            match open_input(&wanted.input, unit, messages.clone()) {
                Ok(connection) => {
                    link.input = Some(connection);
                    session.surfaces[unit].refresh();
                }
                Err(error) => problem = Some(error),
            }
        }
        if !outputs.contains(&wanted.output) {
            link.output = None;
        } else if link.output.is_none() {
            match open_output(&wanted.output) {
                Ok(connection) => {
                    link.output = Some(connection);
                    session.surfaces[unit].refresh();
                }
                Err(error) => problem = Some(error),
            }
        }
    }
    let mut shared = state();
    shared.attached = [0, 1].map(|unit| (links[unit].input.is_some(), links[unit].output.is_some()));
    if problem.is_some() {
        shared.error = problem;
    }
}

/// Gives the JSON of a GET path of the Tap (Null: nobody answers).
fn ask(path: &str) -> Json {
    wbs_plugin::route_get(path, "").as_ref().and_then(wbs_plugin::params::reply_value).unwrap_or(Json::Null)
}

/// Writes one parameter through the registry, as the client "console1" of the change log.
fn write(change: Write) {
    let who = wbs_plugin::rewindle::Who::named("console1");
    if let Err(error) = wbs_plugin::rewindle::as_client(who, || wbs_plugin::params::set(&change.path, &json_of(change.value))) {
        state().error = Some(format!("{}: {error}", change.path));
    }
}

/// The worker: it attaches the picked ports, writes what the units send and sends them what changed.
fn run(sender: Sender<(usize, Vec<u8>)>, receiver: Receiver<(usize, Vec<u8>)>) {
    let mut session = Session::new();
    let mut links: [Link; 2] = Default::default();
    let mut scanned: Option<Instant> = None;
    let mut fed = Instant::now();
    while !wbs_common::is_shutting_down() {
        let picked = state().picked.clone();
        let changed = links.iter().zip(&picked).any(|(link, wanted)| link.picked != *wanted);
        let wanted = picked.iter().any(|ports| *ports != Picked::default());
        if changed || (wanted && scanned.is_none_or(|at| at.elapsed() >= SCAN)) {
            attach(&mut links, &picked, &mut session, &sender);
            scanned = Some(Instant::now());
        }
        if links.iter().all(|link| link.input.is_none() && link.output.is_none()) {
            std::thread::sleep(TICK * 5);
            continue;
        }
        // a hand on a control: written at once
        if let Ok((unit, message)) = receiver.recv_timeout(TICK.saturating_sub(fed.elapsed())) {
            session.receive(unit, &message, &Host::new(ask), &mut write);
            state().selected = session.surfaces[0].selected();
        }
        if fed.elapsed() < TICK {
            continue;
        }
        fed = Instant::now();
        // the registry reads at its quick rate only while someone looks
        wbs_plugin::params::want();
        let tap = Host::new(ask);
        for (unit, link) in links.iter_mut().enumerate() {
            let Some(output) = link.output.as_mut() else { continue };
            for message in session.surfaces[unit].feedback(&tap) {
                if let Err(error) = output.send(&message) {
                    state().error = Some(format!("{}: {error}", link.picked.output));
                    link.output = None;
                    break;
                }
            }
        }
    }
}

/// Starts the worker, one time.
pub(crate) fn start() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if !STARTED.swap(true, Ordering::SeqCst) {
        let (sender, receiver) = std::sync::mpsc::channel();
        wbs_plugin::spawn_named("console1", move || run(sender, receiver));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_picked_ports_are_claimed_and_nothing_else() {
        assert_eq!(claimed_of(&Default::default()), json!({"in": [], "out": []}));
        let picked = [Picked { input: "Console 1".into(), output: String::new() }, Picked { input: "Fader".into(), output: "Fader".into() }];
        assert_eq!(claimed_of(&picked), json!({"in": ["Console 1", "Fader"], "out": ["Fader"]}));
    }

    #[test]
    fn no_port_is_picked_until_the_user_picks_one() {
        let nothing = from_json(&Json::Null);
        assert_eq!(nothing, <[Picked; 2]>::default());
        let request = json!({"unit": "fader", "in": "Fader 1", "out": "Fader 1"});
        let picked = apply(&nothing, request.as_object().unwrap()).unwrap();
        assert_eq!((picked[0].clone(), picked[1].input.as_str()), (Picked::default(), "Fader 1"));
        assert_eq!(from_json(&to_json(&picked)), picked);
        for bad in [json!({"in": "x"}), json!({"unit": "both"}), json!({"unit": "strip", "out": 3})] {
            assert!(apply(&nothing, bad.as_object().unwrap()).is_err(), "{bad}");
        }
    }
}
