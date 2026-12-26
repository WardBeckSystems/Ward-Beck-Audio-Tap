// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The parameter registry (XTM (Ward-Beck XTM console) docs/LOGIC.md §5; product audit 2.1, XTM #28).
//!
//! Why: each Tap module declares its parameters one time, next to its routes. Four views read the one list:
//!
//! - the IS-07 tallies (booleans, numbers, words and enums with clean paths and labels, there before a page opens),
//! - the IS-12 properties (one object for each parameter in the device of the module),
//! - the API (Application Programming Interface) card of the XTM,
//! - the LOGIC palette.
//!
//! Why a separate file: the registry is one job. It is in the contract crate, so that all plugins can declare to it.
//!
//! A parameter has:
//!
//! - a stable path ("faders/3/level", lower case, no display words),
//! - the label of the console ("FADERS 3 · LEVEL"),
//! - its kind (boolean / number with range, unit and step / enum / text / action),
//! - where to read it (a GET path and a JSON (JavaScript Object Notation) pointer into its answer),
//! - how to set it (a POST path and a body template, `$v` is the value as JSON),
//! - `on_air` (it can take signal off air: LOGIC needs ARM to drive it).
//!
//! The registry reads the values itself (no page is necessary). It reads each GET path one time for each tick
//! (250 milliseconds while someone looks, else 2 seconds). It reads at once after a POST to a path that sets a parameter.
//!
//!   GET  /api/params[?since=rev][&module=name]  {rev, since, count, modules, "params": [{path, label, module, kind,
//!                                               "min"?, "max"?, unit?, step?, options?, get?, set?, on_air, value,
//!                                               rev}]}
//!                                               (?since: only the parameters whose value changed after rev)
//!   POST /api/params  {path, value}             Sets the value through its POST (a number is clamped, an enum is
//!                                               checked). {path} alone starts an action.
//!
//! Each value that a read changes goes into the change log (rewindle.rs), with the client of the POST before the read
//! (else "tap"). The first read of a value and a parameter that cannot be set are not logged: they cannot be undone.

#[path = "module_controls.rs"]
pub mod module_controls;

use crate::reply::{json_reply, loads_obj, qs_first, qs_int, Reply};
use crate::{Plugin, RouteResult};
use serde_json::{json, Map, Value};
use crate::rewindle::{self, Change, Who};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// The kind of a parameter. Why: the registry checks and formats each value by its kind.
#[derive(Clone, Debug, PartialEq)]
pub enum Kind {
    Bool,
    Number { min: f64, max: f64, unit: &'static str, step: f64 },
    Enum(Vec<String>),
    Text,
    /// a key that starts an action (no value)
    Action,
}

impl Kind {
    /// Gives the name of the kind for the JSON ("bool", "number" …). Why: the views show a control for each kind.
    pub fn name(&self) -> &'static str {
        match self {
            Kind::Bool => "bool",
            Kind::Number { .. } => "number",
            Kind::Enum(_) => "enum",
            Kind::Text => "text",
            Kind::Action => "action",
        }
    }
    /// Gives the range of a number, else None. Why: LOGIC and IS-12 show the limits.
    pub fn range(&self) -> Option<(f64, f64)> {
        match self {
            Kind::Number { min, max, .. } => Some((*min, *max)),
            _ => None,
        }
    }
}

/// One parameter. Why: a module declares each of its controls as one `Param`.
#[derive(Clone, Debug)]
pub struct Param {
    /// "faders/3/level": stable, lower case
    pub path: String,
    /// "FADERS 3 · LEVEL": the words of the console
    pub label: String,
    /// the plugin that owns it (its name(): "faders")
    pub module: &'static str,
    pub kind: Kind,
    /// GET path and JSON pointer ("/api/faders", "/channels/2/level_db")
    pub get: Option<(String, String)>,
    /// POST path and body template, `$v` = the value as JSON ("/api/faders", "{\"ch\": 3, \"level_db\": $v}")
    pub set: Option<(String, String)>,
    /// can take signal off air
    pub on_air: bool,
    /// a hold-to-talk key: on only while somebody holds it
    pub momentary: bool,
}

impl Param {
    /// Makes a parameter with no read, no write and not on air. Why: the public makers below call it.
    fn new(module: &'static str, path: impl Into<String>, label: impl Into<String>, kind: Kind) -> Param {
        Param { path: path.into(), label: label.into(), module, kind, get: None, set: None, on_air: false, momentary: false }
    }
    /// Makes a boolean parameter. Why: an on/off key.
    pub fn boolean(module: &'static str, path: impl Into<String>, label: impl Into<String>) -> Param {
        Param::new(module, path, label, Kind::Bool)
    }
    /// Makes a number parameter with its range, unit and step. Why: a level or a time.
    pub fn number(module: &'static str, path: impl Into<String>, label: impl Into<String>, minimum: f64, maximum: f64, unit: &'static str, step: f64) -> Param {
        Param::new(module, path, label, Kind::Number { min: minimum, max: maximum, unit, step })
    }
    /// Makes an enum parameter with its options. Why: a pick from a list.
    pub fn options(module: &'static str, path: impl Into<String>, label: impl Into<String>, options: &[&str]) -> Param {
        Param::new(module, path, label, Kind::Enum(options.iter().map(|option| option.to_string()).collect()))
    }
    /// Makes a text parameter. Why: a name or a label.
    pub fn text(module: &'static str, path: impl Into<String>, label: impl Into<String>) -> Param {
        Param::new(module, path, label, Kind::Text)
    }
    /// Makes an action parameter (no value). Why: a key that starts something.
    pub fn action(module: &'static str, path: impl Into<String>, label: impl Into<String>) -> Param {
        Param::new(module, path, label, Kind::Action)
    }
    /// Sets where to read the value: GET `path` at JSON `pointer`. Why: the registry reads it without a page.
    pub fn read(mut self, path: &str, pointer: impl Into<String>) -> Param {
        self.get = Some((path.into(), pointer.into()));
        self
    }
    /// Sets how to write the value: POST `path` with `body` (JSON text, `$v` is the value). Why: `set` uses it.
    pub fn write(mut self, path: &str, body: impl Into<String>) -> Param {
        self.set = Some((path.into(), body.into()));
        self
    }
    /// Marks the parameter as one that can take signal off air. Why: LOGIC needs ARM to drive it.
    pub fn on_air(mut self) -> Param {
        self.on_air = true;
        self
    }
    /// Marks a boolean parameter as a hold-to-talk key. Why: a control protocol that keeps a connection (Ember+)
    /// releases the key when the connection that holds it closes, so no microphone stays open.
    pub fn momentary(mut self) -> Param {
        self.momentary = true;
        self
    }

    /// Gives the value from the GET answer, in the form of this kind (a number to 0.01, an enum or text as words).
    /// Why: a small change in a float must not make a new revision.
    pub fn coerce(&self, value: &Value) -> Value {
        if value.is_null() {
            return Value::Null;
        }
        match &self.kind {
            Kind::Bool => json!(wbs_values::is_switched_on(value)),
            Kind::Number { .. } => match value.as_f64().or_else(|| value.as_bool().map(|boolean| boolean as u8 as f64)) {
                Some(number) if number.is_finite() => json!((number * 100.0).round() / 100.0),
                _ => Value::Null,
            },
            Kind::Enum(_) | Kind::Text => match value {
                Value::String(_) => value.clone(),
                Value::Array(_) | Value::Object(_) => Value::Null,
                other => json!(other.to_string()),
            },
            Kind::Action => Value::Null,
        }
    }

    /// Gives the POST path and the body that sets `value`. It checks the value against the kind, then puts it in the
    /// template. Why: `set` posts it to the module.
    pub fn body(&self, value: &Value) -> Result<(String, Value), String> {
        let (post, body_template) = self.set.as_ref().ok_or_else(|| format!("{} is read only", self.path))?;
        let encoded = match &self.kind {
            Kind::Bool => json!(wbs_values::is_switched_on(value)),
            Kind::Number { min, max, step, .. } => {
                let number = value
                    .as_f64()
                    .or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
                    .ok_or_else(|| format!("{} wants a number", self.path))?;
                let number = number.clamp(*min, *max);
                // A whole-number parameter (step 1 or more) sends a whole number, so that modules that read as_i64 / as_u64 accept it.
                if *step >= 1.0 { json!(number.round() as i64) } else { json!(number) }
            }
            Kind::Enum(options) => {
                let text = value.as_str().map(String::from).unwrap_or_else(|| value.to_string());
                if !options.contains(&text) {
                    return Err(format!("{} is one of {}", self.path, options.join(", ")));
                }
                json!(text)
            }
            Kind::Text => json!(value.as_str().map(String::from).unwrap_or_else(|| value.to_string())),
            Kind::Action => Value::Null,
        };
        let text = body_template.replace("$v", &encoded.to_string());
        let body: Value = serde_json::from_str(&text).map_err(|parse_error| format!("{}: body template: {parse_error}", self.path))?;
        Ok((post.clone(), body))
    }

    /// Gives the description of the parameter, with its value and revision. Why: GET /api/params lists it.
    pub fn json(&self, value: &Value, rev: u64) -> Value {
        let mut description = Map::new();
        description.insert("path".into(), json!(self.path));
        description.insert("label".into(), json!(self.label));
        description.insert("module".into(), json!(self.module));
        description.insert("kind".into(), json!(self.kind.name()));
        match &self.kind {
            Kind::Number { min, max, unit, step } => {
                description.insert("min".into(), json!(min));
                description.insert("max".into(), json!(max));
                description.insert("unit".into(), json!(unit));
                description.insert("step".into(), json!(step));
            }
            Kind::Enum(options) => {
                description.insert("options".into(), json!(options));
            }
            _ => {}
        }
        if let Some((get_path, pointer)) = &self.get {
            description.insert("get".into(), json!({"path": get_path, "pointer": pointer}));
        }
        if let Some((set_path, body)) = &self.set {
            description.insert("set".into(), json!({"path": set_path, "body": body}));
        }
        description.insert("on_air".into(), json!(self.on_air));
        // Only the hold-to-talk keys carry it: the description of each other parameter stays as it was.
        if self.momentary {
            description.insert("momentary".into(), json!(true));
        }
        description.insert("value".into(), value.clone());
        description.insert("rev".into(), json!(rev));
        Value::Object(description)
    }
}

/// A parameter as another module sees it: the parameter, its value, the revision of the last change.
/// Why: IS-07, IS-12 and the API card read the registry through it.
#[derive(Clone, Debug)]
pub struct Entry {
    pub param: Param,
    pub value: Value,
    pub rev: u64,
}

/// The registry state: the parameters, their values and revisions. Why: one lock holds it all.
#[derive(Default)]
struct Registry {
    parameters: Vec<Param>,
    index: HashMap<String, usize>,
    values: Vec<Value>,
    revisions: Vec<u64>,
    rev: u64,
    /// GET paths to read again at once (a POST went to a path that sets them), with the client of that POST
    poked: BTreeMap<String, Who>,
    /// the last time that someone looked (GET /api/params, an IS-07 / IS-12 listener)
    wanted: Option<Instant>,
}

/// The registry of another process, as a process of a split Tap sees it (docs/PROCESSES.md of the Tap): the host
/// gives these calls in each process except the one that holds the registry. `declare` and `declared_from` stay
/// local (the registry's process reads each process's declarations).
///
/// Why: IS-07, IS-12, ST 2138, SNMP (Simple Network Management Protocol), Ember+, RPC (Remote Procedure Call), Stream
/// Deck and MIDI (Musical Instrument Digital Interface) each run in their own process (user,
/// 2026-12-13: "each NMOS and each control should be a process there"), and they read and set every parameter.
#[derive(Clone, Copy)]
pub struct Remote {
    pub count: fn() -> usize,
    pub all: fn() -> Vec<Entry>,
    pub find: fn(&str) -> Option<Entry>,
    pub value: fn(&str) -> Value,
    pub since: fn(u64) -> (u64, Vec<Entry>),
    pub set: fn(&str, &Value) -> Result<Value, String>,
    pub want: fn(),
}

/// The calls of the host, when the registry is in another process. Why: the reads, `set` and `want` use them first.
static REMOTE: OnceLock<Remote> = OnceLock::new();

/// Gives the calls to the registry of another process (one time, by the host). Why: see `Remote`.
pub fn provide_remote(remote: Remote) {
    let _ = REMOTE.set(remote);
}

/// Locks the registry. Why: all functions of this file read or write it.
fn registry() -> MutexGuard<'static, Registry> {
    static REGISTRY: OnceLock<Mutex<Registry>> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(Registry::default())).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Declares the parameters of a module (at plug time). For a path declared two times, the first stays.
/// Why: each module calls it from its `plug()`.
pub fn declare(list: Vec<Param>) {
    let mut registry = registry();
    for parameter in list {
        if parameter.path.is_empty() || registry.index.contains_key(&parameter.path) {
            continue;
        }
        let parameter_index = registry.parameters.len();
        registry.index.insert(parameter.path.clone(), parameter_index);
        registry.parameters.push(parameter);
        registry.values.push(Value::Null);
        registry.revisions.push(0);
    }
}

/// Gives the declared parameters from index `from` on, as JSON (`Param::json` without a value), and the count.
///
/// Why: in a Tap of one process per rack, the rack that holds the registry reads the declarations of each other rack
/// (docs/PROCESSES.md). The list only grows, so `from` = the count already read gives only the new ones.
pub fn declared_from(from: usize) -> (usize, Vec<Value>) {
    let registry = registry();
    let list = registry.parameters.iter().skip(from).map(|parameter| parameter.json(&Value::Null, 0)).collect();
    (registry.parameters.len(), list)
}

/// Gives a `&'static str` for `text`, one leak for each different text. Why: a parameter that comes from another
/// process names its module and unit as `&'static str`, and the set of names is small.
fn intern(text: &str) -> &'static str {
    static NAMES: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
    let mut names = NAMES.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(interned) = names.get(text) {
        return interned;
    }
    let interned: &'static str = Box::leak(text.to_string().into_boxed_str());
    names.insert(interned);
    interned
}

impl Param {
    /// Makes a parameter from its JSON (`Param::json`). None when the JSON has no path or kind.
    /// Why: `declared_from` of another process gives its parameters as JSON.
    pub fn from_json(json: &Value) -> Option<Param> {
        let text_of = |key: &str| json.get(key).and_then(Value::as_str);
        let number_of = |key: &str| json.get(key).and_then(Value::as_f64).unwrap_or(0.0);
        let kind = match text_of("kind")? {
            "bool" => Kind::Bool,
            "number" => Kind::Number { min: number_of("min"), max: number_of("max"), unit: intern(text_of("unit").unwrap_or("")), step: number_of("step") },
            "enum" => Kind::Enum(
                json.get("options")
                    .and_then(Value::as_array)
                    .map(|options| options.iter().filter_map(|option| option.as_str().map(String::from)).collect())
                    .unwrap_or_default(),
            ),
            "text" => Kind::Text,
            "action" => Kind::Action,
            _ => return None,
        };
        let pair = |key: &str, field: &str| {
            json.get(key).and_then(|pair_object| Some((pair_object.get("path")?.as_str()?.to_string(), pair_object.get(field)?.as_str()?.to_string())))
        };
        Some(Param {
            path: text_of("path")?.to_string(),
            label: text_of("label").unwrap_or("").to_string(),
            module: intern(text_of("module").unwrap_or("")),
            kind,
            get: pair("get", "pointer"),
            set: pair("set", "body"),
            on_air: json.get("on_air").and_then(Value::as_bool).unwrap_or(false),
            momentary: json.get("momentary").and_then(Value::as_bool).unwrap_or(false),
        })
    }
}

/// Gives the number of declared parameters. Why: the reader thread starts only when there are some.
pub fn count() -> usize {
    if let Some(remote) = REMOTE.get() {
        return (remote.count)();
    }
    registry().parameters.len()
}

/// Gives each parameter with its value. Why: the IS-12 devices and the API card list them all.
pub fn all() -> Vec<Entry> {
    if let Some(remote) = REMOTE.get() {
        return (remote.all)();
    }
    let registry = registry();
    registry
        .parameters
        .iter()
        .enumerate()
        .map(|(parameter_index, parameter)| Entry {
            param: parameter.clone(),
            value: registry.values[parameter_index].clone(),
            rev: registry.revisions[parameter_index],
        })
        .collect()
}

/// Gives one parameter, or None. Why: `set` and the protocol plugins find a parameter by its path.
pub fn find(path: &str) -> Option<Entry> {
    if let Some(remote) = REMOTE.get() {
        return (remote.find)(path);
    }
    let registry = registry();
    let parameter_index = *registry.index.get(path)?;
    Some(Entry {
        param: registry.parameters[parameter_index].clone(),
        value: registry.values[parameter_index].clone(),
        rev: registry.revisions[parameter_index],
    })
}

/// Gives the current value of a parameter (Null: not read yet, or an action). Why: the answer of POST /api/params.
pub fn value(path: &str) -> Value {
    if let Some(remote) = REMOTE.get() {
        return (remote.value)(path);
    }
    let registry = registry();
    registry.index.get(path).map(|parameter_index| registry.values[*parameter_index].clone()).unwrap_or(Value::Null)
}

/// Gives the parameters a control protocol serves: the modules' only, never a protocol's own (crate::device_served).
/// Why: the user (2026-12-17): the protocols do not contain each other, "just the modules".
pub fn served() -> Vec<Entry> {
    all().into_iter().filter(|entry| crate::device_served(entry.param.module)).collect()
}

/// Gives the parameter at `path` when a control protocol serves it (served()).
pub fn find_served(path: &str) -> Option<Entry> {
    find(path).filter(|entry| crate::device_served(entry.param.module))
}

/// Gives the changes since `since` that a control protocol serves (served()).
pub fn since_served(since: u64) -> (u64, Vec<Entry>) {
    let (rev, list) = self::since(since);
    (rev, list.into_iter().filter(|entry| crate::device_served(entry.param.module)).collect())
}

/// Gives the revision of the registry and each parameter whose value changed after `since`.
/// Why: the IS-07 tallies send only the changes.
pub fn since(since: u64) -> (u64, Vec<Entry>) {
    if let Some(remote) = REMOTE.get() {
        return (remote.since)(since);
    }
    let registry = registry();
    let list = registry
        .parameters
        .iter()
        .enumerate()
        .filter(|(parameter_index, _)| registry.revisions[*parameter_index] > since)
        .map(|(parameter_index, parameter)| Entry {
            param: parameter.clone(),
            value: registry.values[parameter_index].clone(),
            rev: registry.revisions[parameter_index],
        })
        .collect();
    (registry.rev, list)
}

/// Takes a new revision of the registry for a change that is not a parameter (a statebase key in the change log).
/// Why: all changes in the log have revisions in one row, so that GET /api/params/history?since=rev misses none.
pub fn next_rev() -> u64 {
    let mut registry = registry();
    registry.rev += 1;
    registry.rev
}

/// Tells the registry that someone looks. It reads at the quick rate for the next 10 seconds.
/// Why: the values must be fresh only while someone shows them.
pub fn want() {
    if let Some(remote) = REMOTE.get() {
        return (remote.want)();
    }
    registry().wanted = Some(Instant::now());
}

/// True when the reader thread runs. Why: `touched` does nothing before the start.
static RUNNING: AtomicBool = AtomicBool::new(false);

/// Tells the registry that a POST went to `path` (route_post calls it). The registry reads again, at once, the
/// parameters that the path sets, and logs their changes as made by the client of this thread (rewindle::client).
/// Why: the views show a change at once, and the change log knows who made it.
pub fn touched(path: &str) {
    if !RUNNING.load(Ordering::Relaxed) {
        return;
    }
    let who = rewindle::client();
    let mut registry = registry();
    let gets: Vec<String> = registry
        .parameters
        .iter()
        .filter(|parameter| parameter.set.as_ref().is_some_and(|(set_path, _)| set_path == path))
        .filter_map(|parameter| parameter.get.as_ref().map(|get| get.0.clone()))
        .collect();
    registry.poked.extend(gets.into_iter().map(|get_path| (get_path, who.clone())));
}

/// Gives the answer of a route as JSON (None: no JSON, or an error status). Why: the registry reads values from it.
pub fn reply_value(result: &RouteResult) -> Option<Value> {
    match result {
        Ok(Reply::Json(status, body)) if *status < 400 => serde_json::from_slice(body).ok(),
        _ => None,
    }
}

/// Applies one GET answer: each parameter read from `get` takes its value. Gives the number of changed parameters.
/// Each change of a parameter that can be set goes into the change log as made by the client of a POST that poked
/// `get` and is not read yet, else by `who`.
/// Why: one GET can give the values of many parameters. A full read that is slow can read a change before the reader
/// takes the poke: the poke still names the client.
fn apply(get: &str, answer: &Value, who: &Who) -> usize {
    let mut registry = registry();
    let who = registry.poked.get(get).cloned().unwrap_or_else(|| who.clone());
    let mut changed = 0;
    let now = rewindle::now_milliseconds();
    let mut changes = Vec::new();
    for parameter_index in 0..registry.parameters.len() {
        let Some((get_path, pointer)) = &registry.parameters[parameter_index].get else { continue };
        if get_path != get {
            continue;
        }
        let value = registry.parameters[parameter_index].coerce(answer.pointer(pointer).unwrap_or(&Value::Null));
        if value != registry.values[parameter_index] {
            registry.rev += 1;
            let rev = registry.rev;
            let old = std::mem::replace(&mut registry.values[parameter_index], value.clone());
            registry.revisions[parameter_index] = rev;
            changed += 1;
            // The first read (Null before) and a parameter that cannot be set are not changes that one can undo.
            let parameter = &registry.parameters[parameter_index];
            if !old.is_null() && !value.is_null() && parameter.set.is_some() && parameter.kind != Kind::Action {
                changes.push(Change { rev, path: parameter.path.clone(), label: parameter.label.clone(), old, new: value, at: now, who: who.clone(), undone: false });
            }
        }
    }
    drop(registry);
    if !changes.is_empty() {
        let mut log = rewindle::log();
        for change in changes {
            log.push(change, now);
        }
    }
    changed
}

/// Reads each GET path one time (or only the paths in `only`). Gives the number of changed parameters.
/// A change on a path that a POST poked is logged as made by that POST's client, else by "tap".
/// Why: the reader thread, `set` and the tests call it.
pub fn refresh(only: Option<&BTreeSet<String>>) -> usize {
    // In a process without the registry, the registry's own process reads the values.
    if REMOTE.get().is_some() {
        return 0;
    }
    let whos = registry().poked.clone();
    read(only, &whos)
}

/// Reads each GET path one time (or only the paths in `only`), and tags its changes with the client in `whos`
/// (else "tap"). Gives the number of changed parameters. Why: `refresh`, the reader thread and `set` call it.
fn read(only: Option<&BTreeSet<String>>, whos: &BTreeMap<String, Who>) -> usize {
    let tap = Who::named("tap");
    let gets: BTreeSet<String> = {
        let registry = registry();
        registry
            .parameters
            .iter()
            .filter_map(|parameter| parameter.get.as_ref().map(|get| get.0.clone()))
            .filter(|get_path| only.is_none_or(|only_paths| only_paths.contains(get_path)))
            .collect()
    };
    let mut changed = 0;
    for get_path in gets {
        // The lock is not held while a module answers, because its GET can take its own locks.
        let answer = crate::plugins().into_iter().find_map(|plugin| plugin.get(&get_path, ""));
        if let Some(value) = answer.as_ref().and_then(reply_value) {
            changed += apply(&get_path, &value, whos.get(&get_path).unwrap_or(&tap));
        }
    }
    changed
}

/// Runs the reader thread: it reads all at once, then each 250 milliseconds while someone looks (else 2 seconds, and
/// none while the Tap sleeps). It reads a poked path in 50 milliseconds.
///
/// Why: the values must be ready before a page opens.
fn run() {
    read(None, &BTreeMap::new());
    let mut last = Instant::now();
    while !wbs_common::is_shutting_down() {
        std::thread::sleep(Duration::from_millis(50));
        let (poked, quick) = {
            let mut registry = registry();
            (std::mem::take(&mut registry.poked), registry.wanted.is_some_and(|wanted_at| wanted_at.elapsed() < Duration::from_secs(10)))
        };
        // The Tap sleeps (#36: nothing needs the Tap). Only a POST changes a value (a POST is a want, and pokes its
        // paths). Thus no full read until the Tap wakes, and a slower look.
        let paths: BTreeSet<String> = poked.keys().cloned().collect();
        if !wbs_common::demand::awake() {
            if !poked.is_empty() {
                read(Some(&paths), &poked);
            }
            std::thread::sleep(Duration::from_millis(250));
            continue;
        }
        let every = if quick { Duration::from_millis(250) } else { Duration::from_secs(2) };
        if last.elapsed() >= every {
            read(None, &poked);
            last = Instant::now();
        } else if !poked.is_empty() {
            read(Some(&paths), &poked);
        }
    }
}

/// Sets a parameter: it makes the body and POSTs it to the module. Gives the answer of the module.
/// Why: POST /api/params, LOGIC and the protocol plugins set any parameter by its path.
pub fn set(path: &str, value: &Value) -> Result<Value, String> {
    if let Some(remote) = REMOTE.get() {
        return (remote.set)(path, value);
    }
    let parameter = find(path).ok_or_else(|| format!("no parameter {path}"))?.param;
    let (post, body) = parameter.body(value)?;
    let result = crate::route_post(&post, &body.to_string()).ok_or_else(|| format!("{post}: nobody answers"))?;
    match &result {
        Ok(Reply::Json(status, answer_body)) if *status >= 400 => {
            let answer: Value = serde_json::from_slice(answer_body).unwrap_or(Value::Null);
            Err(answer["error"].as_str().map(String::from).unwrap_or_else(|| format!("{post}: HTTP {status}")))
        }
        Ok(_) => {
            // Read back at once, so that the answer (and each view) has the new value. The change is the caller's.
            if let Some((get_path, _)) = &parameter.get {
                read(Some(&BTreeSet::from([get_path.clone()])), &BTreeMap::from([(get_path.clone(), rewindle::client())]));
            }
            Ok(reply_value(&result).unwrap_or(json!({"ok": true})))
        }
        Err(failure) => Err(failure.clone()),
    }
}

/// Answers GET /api/params[?since=rev][&module=m][&path=a,b][&limit=n&from=i][&mirror=1].
///
/// `path`: only the parameters under one of these paths (faders/1 gives faders/1/level, not faders/10/level). Why: the
/// circuit board of a module (XTM #165) reads the settings of its one device; the module's whole list is 1 MB for FADERS.
///
/// With `limit` (at most 500), the list comes in pages in the registry's order: `more` is the `from` of the next page, or
/// null when all came. `rev` stays the registry's revision when the first page was asked, so a client asks
/// ?since=<that rev> after the last page and misses nothing. Without `limit`: the whole list, as before.
///
/// Why: the API card and LOGIC read the list. The whole list is 2.5 MB (XTM #42); LOGIC reads it in pages.
pub fn status(query: &str) -> Result<Value, String> {
    let since_rev = qs_int(query, "since", 0)?.max(0) as u64;
    let module = qs_first(query, "module");
    let under = qs_first(query, "path");
    let limit = qs_int(query, "limit", 0)?.max(0) as usize;
    let from = qs_int(query, "from", 0)?.max(0) as usize;
    // The delta of a mirror (?since=rev&mirror=1) is another process keeping itself in step (host racks/params.rs,
    // each 250 milliseconds), not someone looking: it is no want. Why: the IS-07 parameter loop syncs its mirror for ever, so each
    // delta held the registry at its quick rate, a full read of every module's GET (signal presence, engine …) 4 times
    // a second on an idle Tap (Ward-Beck-Audio-Tap#38). A mirror with a listener asks with its own want (GET ?limit=1).
    // Any other delta (the XTM's LOGIC reads ?since=rev while it shows) still wants the quick rate.
    if qs_first(query, "mirror").is_none() {
        want();
    }
    let registry = registry();
    let mut modules: Vec<&str> = registry.parameters.iter().map(|parameter| parameter.module).collect();
    modules.dedup();
    let page = if limit == 0 { usize::MAX } else { limit.min(PAGE_MAXIMUM) };
    let mut more = Value::Null;
    let mut list: Vec<Value> = Vec::new();
    for (parameter_index, parameter) in registry.parameters.iter().enumerate().skip(from) {
        // ?since=0 (or none): every parameter, also one not read yet (an action, a rack module not made yet)
        if !((since_rev == 0 || registry.revisions[parameter_index] > since_rev) && module.as_deref().is_none_or(|module_name| module_name == parameter.module)) {
            continue;
        }
        if under.as_deref().is_some_and(|under_list| {
            !under_list.split(',').any(|prefix| !prefix.is_empty() && parameter.path.strip_prefix(prefix).is_some_and(|rest| rest.starts_with('/')))
        }) {
            continue;
        }
        if list.len() == page {
            more = json!(parameter_index);
            break;
        }
        list.push(parameter.json(&registry.values[parameter_index], registry.revisions[parameter_index]));
    }
    Ok(json!({"rev": registry.rev, "since": since_rev, "count": registry.parameters.len(), "modules": modules, "params": list, "more": more}))
}

/// The most parameters in one page of GET /api/params?limit=n. Why: a page stays well under the flow's 256 kibibytes.
const PAGE_MAXIMUM: usize = 500;

/// The routes of the registry (/api/params, /api/plugins). It is first in the list of the host.
/// Why: the registry is in the contract crate, not in a plugin, so it plugs itself in.
pub(crate) struct ParameterService;

impl Plugin for ParameterService {
    fn name(&self) -> &'static str {
        "params"
    }
    fn start(&self) {
        if count() > 0 && !RUNNING.swap(true, Ordering::Relaxed) {
            std::thread::Builder::new().name("params".into()).spawn(run).ok();
        }
    }
    fn endpoints(&self) -> Vec<crate::Endpoint> {
        crate::Endpoint::of(&[("/api/params", true, true), ("/api/plugins", true, false)])
    }
    fn get(&self, path: &str, query: &str) -> Option<RouteResult> {
        match path {
            // Each plugin, its endpoints and its devices (the catalogue of the registry); ?plugin=NAME: only that one.
            "/api/plugins" => Some(Ok(json_reply(&crate::catalogue(qs_first(query, "plugin").as_deref())))),
            _ => (path == "/api/params").then(|| status(query).map(|status| json_reply(&status))),
        }
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/params").then(|| {
            let request = loads_obj(body)?;
            let parameter_path = request.get("path").and_then(Value::as_str).ok_or("POST /api/params wants {path, value}")?;
            let wanted = request.get("value").cloned().unwrap_or(Value::Null);
            let answer = set(parameter_path, &wanted)?;
            Ok(json_reply(&json!({"path": parameter_path, "value": value(parameter_path), "answer": answer})))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_parameter_goes_through_json() {
        let level = Param::number("t", "t/9/level", "T 9 · LEVEL", -80.0, 0.0, "dB", 0.1).read("/api/t", "/channels/8/level_db").write("/api/t", r#"{"ch": 9, "level_db": $v}"#).on_air();
        let copy = Param::from_json(&level.json(&Value::Null, 0)).unwrap();
        assert_eq!(
            (copy.path.as_str(), copy.module, copy.kind.clone(), copy.get.clone(), copy.set.clone(), copy.on_air),
            (level.path.as_str(), level.module, level.kind.clone(), level.get.clone(), level.set.clone(), true)
        );
        let mode = Param::options("t", "t/9/mode", "T 9 · MODE", &["A", "B"]);
        assert_eq!(Param::from_json(&mode.json(&Value::Null, 0)).unwrap().kind, Kind::Enum(vec!["A".into(), "B".into()]));
    }

    #[test]
    fn body_and_coerce() {
        let level = Param::number("t", "t/1/level", "T 1 · LEVEL", -80.0, 0.0, "dB", 0.1).read("/api/t", "/channels/0/level_db").write("/api/t", r#"{"ch": 1, "level_db": $v}"#);
        assert_eq!(level.body(&json!(-12.345)).unwrap().1, json!({"ch": 1, "level_db": -12.345}));
        assert_eq!(level.body(&json!(9)).unwrap().1["level_db"], json!(0.0));
        assert_eq!(level.coerce(&json!(-12.345)), json!(-12.35));
        let on = Param::boolean("t", "t/1/on", "T 1 · ON").write("/api/t", r#"{"ch": 1, "on": $v}"#);
        assert_eq!(on.body(&json!(1)).unwrap().1, json!({"ch": 1, "on": true}));
        assert_eq!(on.coerce(&json!(0)), json!(false));
        let mode = Param::options("t", "t/mode", "T · MODE", &["a", "b"]).write("/api/t", r#"{"mode": $v}"#);
        assert!(mode.body(&json!("c")).is_err());
        assert_eq!(mode.body(&json!("b")).unwrap().1, json!({"mode": "b"}));
        let go = Param::action("t", "t/go", "T · GO").write("/api/t", r#"{"go": true}"#);
        assert_eq!(go.body(&Value::Null).unwrap().1, json!({"go": true}));
        assert!(Param::text("t", "t/x", "X").body(&json!("y")).is_err());
        let whole = Param::number("t", "t/n", "T · N", 0.0, 10.0, "", 1.0).write("/api/t", r#"{"n": $v}"#);
        assert_eq!(whole.body(&json!(3.4)).unwrap().1.to_string(), r#"{"n":3}"#);
    }

    #[test]
    fn values_change_with_a_revision() {
        declare(vec![
            Param::number("rt", "rt/1/level", "RT 1 · LEVEL", -80.0, 0.0, "dB", 0.1).read("/api/rt", "/channels/0/level_db"),
            Param::boolean("rt", "rt/1/on", "RT 1 · ON").read("/api/rt", "/channels/0/on"),
        ]);
        let tap = Who::named("tap");
        assert_eq!(apply("/api/rt", &json!({"channels": [{"level_db": -6.0, "on": true}]}), &tap), 2);
        assert_eq!(apply("/api/rt", &json!({"channels": [{"level_db": -6.0, "on": true}]}), &tap), 0);
        let (rev, _) = since(0);
        assert_eq!(apply("/api/rt", &json!({"channels": [{"level_db": -3.0, "on": true}]}), &tap), 1);
        let (_, changed) = since(rev);
        // the registry is one per process, and the other tests change their own parameters at the same time
        let changed: Vec<Entry> = changed.into_iter().filter(|entry| entry.param.path.starts_with("rt/")).collect();
        assert_eq!(changed.len(), 1);
        assert_eq!(changed[0].param.path, "rt/1/level");
        assert_eq!(value("rt/1/level"), json!(-3.0));
        assert_eq!(find("rt/1/on").unwrap().value, json!(true));
    }

    #[test]
    fn a_change_goes_into_the_log_with_its_client() {
        declare(vec![
            Param::number("rw", "rw/1/level", "RW 1 · LEVEL", -80.0, 0.0, "dB", 0.1).read("/api/rw", "/level").write("/api/rw", r#"{"level": $v}"#),
            Param::number("rw", "rw/1/meter", "RW 1 · METER", -80.0, 0.0, "dB", 0.1).read("/api/rw", "/meter"),
        ]);
        let of = |path: &str| rewindle::log().changes.iter().filter(|change| change.path == path).cloned().collect::<Vec<_>>();
        apply("/api/rw", &json!({"level": -12.0, "meter": -20.0}), &Who::named("tap"));
        assert!(of("rw/1/level").is_empty(), "the first read is not a change");
        apply("/api/rw", &json!({"level": -6.0, "meter": -18.0}), &Who::named("xtm:a"));
        let level_changes = of("rw/1/level");
        assert_eq!(
            (level_changes.len(), level_changes[0].old.clone(), level_changes[0].new.clone(), level_changes[0].who.name.as_str()),
            (1, json!(-12.0), json!(-6.0), "xtm:a")
        );
        assert!(of("rw/1/meter").is_empty(), "a value that cannot be set is not logged");
        // A slow full read ("tap") sees a change before the reader takes its poke: the poke names the client.
        registry().poked.insert("/api/rw".into(), Who::named("xtm:p"));
        apply("/api/rw", &json!({"level": -3.0, "meter": -18.0}), &Who::named("tap"));
        registry().poked.remove("/api/rw");
        assert_eq!(of("rw/1/level").last().unwrap().who.name, "xtm:p");
    }

    #[test]
    fn a_path_gives_only_the_parameters_under_it() {
        declare(["up/1/on", "up/1/eq/on", "up/10/on", "up/2/on"].iter().map(|path| Param::boolean("up", path.to_string(), "UP")).collect());
        let of = |query: &str| status(query).unwrap()["params"].as_array().unwrap().iter().map(|parameter| parameter["path"].as_str().unwrap().to_string()).collect::<Vec<_>>();
        assert_eq!(of("module=up&path=up/1"), ["up/1/on", "up/1/eq/on"]);
        assert_eq!(of("module=up&path=up/2,up/10"), ["up/10/on", "up/2/on"]);
        assert_eq!(of("module=up&path=up/3"), [""; 0]);
        assert_eq!(of("module=up").len(), 4);
    }

    #[test]
    fn a_limit_pages_the_list_and_more_brings_the_rest() {
        declare((0..1200).map(|number| Param::boolean("pg", format!("pg/{number}/on"), format!("PG {number} · ON"))).collect());
        let (mut from, mut seen, mut pages) = (0u64, std::collections::BTreeSet::new(), 0);
        loop {
            let page = status(&format!("module=pg&limit=500&from={from}")).unwrap();
            let list = page["params"].as_array().unwrap();
            assert!(list.len() <= PAGE_MAXIMUM && serde_json::to_string(&page).unwrap().len() < 256 * 1024);
            seen.extend(list.iter().map(|parameter| parameter["path"].as_str().unwrap().to_string()));
            pages += 1;
            match page["more"].as_u64() {
                Some(next_from) => from = next_from,
                None => break,
            }
        }
        assert_eq!((seen.len(), pages), (1200, 3));
        assert_eq!(status("module=pg").unwrap()["params"].as_array().unwrap().len(), 1200, "no limit: the whole list");
    }
}
