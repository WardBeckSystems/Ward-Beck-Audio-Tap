// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The parameter registry (XTM docs/LOGIC.md §5; product audit 2.1, XTM #28).
//!
//! Why: each Tap module declares its parameters one time, next to its routes. Four views read the one list:
//!
//! - the IS-07 tallies (booleans, numbers, words and enums with clean paths and labels, there before a page opens),
//! - the IS-12 properties (one object for each parameter in the device of the module),
//! - the API card of the XTM,
//! - the LOGIC palette.
//!
//! Why a separate file: the registry is one job. It is in the contract crate, so that all plugins can declare to it.
//!
//! A parameter has:
//!
//! - a stable path ("faders/3/level", lower case, no display words),
//! - the label of the console ("FADERS 3 · LEVEL"),
//! - its kind (bool / number with range, unit and step / enum / text / action),
//! - where to read it (a GET path and a JSON pointer into its answer),
//! - how to set it (a POST path and a body template, `$v` is the value as JSON),
//! - `on_air` (it can take signal off air: LOGIC needs ARM to drive it).
//!
//! The registry reads the values itself (no page is necessary). It reads each GET path one time for each tick
//! (250 ms while someone looks, else 2 s). It reads at once after a POST to a path that sets a parameter.
//!
//!   GET  /api/params[?since=rev][&module=name]  {rev, since, count, modules, params: [{path, label, module, kind,
//!                                               min?, max?, unit?, step?, options?, get?, set?, on_air, value, rev}]}
//!                                               (?since: only the parameters whose value changed after rev)
//!   POST /api/params  {path, value}             Sets the value through its POST (a number is clamped, an enum is
//!                                               checked). {path} alone starts an action.

use crate::reply::{json_reply, loads_obj, qs_first, qs_int, Reply};
use crate::{Plugin, RouteResult};
use serde_json::{json, Map, Value};
use std::collections::{BTreeSet, HashMap};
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

/// One parameter. Why: a module declares each of its controls as one Param.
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
}

impl Param {
    /// Makes a parameter with no read, no write and not on air. Why: the public makers below call it.
    fn new(module: &'static str, path: impl Into<String>, label: impl Into<String>, kind: Kind) -> Param {
        Param { path: path.into(), label: label.into(), module, kind, get: None, set: None, on_air: false }
    }
    /// Makes a bool parameter. Why: an on/off key.
    pub fn boolean(module: &'static str, path: impl Into<String>, label: impl Into<String>) -> Param {
        Param::new(module, path, label, Kind::Bool)
    }
    /// Makes a number parameter with its range, unit and step. Why: a level or a time.
    pub fn number(module: &'static str, path: impl Into<String>, label: impl Into<String>, min: f64, max: f64, unit: &'static str, step: f64) -> Param {
        Param::new(module, path, label, Kind::Number { min, max, unit, step })
    }
    /// Makes an enum parameter with its options. Why: a pick from a list.
    pub fn options(module: &'static str, path: impl Into<String>, label: impl Into<String>, options: &[&str]) -> Param {
        Param::new(module, path, label, Kind::Enum(options.iter().map(|s| s.to_string()).collect()))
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

    /// Gives the value from the GET answer, in the form of this kind (a number to 0.01, an enum or text as words).
    /// Why: a small change in a float must not make a new revision.
    pub fn coerce(&self, v: &Value) -> Value {
        if v.is_null() {
            return Value::Null;
        }
        match &self.kind {
            Kind::Bool => json!(wbs_pyshim::truthy(v)),
            Kind::Number { .. } => match v.as_f64().or_else(|| v.as_bool().map(|b| b as u8 as f64)) {
                Some(n) if n.is_finite() => json!((n * 100.0).round() / 100.0),
                _ => Value::Null,
            },
            Kind::Enum(_) | Kind::Text => match v {
                Value::String(_) => v.clone(),
                Value::Array(_) | Value::Object(_) => Value::Null,
                other => json!(other.to_string()),
            },
            Kind::Action => Value::Null,
        }
    }

    /// Gives the POST path and the body that sets `value`. It checks the value against the kind, then puts it in the
    /// template. Why: `set` posts it to the module.
    pub fn body(&self, value: &Value) -> Result<(String, Value), String> {
        let (post, tpl) = self.set.as_ref().ok_or_else(|| format!("{} is read only", self.path))?;
        let v = match &self.kind {
            Kind::Bool => json!(wbs_pyshim::truthy(value)),
            Kind::Number { min, max, step, .. } => {
                let n = value.as_f64().or_else(|| value.as_str().and_then(|s| s.trim().parse().ok())).ok_or_else(|| format!("{} wants a number", self.path))?;
                let n = n.clamp(*min, *max);
                // A whole-number parameter (step 1 or more) sends a whole number, so that modules that read as_i64 / as_u64 accept it.
                if *step >= 1.0 { json!(n.round() as i64) } else { json!(n) }
            }
            Kind::Enum(opts) => {
                let s = value.as_str().map(String::from).unwrap_or_else(|| value.to_string());
                if !opts.contains(&s) {
                    return Err(format!("{} is one of {}", self.path, opts.join(", ")));
                }
                json!(s)
            }
            Kind::Text => json!(value.as_str().map(String::from).unwrap_or_else(|| value.to_string())),
            Kind::Action => Value::Null,
        };
        let text = tpl.replace("$v", &v.to_string());
        let body: Value = serde_json::from_str(&text).map_err(|e| format!("{}: body template: {e}", self.path))?;
        Ok((post.clone(), body))
    }

    /// Gives the description of the parameter, with its value and revision. Why: GET /api/params lists it.
    pub fn json(&self, value: &Value, rev: u64) -> Value {
        let mut m = Map::new();
        m.insert("path".into(), json!(self.path));
        m.insert("label".into(), json!(self.label));
        m.insert("module".into(), json!(self.module));
        m.insert("kind".into(), json!(self.kind.name()));
        match &self.kind {
            Kind::Number { min, max, unit, step } => {
                m.insert("min".into(), json!(min));
                m.insert("max".into(), json!(max));
                m.insert("unit".into(), json!(unit));
                m.insert("step".into(), json!(step));
            }
            Kind::Enum(o) => {
                m.insert("options".into(), json!(o));
            }
            _ => {}
        }
        if let Some((p, ptr)) = &self.get {
            m.insert("get".into(), json!({"path": p, "pointer": ptr}));
        }
        if let Some((p, b)) = &self.set {
            m.insert("set".into(), json!({"path": p, "body": b}));
        }
        m.insert("on_air".into(), json!(self.on_air));
        m.insert("value".into(), value.clone());
        m.insert("rev".into(), json!(rev));
        Value::Object(m)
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
struct Reg {
    params: Vec<Param>,
    index: HashMap<String, usize>,
    values: Vec<Value>,
    revs: Vec<u64>,
    rev: u64,
    /// GET paths to read again at once (a POST went to a path that sets them)
    poked: BTreeSet<String>,
    /// the last time that someone looked (GET /api/params, an IS-07 / IS-12 listener)
    wanted: Option<Instant>,
}

/// Locks the registry. Why: all functions of this file read or write it.
fn reg() -> MutexGuard<'static, Reg> {
    static R: OnceLock<Mutex<Reg>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(Reg::default())).lock().unwrap_or_else(|e| e.into_inner())
}

/// Declares the parameters of a module (at plug time). For a path declared two times, the first stays.
/// Why: each module calls it from its `plug()`.
pub fn declare(list: Vec<Param>) {
    let mut r = reg();
    for p in list {
        if p.path.is_empty() || r.index.contains_key(&p.path) {
            continue;
        }
        let i = r.params.len();
        r.index.insert(p.path.clone(), i);
        r.params.push(p);
        r.values.push(Value::Null);
        r.revs.push(0);
    }
}

/// Gives the number of declared parameters. Why: the reader thread starts only when there are some.
pub fn count() -> usize {
    reg().params.len()
}

/// Gives each parameter with its value. Why: the IS-12 devices and the API card list them all.
pub fn all() -> Vec<Entry> {
    let r = reg();
    r.params.iter().enumerate().map(|(i, p)| Entry { param: p.clone(), value: r.values[i].clone(), rev: r.revs[i] }).collect()
}

/// Gives one parameter, or None. Why: `set` and the protocol plugins find a parameter by its path.
pub fn find(path: &str) -> Option<Entry> {
    let r = reg();
    let i = *r.index.get(path)?;
    Some(Entry { param: r.params[i].clone(), value: r.values[i].clone(), rev: r.revs[i] })
}

/// Gives the current value of a parameter (Null: not read yet, or an action). Why: the answer of POST /api/params.
pub fn value(path: &str) -> Value {
    let r = reg();
    r.index.get(path).map(|i| r.values[*i].clone()).unwrap_or(Value::Null)
}

/// Gives the revision of the registry and each parameter whose value changed after `since`.
/// Why: the IS-07 tallies send only the changes.
pub fn since(since: u64) -> (u64, Vec<Entry>) {
    let r = reg();
    let list = r.params.iter().enumerate().filter(|(i, _)| r.revs[*i] > since).map(|(i, p)| Entry { param: p.clone(), value: r.values[i].clone(), rev: r.revs[i] }).collect();
    (r.rev, list)
}

/// Tells the registry that someone looks. It reads at the quick rate for the next 10 s.
/// Why: the values must be fresh only while someone shows them.
pub fn want() {
    reg().wanted = Some(Instant::now());
}

/// True when the reader thread runs. Why: `touched` does nothing before the start.
static RUNNING: AtomicBool = AtomicBool::new(false);

/// Tells the registry that a POST went to `path` (route_post calls it). The registry reads again, at once, the
/// parameters that the path sets. Why: the views show a change at once.
pub fn touched(path: &str) {
    if !RUNNING.load(Ordering::Relaxed) {
        return;
    }
    let mut r = reg();
    let gets: Vec<String> = r.params.iter().filter(|p| p.set.as_ref().is_some_and(|(s, _)| s == path)).filter_map(|p| p.get.as_ref().map(|g| g.0.clone())).collect();
    r.poked.extend(gets);
}

/// Gives the answer of a route as JSON (None: no JSON, or an error status). Why: the registry reads values from it.
pub fn reply_value(r: &RouteResult) -> Option<Value> {
    match r {
        Ok(Reply::Json(s, b)) if *s < 400 => serde_json::from_slice(b).ok(),
        _ => None,
    }
}

/// Applies one GET answer: each parameter read from `get` takes its value. Gives the number of changed parameters.
/// Why: one GET can give the values of many parameters.
fn apply(get: &str, answer: &Value) -> usize {
    let mut r = reg();
    let mut n = 0;
    for i in 0..r.params.len() {
        let Some((g, ptr)) = &r.params[i].get else { continue };
        if g != get {
            continue;
        }
        let v = r.params[i].coerce(answer.pointer(ptr).unwrap_or(&Value::Null));
        if v != r.values[i] {
            r.rev += 1;
            let rev = r.rev;
            r.values[i] = v;
            r.revs[i] = rev;
            n += 1;
        }
    }
    n
}

/// Reads each GET path one time (or only the paths in `only`). Gives the number of changed parameters.
/// Why: the reader thread and `set` call it.
pub fn refresh(only: Option<&BTreeSet<String>>) -> usize {
    let gets: BTreeSet<String> = {
        let r = reg();
        r.params.iter().filter_map(|p| p.get.as_ref().map(|g| g.0.clone())).filter(|g| only.is_none_or(|o| o.contains(g))).collect()
    };
    let mut n = 0;
    for g in gets {
        // The lock is not held while a module answers, because its GET can take its own locks.
        let ans = crate::plugins().into_iter().find_map(|p| p.get(&g, ""));
        if let Some(v) = ans.as_ref().and_then(reply_value) {
            n += apply(&g, &v);
        }
    }
    n
}

/// Runs the reader thread: it reads all at once, then each 250 ms while someone looks (else 2 s, and none while the
/// Tap sleeps). It reads a poked path in 50 ms.
///
/// Why: the values must be ready before a page opens.
fn run() {
    refresh(None);
    let mut last = Instant::now();
    while !wbs_common::is_shutting_down() {
        std::thread::sleep(Duration::from_millis(50));
        let (poked, quick) = {
            let mut r = reg();
            (std::mem::take(&mut r.poked), r.wanted.is_some_and(|t| t.elapsed() < Duration::from_secs(10)))
        };
        // The Tap sleeps (#36: nothing needs the Tap). Only a POST changes a value (a POST is a want, and pokes its
        // paths). Thus no full read until the Tap wakes, and a slower look.
        if !wbs_common::demand::awake() {
            if !poked.is_empty() {
                refresh(Some(&poked));
            }
            std::thread::sleep(Duration::from_millis(250));
            continue;
        }
        let every = if quick { Duration::from_millis(250) } else { Duration::from_secs(2) };
        if last.elapsed() >= every {
            refresh(None);
            last = Instant::now();
        } else if !poked.is_empty() {
            refresh(Some(&poked));
        }
    }
}

/// Sets a parameter: it makes the body and POSTs it to the module. Gives the answer of the module.
/// Why: POST /api/params, LOGIC and the protocol plugins set any parameter by its path.
pub fn set(path: &str, value: &Value) -> Result<Value, String> {
    let p = find(path).ok_or_else(|| format!("no parameter {path}"))?.param;
    let (post, body) = p.body(value)?;
    let r = crate::route_post(&post, &body.to_string()).ok_or_else(|| format!("{post}: nobody answers"))?;
    match &r {
        Ok(Reply::Json(s, b)) if *s >= 400 => {
            let v: Value = serde_json::from_slice(b).unwrap_or(Value::Null);
            Err(v["error"].as_str().map(String::from).unwrap_or_else(|| format!("{post}: HTTP {s}")))
        }
        Ok(_) => {
            // Read back at once, so that the answer (and each view) has the new value.
            if let Some((g, _)) = &p.get {
                refresh(Some(&BTreeSet::from([g.clone()])));
            }
            Ok(reply_value(&r).unwrap_or(json!({"ok": true})))
        }
        Err(e) => Err(e.clone()),
    }
}

/// Answers GET /api/params[?since=rev][&module=m][&limit=n&from=i].
///
/// With `limit` (max. 500), the list comes in pages in the registry's order: `more` is the `from` of the next page, or
/// null when all came. `rev` stays the registry's revision when the first page was asked, so a client asks
/// ?since=<that rev> after the last page and misses nothing. Without `limit`: the whole list, as before.
///
/// Why: the API card and LOGIC read the list. The whole list is 2.5 MB (XTM #42); LOGIC reads it in pages.
pub fn status(query: &str) -> Result<Value, String> {
    let since_rev = qs_int(query, "since", 0)?.max(0) as u64;
    let module = qs_first(query, "module");
    let limit = qs_int(query, "limit", 0)?.max(0) as usize;
    let from = qs_int(query, "from", 0)?.max(0) as usize;
    want();
    let r = reg();
    let mut modules: Vec<&str> = r.params.iter().map(|p| p.module).collect();
    modules.dedup();
    let page = if limit == 0 { usize::MAX } else { limit.min(PAGE_MAX) };
    let mut more = Value::Null;
    let mut list: Vec<Value> = Vec::new();
    for (i, p) in r.params.iter().enumerate().skip(from) {
        // ?since=0 (or none): every parameter, also one not read yet (an action, a rack module not made yet)
        if !((since_rev == 0 || r.revs[i] > since_rev) && module.as_deref().is_none_or(|m| m == p.module)) {
            continue;
        }
        if list.len() == page {
            more = json!(i);
            break;
        }
        list.push(p.json(&r.values[i], r.revs[i]));
    }
    Ok(json!({"rev": r.rev, "since": since_rev, "count": r.params.len(), "modules": modules, "params": list, "more": more}))
}

/// The most parameters in one page of GET /api/params?limit=n. Why: a page stays well under the flow's 256 kB.
const PAGE_MAX: usize = 500;

/// The routes of the registry (/api/params, /api/plugins). It is first in the list of the host.
/// Why: the registry is in the contract crate, not in a plugin, so it plugs itself in.
pub(crate) struct Params;

impl Plugin for Params {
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
            // Each plugin, its endpoints and its devices (the catalogue of the registry).
            "/api/plugins" => Some(Ok(json_reply(&crate::catalogue()))),
            _ => (path == "/api/params").then(|| status(query).map(|v| json_reply(&v))),
        }
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/params").then(|| {
            let d = loads_obj(body)?;
            let p = d.get("path").and_then(Value::as_str).ok_or("POST /api/params wants {path, value}")?;
            let v = d.get("value").cloned().unwrap_or(Value::Null);
            let ans = set(p, &v)?;
            Ok(json_reply(&json!({"path": p, "value": value(p), "answer": ans})))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn body_and_coerce() {
        let p = Param::number("t", "t/1/level", "T 1 · LEVEL", -80.0, 0.0, "dB", 0.1).read("/api/t", "/channels/0/level_db").write("/api/t", r#"{"ch": 1, "level_db": $v}"#);
        assert_eq!(p.body(&json!(-12.345)).unwrap().1, json!({"ch": 1, "level_db": -12.345}));
        assert_eq!(p.body(&json!(9)).unwrap().1["level_db"], json!(0.0));
        assert_eq!(p.coerce(&json!(-12.345)), json!(-12.35));
        let b = Param::boolean("t", "t/1/on", "T 1 · ON").write("/api/t", r#"{"ch": 1, "on": $v}"#);
        assert_eq!(b.body(&json!(1)).unwrap().1, json!({"ch": 1, "on": true}));
        assert_eq!(b.coerce(&json!(0)), json!(false));
        let e = Param::options("t", "t/mode", "T · MODE", &["a", "b"]).write("/api/t", r#"{"mode": $v}"#);
        assert!(e.body(&json!("c")).is_err());
        assert_eq!(e.body(&json!("b")).unwrap().1, json!({"mode": "b"}));
        let a = Param::action("t", "t/go", "T · GO").write("/api/t", r#"{"go": true}"#);
        assert_eq!(a.body(&Value::Null).unwrap().1, json!({"go": true}));
        assert!(Param::text("t", "t/x", "X").body(&json!("y")).is_err());
        let w = Param::number("t", "t/n", "T · N", 0.0, 10.0, "", 1.0).write("/api/t", r#"{"n": $v}"#);
        assert_eq!(w.body(&json!(3.4)).unwrap().1.to_string(), r#"{"n":3}"#);
    }

    #[test]
    fn values_change_with_a_revision() {
        declare(vec![
            Param::number("rt", "rt/1/level", "RT 1 · LEVEL", -80.0, 0.0, "dB", 0.1).read("/api/rt", "/channels/0/level_db"),
            Param::boolean("rt", "rt/1/on", "RT 1 · ON").read("/api/rt", "/channels/0/on"),
        ]);
        assert_eq!(apply("/api/rt", &json!({"channels": [{"level_db": -6.0, "on": true}]})), 2);
        assert_eq!(apply("/api/rt", &json!({"channels": [{"level_db": -6.0, "on": true}]})), 0);
        let (rev, _) = since(0);
        assert_eq!(apply("/api/rt", &json!({"channels": [{"level_db": -3.0, "on": true}]})), 1);
        let (_, ch) = since(rev);
        assert_eq!(ch.len(), 1);
        assert_eq!(ch[0].param.path, "rt/1/level");
        assert_eq!(value("rt/1/level"), json!(-3.0));
        assert_eq!(find("rt/1/on").unwrap().value, json!(true));
    }

    #[test]
    fn a_limit_pages_the_list_and_more_brings_the_rest() {
        declare((0..1200).map(|i| Param::boolean("pg", format!("pg/{i}/on"), format!("PG {i} · ON"))).collect());
        let (mut from, mut seen, mut pages) = (0u64, std::collections::BTreeSet::new(), 0);
        loop {
            let d = status(&format!("module=pg&limit=500&from={from}")).unwrap();
            let list = d["params"].as_array().unwrap();
            assert!(list.len() <= PAGE_MAX && serde_json::to_string(&d).unwrap().len() < 256 * 1024);
            seen.extend(list.iter().map(|p| p["path"].as_str().unwrap().to_string()));
            pages += 1;
            match d["more"].as_u64() {
                Some(n) => from = n,
                None => break,
            }
        }
        assert_eq!((seen.len(), pages), (1200, 3));
        assert_eq!(status("module=pg").unwrap()["params"].as_array().unwrap().len(), 1200, "no limit: the whole list");
    }
}
