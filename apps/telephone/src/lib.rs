// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! M447 TELEPHONE: four SIP (Session Initiation Protocol) telephone lines in the console (XTM.WBSps.ca#266).
//!
//! Each line registers its own account with an exchange, takes and makes one call (up to three more callers ring
//! behind it), and has:
//! - a mono receive flow `wbs-telephone-<line>`: the caller through the caller chain (gain, high-pass, noise
//!   reduction, leveler, limiter), silent until ON AIR;
//! - four presets (presets.rs): the name, the send sources and the chains;
//! - a send: the sum of up to four chosen flows, through the M705E echo canceller and a limiter. A chosen flow whose
//!   signal path carries the line's own receive flow is left out, so the caller never hears themselves (mix-minus).
//!
//! A call is answered off air; ON AIR puts the caller on the receive flow; HOLD cuts both directions; DROP ends the
//! call. The lines and the audio run with no page open and register again after any failure.
//!
//! The model number M447 is a free number of the catalogue. The limits and what is not encrypted are stated in
//! utils/telephone/README.md. A line is plain unless it is set secure: then its signalling goes over TLS (Transport
//! Layer Security) with the exchange's certificate checked, its audio is encrypted, and it makes and takes no plain
//! call. Certificate authorities of one's own are trusted from `telephone-trusted-certificates.pem` (calls.rs).
//!
//! The password is written only to `telephone-accounts.json`, which only the user of the Tap can read; no reply, log
//! line or other file holds it.
//!
//! API (Application Programming Interface):
//! - GET /api/telephone (`status`).
//! - POST /api/telephone (`post`): {"line": 1 … 4} with any of {"exchange", "user", "password"} · {"label"} ·
//!   {"answer_by_itself"} · {"secure"} · {"longest_call_seconds"} · {"send": [flow ids]} · {"dial": number} · {"answer": true} ·
//!   {"drop": true} · {"hold"} · {"on_air"} · {"digits": keys} · {"store_preset": "A" … "D"} ·
//!   {"recall_preset": "A" … "D"}; or {"chain": a command of the Tap's inserts, with
//!   "slot": "caller1" … "send4"}.

pub mod audio;
pub mod calls;
mod plugin;
pub mod presets;
pub mod worker;

pub use plugin::params;
pub use plugin::plug;

use serde_json::{json, Map, Value};
use std::sync::{Mutex, MutexGuard, OnceLock};
use wbs_insert_dsp::{InsertChains, InsertSlot};
use wbs_telephone::Command;

/// The lines of the module.
pub const LINES: usize = 4;
/// The most send sources of one line.
pub const SOURCES: usize = 4;
/// The longest call, at most and by default, in seconds.
const LONGEST_CALL_SECONDS: u64 = 24 * 3600;
const DEFAULT_CALL_SECONDS: u64 = 4 * 3600;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Registration {
    #[default]
    Off,
    Registering,
    Registered,
    Failed,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Call {
    #[default]
    Idle,
    Ringing,
    Dialling,
    Connected,
}

/// What the operator sets for one line (the password apart).
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    /// host or host:port; empty: the line is off
    pub exchange: String,
    pub user: String,
    pub label: String,
    pub answer_by_itself: bool,
    /// encrypted signalling and audio, and no plain call; off: all plain, as a line was before this setting
    pub secure: bool,
    pub longest_call_seconds: u64,
    pub send: Vec<String>,
}

impl Default for Settings {
    fn default() -> Settings {
        Settings { exchange: String::new(), user: String::new(), label: String::new(), answer_by_itself: false, secure: false, longest_call_seconds: DEFAULT_CALL_SECONDS, send: Vec::new() }
    }
}

/// One line: its settings and what it does now.
#[derive(Clone, Debug, Default)]
pub struct LineState {
    pub settings: Settings,
    pub password: String,
    pub registration: Registration,
    pub call: Call,
    /// the codec of the call that is connected
    pub codec: Option<&'static str>,
    pub caller: String,
    /// the callers who ring behind the call, the next one first
    pub waiting: Vec<String>,
    pub presets: [Option<presets::Preset>; 4],
    pub on_air: bool,
    pub held: bool,
    pub error: String,
    pub last_end: String,
    /// the send sources left out because they carry this line's caller
    pub left_out: Vec<String>,
    /// why send sources are refused
    pub send_problems: Vec<String>,
    /// held peaks since the last GET
    pub caller_peak: f32,
    pub send_peak: f32,
}

impl LineState {
    /// Gives what is wrong with the line and with its send sources ("": nothing).
    pub fn shown_error(&self) -> String {
        std::iter::once(&self.error).chain(&self.send_problems).filter(|problem| !problem.is_empty()).cloned().collect::<Vec<_>>().join("; ")
    }
}

/// The one state.
pub struct State {
    pub lines: [LineState; LINES],
    pub chains: InsertChains,
}

pub fn caller_slot(index: usize) -> String {
    format!("caller{}", index + 1)
}

pub fn send_slot(index: usize) -> String {
    format!("send{}", index + 1)
}

impl Default for State {
    fn default() -> State {
        let slots: Vec<String> = (0..LINES).flat_map(|index| [caller_slot(index), send_slot(index)]).collect();
        let mut chains = InsertChains::new(&slots.iter().map(String::as_str).collect::<Vec<_>>());
        for index in 0..LINES {
            // gain, high-pass, noise reduction, leveler, limiter
            let mut high_pass = InsertSlot::new("M464V");
            if let Some(insert) = &mut high_pass {
                if let Some(settings) = json!({"type": "hp", "family": "bw", "slope": 12, "hz": 120.0}).as_object() {
                    let _ = insert.dsp.set(settings);
                }
            }
            chains.chains.insert(caller_slot(index), [InsertSlot::new("M425"), high_pass, InsertSlot::new("M466S"), InsertSlot::new("M406L"), InsertSlot::new("M466L")].into_iter().flatten().collect());
            chains.chains.insert(send_slot(index), [InsertSlot::new("AEC-1"), InsertSlot::new("M466L")].into_iter().flatten().collect());
        }
        State { lines: Default::default(), chains }
    }
}

/// True when the flow `source` carries the flow `own`: it is that flow, or `own` is on its signal path.
pub fn carries(source: &str, own: &str, upstream: &dyn Fn(&str) -> Vec<String>) -> bool {
    source == own || upstream(source).iter().any(|flow| flow == own)
}

/// Locks the state (read from the two files the first time).
pub fn lock() -> MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(load())).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The settings file and the file of the passwords: beside the Tap log.
fn settings_path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("telephone.json")
}

fn accounts_path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("telephone-accounts.json")
}

fn load() -> State {
    let mut state = State::default();
    let read = |path: std::path::PathBuf| -> Value { std::fs::read_to_string(path).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or(Value::Null) };
    let saved = read(settings_path());
    for (index, line) in state.lines.iter_mut().enumerate() {
        for (key, preset) in line.presets.iter_mut().enumerate() {
            *preset = presets::Preset::load(&saved["presets"][index][key]);
        }
    }
    for request in saved["lines"].as_array().into_iter().flatten().filter_map(Value::as_object) {
        if let Err(error) = apply(&mut state, request) {
            wbs_log::warn("telephone", &format!("telephone.json: {error}"));
        }
    }
    if saved["chains"].is_object() {
        state.chains.load(&saved["chains"]);
    }
    let accounts = read(accounts_path());
    for (index, line) in state.lines.iter_mut().enumerate() {
        line.password = accounts["passwords"][index].as_str().unwrap_or_default().to_string();
    }
    state
}

/// The settings of one line as the POST request that sets them; no password.
fn request_of(index: usize, settings: &Settings) -> Value {
    json!({"line": index + 1, "exchange": settings.exchange, "user": settings.user, "label": settings.label,
           "answer_by_itself": settings.answer_by_itself, "secure": settings.secure, "longest_call_seconds": settings.longest_call_seconds, "send": settings.send})
}

/// One save at a time, each with the state as it is then: the newest state is written last.
static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());

/// Writes the two files. A write error is logged and the lines run on.
///
/// Why it takes the lock itself: the audio thread waits for the lock, so it is given back before a file is written.
fn save() {
    let _one = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let (saved, passwords) = saved_state(&lock());
    for (path, text, private) in [(settings_path(), saved.to_string(), false), (accounts_path(), passwords.to_string(), true)] {
        let written = if private { wbs_common::guard::write_private(&path, &text) } else { std::fs::write(&path, &text) };
        if let Err(error) = written {
            wbs_log::warn("telephone", &format!("{} not written: {error}", path.display()));
        }
    }
}

/// Gives what the two files keep: the settings, and the passwords.
fn saved_state(state: &State) -> (Value, Value) {
    let saved = json!({"lines": state.lines.iter().enumerate().map(|(index, line)| request_of(index, &line.settings)).collect::<Vec<_>>(), "chains": state.chains.save(),
        "presets": state.lines.iter().map(|line| line.presets.iter().map(|preset| preset.as_ref().map(presets::Preset::save)).collect::<Vec<_>>()).collect::<Vec<_>>()});
    let passwords = json!({"passwords": state.lines.iter().map(|line| line.password.as_str()).collect::<Vec<_>>()});
    (saved, passwords)
}

/// What a request asks of the line's task, after the state is changed.
#[derive(Debug, Default, PartialEq)]
pub struct Orders {
    pub configure: bool,
    pub commands: Vec<Command>,
    pub digits: String,
    pub save: bool,
}

fn text<'value>(value: &'value Value, key: &str) -> Result<&'value str, String> {
    value.as_str().map(str::trim).ok_or(format!("{key} is a text"))
}

fn flag(value: &Value, key: &str) -> Result<bool, String> {
    value.as_bool().ok_or(format!("{key} is true or false"))
}

/// Changes one line by one request. Nothing changes when a part of the request is wrong.
fn apply(state: &mut State, request: &Map<String, Value>) -> Result<(usize, Orders), String> {
    let number = request.get("line").and_then(Value::as_u64).filter(|number| (1..=LINES as u64).contains(number)).ok_or("line is 1 to 4")?;
    let index = number as usize - 1;
    let mut line = state.lines[index].clone();
    let mut orders = Orders::default();
    let (mut store, mut recalled) = (None, None);
    for (key, value) in request {
        match key.as_str() {
            "line" => {}
            "exchange" | "user" => {
                let word = text(value, key)?;
                if word.len() > 200 || word.chars().any(|character| character.is_whitespace() || "<>;\"@/".contains(character)) {
                    return Err(format!("{key}: a host or a user name, with no spaces or separators"));
                }
                if key == "exchange" {
                    line.settings.exchange = word.to_string();
                } else {
                    line.settings.user = word.to_string();
                }
            }
            "password" => line.password = value.as_str().ok_or("password is a text")?.to_string(),
            "label" => line.settings.label = text(value, key)?.chars().take(24).collect(),
            "answer_by_itself" => line.settings.answer_by_itself = flag(value, key)?,
            "secure" => line.settings.secure = flag(value, key)?,
            "longest_call_seconds" => line.settings.longest_call_seconds = value.as_u64().ok_or("longest_call_seconds is a number")?.clamp(60, LONGEST_CALL_SECONDS),
            "send" => {
                let list = value.as_array().filter(|list| list.len() <= SOURCES).ok_or("send is a list of at most four flows")?;
                let mut send: Vec<String> = Vec::new();
                for entry in list {
                    let id = text(entry, "send")?.trim_start_matches("mxl:").to_string();
                    if !id.is_empty() && !send.contains(&id) {
                        send.push(id);
                    }
                }
                line.settings.send = send;
            }
            "store_preset" => store = Some(presets::place(value)?),
            "recall_preset" => {
                let preset = line.presets[presets::place(value)?].clone().ok_or("nothing is stored on that preset")?;
                line.settings.label = preset.label.clone();
                line.settings.send = preset.send.clone();
                recalled = Some(preset);
            }
            "dial" => {
                if line.call != Call::Idle {
                    return Err("the line is in use".into());
                }
                if line.registration == Registration::Off {
                    return Err("the line has no account".into());
                }
                let number = text(value, key)?.to_string();
                line.call = Call::Dialling;
                line.caller = number.clone();
                orders.commands.push(Command::Dial(number));
            }
            "answer" => {
                if flag(value, key)? {
                    if line.call != Call::Ringing {
                        return Err("nothing rings on this line".into());
                    }
                    orders.commands.push(Command::Answer);
                }
            }
            "drop" => {
                if flag(value, key)? {
                    orders.commands.push(Command::HangUp);
                }
            }
            "hold" => line.held = flag(value, key)?,
            "on_air" => {
                let on = flag(value, key)?;
                if on && line.call != Call::Connected {
                    return Err("there is no caller to put on air".into());
                }
                line.on_air = on;
                if on {
                    line.held = false;
                }
            }
            "digits" => {
                if line.call != Call::Connected {
                    return Err("keys sound only during a call".into());
                }
                orders.digits = text(value, key)?.chars().take(32).collect();
            }
            other => return Err(format!("unknown setting {other}")),
        }
    }
    let was = &state.lines[index];
    let account = |line: &LineState| (line.settings.exchange.clone(), line.settings.user.clone(), line.password.clone(), line.settings.longest_call_seconds, line.settings.secure);
    orders.configure = account(was) != account(&line);
    // told to the line as it runs: a change of this never drops a call
    if was.settings.answer_by_itself != line.settings.answer_by_itself && !orders.configure {
        orders.commands.push(Command::AnswerByItself(line.settings.answer_by_itself));
    }
    orders.save = orders.configure || was.settings != line.settings || store.is_some() || recalled.is_some();
    // every part of the request was good: the chains and the stored preset change with the line
    if let Some(preset) = recalled {
        preset.put_chains(&mut state.chains, index);
    }
    if let Some(place) = store {
        line.presets[place] = Some(presets::Preset::take(&line.settings.label, &line.settings.send, &state.chains, index));
    }
    state.lines[index] = line;
    Ok((index, orders))
}

/// Handles POST /api/telephone. Gives the new GET.
pub fn post(request: &Map<String, Value>) -> Result<Value, String> {
    if let Some(command) = request.get("chain").and_then(Value::as_object) {
        let change = lock().chains.post(command)?;
        save();
        wbs_log::information("telephone", &change);
    } else {
        let (index, orders) = {
            let mut state = lock();
            let done = apply(&mut state, request)?;
            worker::publish(&state);
            done
        };
        if orders.save {
            save();
        }
        if !orders.digits.is_empty() {
            worker::queues(index).keypad.press(&orders.digits);
        }
        if orders.configure {
            calls::order(index, calls::Order::Configure);
        }
        for command in orders.commands {
            calls::order(index, calls::Order::Call(command));
        }
    }
    Ok(status())
}

/// The level of a linear peak in decibels relative to full scale, rounded to 0.1 (−120 at silence).
fn decibels(peak: f32) -> f64 {
    if peak > 1e-6 { (200.0 * f64::from(peak).log10()).round() / 10.0 } else { -120.0 }
}

/// Gives GET /api/telephone. The peaks are those since the GET before.
pub fn status() -> Value {
    let mxl = wbs_plugin::services::mxl();
    let flows: Vec<Value> = mxl.flow_ids().into_iter().filter_map(|id| mxl.flow_information(&id)).map(|flow| json!({"id": flow.flow_id, "label": flow.label})).collect();
    // The audio thread waits for this lock: it is held for the copy only. The chains have no copy: they make their part.
    let (copy, chains) = {
        let mut state = lock();
        let copy = state.lines.clone();
        for line in &mut state.lines {
            (line.caller_peak, line.send_peak) = (0.0, 0.0);
        }
        (copy, state.chains.save())
    };
    let lines: Vec<Value> = copy
        .iter()
        .enumerate()
        .map(|(index, line)| {
            let settings = &line.settings;
            json!({
                "line": index + 1, "label": settings.label, "exchange": settings.exchange, "user": settings.user, "password_set": !line.password.is_empty(),
                "answer_by_itself": settings.answer_by_itself, "longest_call_seconds": settings.longest_call_seconds,
                "secure": settings.secure, "trusted_certificates": settings.secure && calls::trusted_certificates_path().is_file(),
                "send": settings.send, "left_out": line.left_out, "receive_flow": worker::receive_flow(index),
                "registration": match line.registration { Registration::Off => "off", Registration::Registering => "registering", Registration::Registered => "registered", Registration::Failed => "failed" },
                "call": match line.call { Call::Idle => "idle", Call::Ringing => "ringing", Call::Dialling => "dialling", Call::Connected => "connected" },
                "codec": line.codec, "caller": line.caller, "waiting": line.waiting,
                "presets": presets::KEYS.iter().zip(&line.presets).filter(|(_, preset)| preset.is_some()).map(|(&key, _)| key).collect::<Vec<_>>(), "on_air": line.on_air, "held": line.held, "error": line.shown_error(), "last_end": line.last_end,
                "caller_decibels": decibels(line.caller_peak), "send_decibels": decibels(line.send_peak),
            })
        })
        .collect();
    json!({"lines": lines, "chains": chains, "flows": flows})
}

/// The signal path of a receive flow: it comes from outside the Tap. Why: the AES67 transmitters print it in their
/// SDP (Session Description Protocol), and another line's mix-minus walks through it.
pub(crate) fn hop(flow: &str) -> Option<wbs_plugin::path::Hop> {
    let index = (0..LINES).find(|&index| worker::receive_flow(index) == flow)?;
    Some(wbs_plugin::path::Hop::new().origin(format!("telephone line {}", index + 1)).step("M447 TELEPHONE: caller chain, on air by the operator").control("/api/telephone"))
}

/// Gives one test at a time the one state of the lines.
#[cfg(test)]
pub(crate) fn alone() -> MutexGuard<'static, ()> {
    static ALONE: Mutex<()> = Mutex::new(());
    ALONE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn a_wrong_request_changes_nothing() {
        let mut state = State::default();
        for wrong in [json!({"line": 5}), json!({"line": 1, "user": "a b"}), json!({"line": 1, "label": "ANN", "on_air": true}), json!({"line": 1, "dial": "102"}), json!({"line": 1, "send": ["a", "b", "c", "d", "e"]}), json!({"line": 1, "mystery": 1})] {
            assert!(apply(&mut state, &request(wrong.clone())).is_err(), "{wrong}");
        }
        assert_eq!(state.lines[0].settings, Settings::default());
    }

    #[test]
    fn a_call_is_answered_off_air_and_the_saved_line_has_no_password() {
        let mut state = State::default();
        let (_, orders) = apply(&mut state, &request(json!({"line": 2, "exchange": "pbx.example", "user": "101", "password": "not-to-be-seen", "send": ["mxl:programme"]}))).unwrap();
        assert!(orders.configure && orders.save);
        let saved = request_of(1, &state.lines[1].settings);
        assert!(!saved.to_string().contains("not-to-be-seen"));
        let mut again = State::default();
        apply(&mut again, saved.as_object().unwrap()).unwrap();
        assert_eq!(again.lines[1].settings, state.lines[1].settings);
        assert_eq!(state.lines[1].settings.send, ["programme"]);

        calls::note(&mut state, 1, wbs_telephone::Event::Ringing { caller: "\"Ann\" <sip:102@pbx.example>;tag=1".into() });
        assert_eq!(state.lines[1].caller, "102");
        assert!(apply(&mut state, &request(json!({"line": 2, "on_air": true}))).is_err(), "not before the answer");
        assert_eq!(apply(&mut state, &request(json!({"line": 2, "answer": true}))).unwrap().1.commands, [Command::Answer]);
        calls::note(&mut state, 1, wbs_telephone::Event::Connected { codec: wbs_telephone::Codec::G722 });
        assert!(state.lines[1].call == Call::Connected && !state.lines[1].on_air);
        assert_eq!(state.lines[1].codec, Some("G.722"));
        apply(&mut state, &request(json!({"line": 2, "on_air": true}))).unwrap();
        calls::note(&mut state, 1, wbs_telephone::Event::Connected { codec: wbs_telephone::Codec::Opus(111) });
        assert_eq!((state.lines[1].codec, state.lines[1].on_air), (Some("Opus"), true), "a change of the codec takes no caller off air");
        apply(&mut state, &request(json!({"line": 2, "hold": true}))).unwrap();
        assert!(!worker::tally_values(&state).iter().any(|(path, _, on)| path == "2/on_air" && *on), "held is not on air");
        calls::note(&mut state, 1, wbs_telephone::Event::Ended("the far side hung up".into()));
        assert!(state.lines[1].call == Call::Idle && !state.lines[1].on_air && !state.lines[1].held);
        assert_eq!(state.lines[1].codec, None);
        for (law, name) in [(wbs_telephone::companding::Law::ALaw, "G.711 A-law"), (wbs_telephone::companding::Law::MuLaw, "G.711 mu-law")] {
            calls::note(&mut state, 1, wbs_telephone::Event::Connected { codec: wbs_telephone::Codec::G711(law) });
            assert_eq!(state.lines[1].codec, Some(name));
        }
    }

    #[test]
    fn a_preset_brings_back_name_sources_and_chains_and_drops_no_call() {
        let mut state = State::default();
        apply(&mut state, &request(json!({"line": 1, "exchange": "pbx.example", "user": "101", "label": "ANN", "send": ["programme"]}))).unwrap();
        state.chains.chains.get_mut("caller1").unwrap()[0].on = false;
        assert!(apply(&mut state, &request(json!({"line": 1, "recall_preset": "B"}))).is_err(), "nothing stored yet");
        assert!(apply(&mut state, &request(json!({"line": 1, "store_preset": "E"}))).is_err());
        assert!(apply(&mut state, &request(json!({"line": 1, "store_preset": "B"}))).unwrap().1.save);
        apply(&mut state, &request(json!({"line": 1, "label": "BOB", "send": [], "answer_by_itself": true}))).unwrap();
        state.chains.chains.get_mut("caller1").unwrap()[0].on = true;
        let (_, orders) = apply(&mut state, &request(json!({"line": 1, "recall_preset": "B"}))).unwrap();
        assert!(orders.save && !orders.configure && orders.commands.is_empty(), "{orders:?}");
        assert_eq!((state.lines[0].settings.label.as_str(), state.lines[0].settings.send.clone()), ("ANN", vec!["programme".to_string()]));
        assert!(!state.chains.chains["caller1"][0].on);
        assert_eq!(state.chains.chains["caller1"].len(), 5);
        let preset = state.lines[0].presets[1].clone().unwrap();
        assert_eq!(presets::Preset::load(&preset.save()), Some(preset));
    }

    #[test]
    fn a_line_is_plain_until_it_is_set_secure_and_then_starts_again() {
        let mut state = State::default();
        apply(&mut state, &request(json!({"line": 1, "exchange": "pbx.example", "user": "101"}))).unwrap();
        assert!(!state.lines[0].settings.secure, "a line of before this setting stays plain");
        assert!(apply(&mut state, &request(json!({"line": 1, "secure": "yes"}))).is_err());
        let (_, orders) = apply(&mut state, &request(json!({"line": 1, "secure": true}))).unwrap();
        assert!(orders.configure && orders.save, "the line registers again, over the encrypted connection");
        let saved = request_of(0, &state.lines[0].settings);
        assert_eq!(saved["secure"], json!(true));
        let mut again = State::default();
        apply(&mut again, saved.as_object().unwrap()).unwrap();
        assert!(again.lines[0].settings.secure, "the setting is there after a restart");
        // settings saved before this setting have no such key
        let mut old = State::default();
        apply(&mut old, &request(json!({"line": 1, "exchange": "pbx.example", "user": "101", "label": "", "answer_by_itself": false, "longest_call_seconds": 14400, "send": []}))).unwrap();
        assert!(!old.lines[0].settings.secure);
        assert_eq!(calls::exchange_address("pbx.example", false), ("pbx.example:5060".to_string(), "pbx.example".to_string()));
        assert_eq!(calls::exchange_address("pbx.example", true), ("pbx.example:5061".to_string(), "pbx.example".to_string()));
        assert_eq!(calls::exchange_address("pbx.example:5071", true), ("pbx.example:5071".to_string(), "pbx.example".to_string()));
    }

    #[test]
    fn answering_by_itself_is_changed_without_starting_the_line_again() {
        let mut state = State::default();
        apply(&mut state, &request(json!({"line": 1, "exchange": "pbx.example", "user": "101"}))).unwrap();
        let (_, orders) = apply(&mut state, &request(json!({"line": 1, "answer_by_itself": true}))).unwrap();
        assert!(!orders.configure && orders.save);
        assert_eq!(orders.commands, [Command::AnswerByItself(true)]);
    }

    #[test]
    fn callers_who_wait_are_named_and_shown_as_a_tally() {
        let mut state = State::default();
        calls::note(&mut state, 0, wbs_telephone::Event::Waiting { callers: vec!["<sip:102@pbx>".into(), "<sip:103@pbx>".into()] });
        assert_eq!(state.lines[0].waiting, ["102", "103"]);
        assert!(worker::tally_values(&state).iter().any(|(path, _, on)| path == "1/waiting" && *on));
    }

    #[test]
    fn a_source_that_carries_the_caller_is_found() {
        let upstream = |flow: &str| if flow == "programme" { vec!["wbs-telephone-1".to_string()] } else { Vec::new() };
        assert!(carries("wbs-telephone-1", "wbs-telephone-1", &upstream));
        assert!(carries("programme", "wbs-telephone-1", &upstream));
        assert!(!carries("programme", "wbs-telephone-2", &upstream) && !carries("music", "wbs-telephone-1", &upstream));
    }

    #[test]
    fn every_line_has_its_two_chains() {
        let state = State::default();
        for index in 0..LINES {
            assert_eq!(state.chains.chains[&caller_slot(index)].iter().map(|insert| insert.module).collect::<Vec<_>>(), ["M425", "M464V", "M466S", "M406L", "M466L"]);
            assert_eq!(state.chains.chains[&send_slot(index)].iter().map(|insert| insert.module).collect::<Vec<_>>(), ["AEC-1", "M466L"]);
        }
    }

    /// A save that waits for another one writes the state of the moment when its turn comes, so no older state goes over a
    /// newer one. Only the owner of the Tap reads the file of the passwords.
    #[test]
    fn a_save_that_waits_writes_the_newest_state_and_keeps_the_access_rights() {
        let _alone = alone();
        let settings = |label: &str, password: &str| request(json!({"line": 4, "label": label, "password": password}));
        post(&settings("FIRST", "word-1")).unwrap();
        let other_save = ONE_AT_A_TIME.lock().unwrap();
        let waiting = std::thread::spawn({
            let second = settings("SECOND", "word-2");
            move || post(&second).map(drop)
        });
        while lock().lines[3].settings.label != "SECOND" {
            std::thread::yield_now();
        }
        std::thread::sleep(std::time::Duration::from_millis(200)); // without a turn it would write now
        apply(&mut lock(), &settings("THIRD", "word-3")).unwrap();
        drop(other_save);
        waiting.join().unwrap().unwrap();

        let read = |path: std::path::PathBuf| std::fs::read_to_string(path).unwrap();
        let (saved, passwords): (Value, Value) = (serde_json::from_str(&read(settings_path())).unwrap(), serde_json::from_str(&read(accounts_path())).unwrap());
        assert_eq!((&saved["lines"][3]["label"], &passwords["passwords"][3]), (&json!("THIRD"), &json!("word-3")));
        assert!(!read(settings_path()).contains("word-"), "no password in the file of the settings");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(accounts_path()).unwrap().permissions().mode() & 0o777, 0o600);
        }
    }
}
