// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! LOGIC: the XTM's block programs, run in the Tap.
//!
//! Why: the user asked for it (user, 2026-12-10: "a logic section that allows the user to see the
//! logic of the commands and the api and manipulate it … a SCRATCH canvas … flipping, looping … handle any IS-07 and
//! IS-12 parameter that comes in and generates them as well … midi receptions and midi creation for any parameter").
//! The design is in XTM.WBSps.ca/docs/LOGIC.md. The canvas (Blockly, with the Scratch look) is the XTM's. This crate
//! runs what the canvas saves, so a program works also when all browsers are closed.
//!
//! A program is {id, name, mode: off | simulate | armed, ws: Blockly's JSON}.
//! - SIMULATE runs each block on the live values and writes nothing. Each write gives a "would …" line in the log.
//! - ARMED writes.
//!
//! The Tap keeps the programs in logic.json beside the log. A program that is ARMED stays ARMED after a restart (it
//! is the logic of the plant), and the log says so.
//!
//! Events (a tick each 100 ms while a program is on; no tick while all programs are OFF):
//! - wbs_when_start
//! - wbs_when_every
//! - wbs_when_tally: the IS-07 tallies, with * patterns.
//! - wbs_when_midi
//! - wbs_when_is07: an IS-07 sender in the WILD list, or TALLY IN (the one outside source that the IS-07 module
//!   subscribes to).
//! - wbs_when_is12: a property of an IS-12 device, read through the IS-12 controller.
//! - wbs_when_panel: a control of the TOUCH PANEL BUILDER pressed, released or changed. The panel gives numbered
//!   events, so a short press is never lost.
//! - wbs_when_api: a value of the Tap's API (a GET path and a JSON pointer), read each 1 s while a program asks.
//!
//! Writes: the program's own tallies (the IS-07 sources logic/<program>/<name> on the IS-07 node), a POST to an /api
//! path, an IS-12 set, MIDI out. All writes stay in the process (wbs_plugin::route_get / route_post). These are the
//! same routes that the console's keys call.
//!
//! This file holds the programs' state, the modes and the API. Other files:
//! - store.rs: the programs in logic.json.
//! - routes.rs: the in-process calls to the Tap's routes.
//! - values.rs: the value helpers (truth, fields, patterns, pointers, IS-07 / IS-12 values).
//! - blocks.rs: the block interpreter and the script threads.
//! - events.rs: the tick and the MIDI events that start the scripts.
//! - midi.rs: the MIDI ports.
//! - plugin.rs: the plugin that connects the crate to the Tap host.
//!
//! API:
//! - GET  /api/logic[?since=rev]: {rev, programs, log (after since), fired (after since), midi, learned}
//! - POST /api/logic: {save: {id, name, ws}} | {mode: {id, mode}} | {delete: id} | {panic: true} | {fire: id}
//!   | {learn: true} (the next MIDI message comes back as `learned`)

mod blocks;
mod events;
pub mod midi;
mod plugin;
mod routes;
mod store;
mod values;
pub use plugin::plug;
pub use values::{matches, truth};

use blocks::fire;
use events::{active, on_midi, tick};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use store::{load, save};
use wbs_common::now_f64;

/// The time between two ticks. Why: the events react within 100 ms, and an idle Tap does no work between ticks.
const TICK: Duration = Duration::from_millis(100);
/// The most lines in the LOGIC log. Why: the log must not grow with no end.
const LOG_MAX: usize = 300;

/// The mode of a program: OFF, SIMULATE (runs, writes nothing) or ARMED (writes are real).
///
/// Why: the user must try a program on the live values before it writes to the plant.
#[derive(Clone, Debug, PartialEq)]
pub enum Mode {
    Off,
    Simulate,
    Armed,
}
impl Mode {
    /// Reads "off", "simulate" or "armed". Why: the POST and logic.json give the mode as a word.
    fn parse(s: &str) -> Option<Mode> {
        match s {
            "off" => Some(Mode::Off),
            "simulate" => Some(Mode::Simulate),
            "armed" => Some(Mode::Armed),
            _ => None,
        }
    }
    /// Gives the mode as a word. Why: GET /api/logic, logic.json and the log use the word.
    fn word(&self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::Simulate => "simulate",
            Mode::Armed => "armed",
        }
    }
}

/// One program: its id, its name, its mode and its Blockly workspace JSON (`ws`).
///
/// Why: the canvas saves a program in this form, and the interpreter runs its hat blocks.
#[derive(Clone, Debug)]
pub struct Program {
    pub id: String,
    pub name: String,
    pub mode: Mode,
    pub ws: Value,
}
impl Program {
    /// Gives the top blocks of the workspace (the hats and the loose blocks).
    ///
    /// Why: the events look for the hat blocks among the top blocks.
    fn tops(&self) -> Vec<Value> {
        self.ws.pointer("/blocks/blocks").and_then(|v| v.as_array()).cloned().unwrap_or_default()
    }
}

/// The state of LOGIC: the programs, the log, the blocks that fired, and what the events and the blocks read.
///
/// Why: the API, the tick, the MIDI callback and the script threads share this state through one mutex.
#[derive(Default)]
struct State {
    programs: Vec<Program>,
    /// The revision. It increases with each change, so that GET /api/logic?since=rev gives only what is new.
    rev: u64,
    log: VecDeque<Value>,
    /// The blocks that ran: (rev, program id, block id). The canvas makes them glow.
    fired: VecDeque<(u64, String, String)>,
    /// The program's own tallies, for each program.
    mine: HashMap<String, Map<String, Value>>,
    /// The run of each program. It increases when the mode changes, so that a waiting script of the old run stops.
    epoch: HashMap<String, u64>,
    /// The hats whose script runs now ("<program id>:<hat id>").
    running: HashSet<String>,
    /// The last value of each "edge" block.
    edge: HashMap<String, bool>,
    /// The time when each "held" block's input turned on.
    held: HashMap<String, Instant>,
    /// The time when each "when every" hat last fired.
    last_every: HashMap<String, Instant>,
    /// The IS-07 tallies that the events compare.
    tallies: BTreeMap<String, Value>,
    /// The IS-07 revision of the last read of the tallies.
    tally_rev: u64,
    /// The last value that each event saw.
    seen: HashMap<String, String>,
    /// The IS-12 devices that a running program reads, and their objects.
    is12: HashMap<String, Value>,
    /// The API paths that a running program reads, and their JSON.
    api: HashMap<String, Value>,
    /// The number of the last touch panel event read. None: the next read only takes the number, and fires nothing.
    panel_seq: Option<u64>,
    /// The value of each control of the touch panel, by its id. Read at each tick while a program has a panel block.
    panel: Map<String, Value>,
    /// The IS-07 senders in the WILD list.
    wild: Value,
    /// The TALLY IN source of the IS-07 module.
    rx: Value,
    /// MIDI LEARN waits for a message.
    learn: bool,
    learned: Option<Value>,
    ticks: u64,
}

/// Locks and gives the state. A poisoned lock still gives the state.
///
/// Why: all files of the crate read and write the state through this one call.
fn state() -> MutexGuard<'static, State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(State::default())).lock().unwrap_or_else(|e| e.into_inner())
}

/// Adds a line to the LOGIC log (max. 160 characters). An "error" or a "stop" also goes into the Tap's log.
///
/// Why: the face shows what each program did and would do. An error must also be in the Tap's log.
fn say(s: &mut State, program: &str, text: &str, kind: &str) {
    let text = &if text.chars().count() > 160 { format!("{}…", text.chars().take(160).collect::<String>()) } else { text.to_string() };
    s.rev += 1;
    let line = json!({"rev": s.rev, "t": now_f64(), "program": program, "text": text, "kind": kind});
    if kind == "error" || kind == "stop" {
        wbs_log::warn("logic", &format!("{program}: {text}"));
    }
    s.log.push_front(line);
    s.log.truncate(LOG_MAX);
}

/// Sets the mode of program `id`. A new mode starts a new run, clears what the events saw, and fires the
/// "when start" hats when the program is on.
///
/// Why: POST {mode}, {delete} and {panic} change modes. Each program starts from the values that are there now.
fn set_mode(id: &str, m: Mode) -> Result<(), String> {
    let p = {
        let mut s = state();
        let i = s.programs.iter().position(|p| p.id == id).ok_or(format!("no program {id}"))?;
        if s.programs[i].mode == m {
            return Ok(());
        }
        s.programs[i].mode = m.clone();
        *s.epoch.entry(id.to_string()).or_insert(0) += 1;
        let name = s.programs[i].name.clone();
        let text = match m {
            Mode::Off => "OFF",
            Mode::Simulate => "SIMULATE: runs, writes nothing",
            Mode::Armed => "ARMED: writes are real",
        };
        say(&mut s, &name, text, "fire");
        // Forget what the program's events saw, and its own tallies (a value that was only simulated was never
        // published). The program starts from what is there now.
        s.seen.retain(|k, _| !k.starts_with(&format!("{id}:")));
        s.mine.remove(id);
        save(&s);
        s.programs[i].clone()
    };
    if p.mode != Mode::Off {
        for hat in p.tops() {
            if hat["type"] == "wbs_when_start" {
                fire(&p, &hat, "started".into(), 0.0);
            }
        }
    }
    Ok(())
}

/// Does one POST /api/logic: save, mode, delete, panic, fire or learn.
///
/// Why: the XTM's LOGIC canvas saves, arms and fires the programs with this call.
pub fn control(o: &Map<String, Value>) -> Result<Value, String> {
    if let Some(p) = o.get("save") {
        let id = p["id"].as_str().filter(|s| !s.is_empty()).ok_or("save needs an id")?.to_string();
        let name = p["name"].as_str().unwrap_or("PROGRAM").trim().to_string();
        let mut s = state();
        match s.programs.iter_mut().find(|x| x.id == id) {
            Some(x) => {
                x.name = name;
                x.ws = p["ws"].clone();
            }
            None => s.programs.push(Program { id: id.clone(), name, mode: Mode::Off, ws: p["ws"].clone() }),
        }
        s.rev += 1;
        save(&s);
        return Ok(json!({"ok": true, "id": id, "rev": s.rev}));
    }
    if let Some(m) = o.get("mode") {
        let id = m["id"].as_str().ok_or("mode needs an id")?;
        let mode = Mode::parse(m["mode"].as_str().unwrap_or_default()).ok_or("mode is off | simulate | armed")?;
        set_mode(id, mode)?;
        return Ok(json!({"ok": true}));
    }
    if let Some(id) = o.get("delete").and_then(|v| v.as_str()) {
        set_mode(id, Mode::Off).ok();
        let mut s = state();
        s.programs.retain(|p| p.id != id);
        s.mine.remove(id);
        s.rev += 1;
        save(&s);
        return Ok(json!({"ok": true}));
    }
    if o.get("panic").map(truth).unwrap_or(false) {
        let ids: Vec<String> = state().programs.iter().map(|p| p.id.clone()).collect();
        for id in ids {
            set_mode(&id, Mode::Off).ok();
        }
        return Ok(json!({"ok": true}));
    }
    if let Some(id) = o.get("fire").and_then(|v| v.as_str()) {
        let p = state().programs.iter().find(|p| p.id == id).cloned().ok_or(format!("no program {id}"))?;
        if p.mode == Mode::Off {
            return Err(format!("{} is OFF", p.name));
        }
        for hat in p.tops() {
            if hat["type"] == "wbs_when_start" {
                fire(&p, &hat, "fired".into(), 0.0);
            }
        }
        return Ok(json!({"ok": true}));
    }
    if o.get("learn").map(truth).unwrap_or(false) {
        midi::listen(on_midi);
        let mut s = state();
        s.learn = true;
        s.learned = None;
        return Ok(json!({"ok": true, "learning": true}));
    }
    Err("send {save} | {mode} | {delete} | {panic} | {fire} | {learn}".into())
}

/// Gives GET /api/logic: the programs, the log lines and the fired blocks after `since`, the MIDI ports and MIDI
/// LEARN.
///
/// Why: the canvas polls this call. With `since`, the answer holds only what is new.
pub fn status(since: u64) -> Value {
    let s = state();
    let programs: Vec<Value> = s
        .programs
        .iter()
        .map(|p| json!({"id": p.id, "name": p.name, "mode": p.mode.word(), "ws": p.ws, "mine": s.mine.get(&p.id).cloned().unwrap_or_default()}))
        .collect();
    let log: Vec<Value> = s.log.iter().filter(|l| l["rev"].as_u64().unwrap_or(0) > since).cloned().collect();
    let fired: Vec<Value> = s.fired.iter().filter(|f| f.0 > since).map(|f| json!({"program": f.1, "block": f.2})).collect();
    let (rev, learning, learned) = (s.rev, s.learn, s.learned.clone());
    drop(s);
    json!({"rev": rev, "programs": programs, "log": log, "fired": fired, "midi": midi::status(), "learning": learning, "learned": learned})
}

/// Gives LOGIC's devices for GET /api/plugins: each program (on while SIMULATE or ARMED) and the MIDI client (the
/// ports that it has open).
///
/// Why: the plugins list shows each instance of each plugin. The call is fast: it reads the state under its lock
/// and the open ports, with no MIDI port scan.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let progs = state().programs.clone();
    devices_of(&progs, midi::open())
}

/// Makes the device list from the programs and the open MIDI ports. Why: a test can check it with no MIDI system.
fn devices_of(progs: &[Program], (ins, outs): (Vec<String>, Vec<String>)) -> Vec<wbs_plugin::Device> {
    let mut v: Vec<wbs_plugin::Device> = progs
        .iter()
        .map(|p| wbs_plugin::Device {
            id: p.id.clone(),
            label: p.name.clone(),
            kind: "logic-program".into(),
            on: p.mode != Mode::Off,
            writes: Vec::new(),
            reads: Vec::new(),
            endpoints: vec![format!("/api/logic#{}", p.id)],
            extra: json!({"mode": p.mode.word(), "blocks": p.tops().len()}),
        })
        .collect();
    v.push(wbs_plugin::Device {
        id: "midi".into(),
        label: "LOGIC MIDI".into(),
        kind: "midi-client".into(),
        on: !ins.is_empty() || !outs.is_empty(),
        writes: Vec::new(),
        reads: Vec::new(),
        endpoints: vec!["/api/logic#learn".into()],
        extra: json!({"in": ins, "out": outs}),
    });
    v
}

/// Starts LOGIC: it reads the programs from logic.json and starts the LOGIC thread. The thread ticks and listens to
/// MIDI while a program is on.
///
/// Why: the host calls it when the Tap starts. With no program on, the thread only sleeps (500 ms) and stops MIDI.
pub fn start() {
    load();
    std::thread::Builder::new()
        .name("logic".into())
        .spawn(|| {
            let mut last_ports = Instant::now() - Duration::from_secs(10);
            let mut listening = false;
            loop {
                let on = !active().is_empty();
                // A program that is on keeps the Tap awake with no page open (wbs_common::demand).
                wbs_common::demand::hold("logic", on);
                if on {
                    if last_ports.elapsed() > Duration::from_secs(5) {
                        last_ports = Instant::now();
                        midi::listen(on_midi);
                        listening = true;
                    }
                    tick();
                    std::thread::sleep(TICK);
                } else {
                    // Presses that came while no program was on must not fire later.
                    state().panel_seq = None;
                    if listening && !state().learn {
                        midi::quiet();
                        listening = false;
                    }
                    std::thread::sleep(Duration::from_millis(500));
                }
            }
        })
        .ok();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn devices_programs_and_midi() {
        let p = Program { id: "p1".into(), name: "GOAL HORN".into(), mode: Mode::Armed, ws: json!({"blocks": {"blocks": [{}]}}) };
        let d = devices_of(&[p], (vec!["X".into()], Vec::new()));
        assert_eq!(d.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["p1", "midi"]);
        assert!(d[0].on && d[1].on);
        assert_eq!((d[0].kind.as_str(), d[0].extra["mode"].as_str(), d[0].extra["blocks"].as_u64()), ("logic-program", Some("armed"), Some(1)));
        assert_eq!(d[0].endpoints, ["/api/logic#p1"]);
    }
}
