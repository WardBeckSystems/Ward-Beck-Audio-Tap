// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! LOGIC: the XTM's block programs, run in the Tap (user, 2026-12-10: "a logic section that allows the user to see the
//! logic of the commands and the api and manipulate it … a SCRATCH canvas … flipping, looping … handle any IS-07 and
//! IS-12 parameter that comes in and generates them as well … midi receptions and midi creation for any parameter").
//! Design: XTM.WBSps.ca/docs/LOGIC.md. The canvas (Blockly, Scratch look) is the XTM's; this runs what it saves, so a
//! program keeps working with every browser closed.
//!
//! A program: {id, name, mode: off | simulate | armed, ws: Blockly's JSON}. SIMULATE runs every block on the live
//! values and writes nothing (each write is logged "would …"); ARMED writes. Saved in logic.json beside the log; a
//! program ARMED stays ARMED across a restart (it is the plant's logic), and says so in the log.
//!
//! Events (a tick every 100 ms while a program is on; nothing at all while none is):
//!   wbs_when_start · wbs_when_every · wbs_when_tally (the IS-07 tallies, * patterns) · wbs_when_midi ·
//!   wbs_when_is07 (an IS-07 sender heard in the WILD, or TALLY IN: the one outside source the IS-07 module subscribes
//!   to) · wbs_when_is12 (a property of any IS-12 device, read through the IS-12 controller) · wbs_when_api (any
//!   value of the Tap's API: a GET path and a JSON pointer, read once a second while a program asks)
//! Writes: my tallies (IS-07 sources logic/<program>/<name> on the IS-07 node), POST to any /api path, IS-12 set,
//! MIDI out. All in-process (wbs_plugin::route_get / route_post): the same routes the console's keys call.
//!
//!   GET  /api/logic[?since=rev]  {rev, programs, log (after since), fired (after since), midi, learned}
//!   POST /api/logic  {save: {id, name, ws}} | {mode: {id, mode}} | {delete: id} | {panic: true} | {fire: id}
//!                    | {learn: true}   (the next MIDI message comes back as `learned`)

pub mod midi;
mod plugin;
pub use plugin::plug;

use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use wbs_common::now_f64;
use wbs_plugin::Reply;

const STEP_LIMIT: u32 = 1000;
/** blocks inside blocks: deeper than this is refused (a stack that never ends) */
const DEPTH_LIMIT: u32 = 200;
const TICK: Duration = Duration::from_millis(100);
const LOG_MAX: usize = 300;

#[derive(Clone, Debug, PartialEq)]
pub enum Mode {
    Off,
    Simulate,
    Armed,
}
impl Mode {
    fn parse(s: &str) -> Option<Mode> {
        match s {
            "off" => Some(Mode::Off),
            "simulate" => Some(Mode::Simulate),
            "armed" => Some(Mode::Armed),
            _ => None,
        }
    }
    fn word(&self) -> &'static str {
        match self {
            Mode::Off => "off",
            Mode::Simulate => "simulate",
            Mode::Armed => "armed",
        }
    }
}

#[derive(Clone, Debug)]
pub struct Program {
    pub id: String,
    pub name: String,
    pub mode: Mode,
    pub ws: Value,
}
impl Program {
    fn tops(&self) -> Vec<Value> {
        self.ws.pointer("/blocks/blocks").and_then(|v| v.as_array()).cloned().unwrap_or_default()
    }
}

#[derive(Default)]
struct State {
    programs: Vec<Program>,
    rev: u64,
    log: VecDeque<Value>,
    fired: VecDeque<(u64, String, String)>,
    /// each program's own tallies
    mine: HashMap<String, Map<String, Value>>,
    /// a program's run: bumped when its mode changes (a waiting script of the old run stops)
    epoch: HashMap<String, u64>,
    running: HashSet<String>,
    edge: HashMap<String, bool>,
    held: HashMap<String, Instant>,
    last_every: HashMap<String, Instant>,
    /// what the events compare against
    tallies: BTreeMap<String, Value>,
    tally_rev: u64,
    seen: HashMap<String, String>,
    /// the IS-12 devices and API paths a running program reads, and what they said
    is12: HashMap<String, Value>,
    api: HashMap<String, Value>,
    wild: Value,
    rx: Value,
    learn: bool,
    learned: Option<Value>,
    ticks: u64,
}

fn state() -> MutexGuard<'static, State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(State::default())).lock().unwrap_or_else(|e| e.into_inner())
}

fn save_path() -> std::path::PathBuf {
    std::env::var("WBS_LOGIC_FILE").map(Into::into).unwrap_or_else(|_| wbs_log::log_path().with_file_name("logic.json"))
}
fn save(s: &State) {
    let v: Vec<Value> = s.programs.iter().map(|p| json!({"id": p.id, "name": p.name, "mode": p.mode.word(), "ws": p.ws})).collect();
    if let Err(e) = std::fs::write(save_path(), serde_json::to_string(&v).unwrap_or_default()) {
        wbs_log::warn("logic", &format!("programs not saved ({}): {e}", save_path().display()));
    }
}
fn load() {
    let Ok(t) = std::fs::read_to_string(save_path()) else { return };
    let Ok(Value::Array(a)) = serde_json::from_str::<Value>(&t) else { return };
    let mut s = state();
    for p in a {
        let prog = Program {
            id: p["id"].as_str().unwrap_or_default().to_string(),
            name: p["name"].as_str().unwrap_or("PROGRAM").to_string(),
            mode: Mode::parse(p["mode"].as_str().unwrap_or("off")).unwrap_or(Mode::Off),
            ws: p["ws"].clone(),
        };
        if !prog.id.is_empty() {
            s.programs.push(prog);
        }
    }
    let on: Vec<(String, &'static str)> = s.programs.iter().filter(|p| p.mode != Mode::Off).map(|p| (p.name.clone(), p.mode.word())).collect();
    for (n, m) in on {
        say(&mut s, &n, &format!("resumed {} after the Tap started", m.to_uppercase()), "fire");
    }
}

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

// ── the Tap's own routes, in process ──
fn reply_json(r: Option<wbs_plugin::RouteResult>) -> Option<Value> {
    match r? {
        Ok(Reply::Json(200, b)) => serde_json::from_slice(&b).ok(),
        _ => None,
    }
}
fn get(path: &str, query: &str) -> Option<Value> {
    reply_json(wbs_plugin::route_get(path, query))
}
fn post(path: &str, body: &Value) -> Result<(), String> {
    match wbs_plugin::route_post(path, &body.to_string()) {
        None => Err(format!("no route {path}")),
        Some(Err(e)) => Err(e),
        Some(Ok(Reply::Json(c, b))) if c >= 400 => Err(format!("{c} {}", String::from_utf8_lossy(&b))),
        Some(Ok(Reply::Empty(c))) if c >= 400 => Err(format!("{c}")),
        Some(Ok(_)) => Ok(()),
    }
}

// ── values ──
/// A value as a truth: booleans as they are, numbers ≠ 0, strings not empty and not "false".
pub fn truth(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().unwrap_or(0.0) != 0.0,
        Value::String(s) => !s.is_empty() && s != "false",
        Value::Null => false,
        _ => true,
    }
}
fn num(v: &Value) -> f64 {
    match v {
        Value::Bool(b) => *b as u8 as f64,
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::String(s) => s.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    }
}
fn field(b: &Value, k: &str) -> Value {
    b.pointer(&format!("/fields/{k}")).cloned().unwrap_or(Value::Null)
}
fn fs(b: &Value, k: &str) -> String {
    match field(b, k) {
        Value::String(s) => s,
        Value::Null => String::new(),
        v => v.to_string(),
    }
}
fn fnum(b: &Value, k: &str) -> f64 {
    num(&field(b, k))
}
fn input<'a>(b: &'a Value, k: &str) -> Option<&'a Value> {
    let i = b.pointer(&format!("/inputs/{k}"))?;
    i.get("block").or_else(|| i.get("shadow"))
}

/// `faders/*/CH ON` against a path: * = one part, ** = any number of parts.
pub fn matches(pattern: &str, path: &str) -> bool {
    fn go(p: &[&str], s: &[&str]) -> bool {
        match (p.first(), s.first()) {
            (None, None) => true,
            (Some(&"**"), _) => go(&p[1..], s) || (!s.is_empty() && go(p, &s[1..])),
            (Some(a), Some(b)) => glob(a, b) && go(&p[1..], &s[1..]),
            _ => false,
        }
    }
    fn glob(p: &str, s: &str) -> bool {
        if !p.contains('*') {
            return p == s;
        }
        let parts: Vec<&str> = p.split('*').collect();
        let mut rest = s;
        for (i, part) in parts.iter().enumerate() {
            if i == 0 {
                if !rest.starts_with(part) {
                    return false;
                }
                rest = &rest[part.len()..];
            } else if i == parts.len() - 1 {
                return rest.ends_with(part);
            } else if let Some(at) = rest.find(part) {
                rest = &rest[at + part.len()..];
            } else {
                return false;
            }
        }
        true
    }
    let p: Vec<&str> = pattern.split('/').collect();
    let s: Vec<&str> = path.split('/').collect();
    go(&p, &s)
}

/// A JSON pointer that also takes dots ("channels.2.level_db").
fn pointer<'a>(v: &'a Value, ptr: &str) -> Option<&'a Value> {
    if ptr.is_empty() {
        return Some(v);
    }
    if ptr.starts_with('/') {
        v.pointer(ptr)
    } else {
        v.pointer(&format!("/{}", ptr.replace('.', "/")))
    }
}

struct Ctx {
    id: String,
    name: String,
    epoch: u64,
    steps: u32,
    depth: u32,
    midi: f64,
}

fn mode_of(id: &str) -> Mode {
    state().programs.iter().find(|p| p.id == id).map(|p| p.mode.clone()).unwrap_or(Mode::Off)
}
fn alive(c: &Ctx) -> bool {
    let s = state();
    s.epoch.get(&c.id).copied().unwrap_or(0) == c.epoch && s.programs.iter().any(|p| p.id == c.id && p.mode != Mode::Off)
}
fn step(c: &mut Ctx) -> Result<(), String> {
    c.steps += 1;
    if c.steps > STEP_LIMIT {
        return Err("more than 1,000 blocks in one go: a loop that never ends?".into());
    }
    Ok(())
}

fn val(c: &mut Ctx, b: Option<&Value>) -> Result<Value, String> {
    let Some(b) = b else { return Ok(Value::Null) };
    step(c)?;
    if c.depth >= DEPTH_LIMIT {
        return Err(format!("blocks nested more than {DEPTH_LIMIT} deep"));
    }
    c.depth += 1;
    let v = val_of(c, b);
    c.depth -= 1;
    v
}

fn val_of(c: &mut Ctx, b: &Value) -> Result<Value, String> {
    let t = b["type"].as_str().unwrap_or_default();
    Ok(match t {
        "logic_boolean" => json!(fs(b, "BOOL") == "TRUE"),
        "logic_negate" => json!(!truth(&val(c, input(b, "BOOL"))?)),
        "logic_operation" => {
            let a = truth(&val(c, input(b, "A"))?);
            json!(if fs(b, "OP") == "AND" { a && truth(&val(c, input(b, "B"))?) } else { a || truth(&val(c, input(b, "B"))?) })
        }
        "wbs_xor" => json!(truth(&val(c, input(b, "A"))?) != truth(&val(c, input(b, "B"))?)),
        "logic_compare" => {
            let (x, y) = (val(c, input(b, "A"))?, val(c, input(b, "B"))?);
            let (a, z) = (num(&x), num(&y));
            let same = if x.is_number() || y.is_number() { a == z } else { x == y };
            json!(match fs(b, "OP").as_str() {
                "EQ" => same,
                "NEQ" => !same,
                "LT" => a < z,
                "LTE" => a <= z,
                "GT" => a > z,
                "GTE" => a >= z,
                _ => false,
            })
        }
        "math_number" => json!(fnum(b, "NUM")),
        "text" => json!(fs(b, "TEXT")),
        "math_arithmetic" => {
            let (a, z) = (num(&val(c, input(b, "A"))?), num(&val(c, input(b, "B"))?));
            json!(match fs(b, "OP").as_str() {
                "ADD" => a + z,
                "MINUS" => a - z,
                "MULTIPLY" => a * z,
                "DIVIDE" if z != 0.0 => a / z,
                "POWER" => a.powf(z),
                _ => 0.0,
            })
        }
        "wbs_tally" => json!(state().tallies.get(&fs(b, "PATH")).map(truth).unwrap_or(false)),
        "wbs_any_of" => {
            let pat = fs(b, "PATH");
            let s = state();
            let on: Vec<bool> = s.tallies.iter().filter(|(p, _)| matches(&pat, p)).map(|(_, v)| truth(v)).collect();
            json!(if fs(b, "HOW") == "all" { !on.is_empty() && on.iter().all(|x| *x) } else { on.iter().any(|x| *x) })
        }
        "wbs_edge" => {
            let now = truth(&val(c, input(b, "A"))?);
            let id = b["id"].as_str().unwrap_or_default().to_string();
            let mut s = state();
            let was = *s.edge.get(&id).unwrap_or(&now);
            s.edge.insert(id, now);
            json!(if fs(b, "EDGE") == "off" { was && !now } else { !was && now })
        }
        "wbs_held" => {
            let now = truth(&val(c, input(b, "A"))?);
            let id = b["id"].as_str().unwrap_or_default().to_string();
            let mut s = state();
            if !now {
                s.held.remove(&id);
                json!(false)
            } else {
                let since = *s.held.entry(id).or_insert_with(Instant::now);
                json!(since.elapsed().as_secs_f64() * 1000.0 >= fnum(b, "MS"))
            }
        }
        "wbs_my_tally" => json!(state().mine.get(&c.id).and_then(|m| m.get(&fs(b, "NAME"))).map(truth).unwrap_or(false)),
        "wbs_midi_value" => json!(c.midi),
        "wbs_scale" => {
            let x = num(&val(c, input(b, "X"))?);
            let (a, z, lo, hi) = (fnum(b, "A"), fnum(b, "B"), fnum(b, "C"), fnum(b, "D"));
            let u = if z == a { 0.0 } else { ((x - a) / (z - a)).clamp(0.0, 1.0) };
            json!(lo + u * (hi - lo))
        }
        "wbs_is12_value" => {
            let href = fs(b, "HREF");
            let mut s = state();
            let v = is12_prop(s.is12.get(&href), fnum(b, "OID") as u64, &fs(b, "PROP"));
            s.is12.entry(href).or_insert(Value::Null);
            v
        }
        "wbs_is07_value" => is07_value(&state(), &fs(b, "SOURCE")),
        "wbs_api_value" => {
            let path = fs(b, "PATH");
            let mut s = state();
            let v = s.api.get(&path).and_then(|v| pointer(v, &fs(b, "PTR")).cloned()).unwrap_or(Value::Null);
            s.api.entry(path).or_insert(Value::Null);
            v
        }
        _ => Value::Null,
    })
}

fn is12_prop(dev: Option<&Value>, oid: u64, prop: &str) -> Value {
    dev.and_then(|d| d.as_array())
        .and_then(|objs| objs.iter().find(|o| o["oid"].as_u64() == Some(oid)))
        .and_then(|o| o["props"].as_array())
        .and_then(|ps| ps.iter().find(|p| p["name"] == prop))
        .map(|p| p["value"].clone())
        .unwrap_or(Value::Null)
}
/// An outside IS-07 source's state: TALLY IN (the source the IS-07 module subscribes to) or a WILD sender.
fn is07_value(s: &State, source: &str) -> Value {
    if source == "TALLY IN" || s.rx["source_id"].as_str() == Some(source) {
        return s.rx["value"].clone();
    }
    s.wild
        .as_array()
        .and_then(|w| w.iter().find(|x| x["source_id"].as_str() == Some(source) || x["id"].as_str() == Some(source) || x["label"].as_str() == Some(source)))
        .map(|x| x.get("value").or_else(|| x.get("state")).cloned().unwrap_or(Value::Null))
        .unwrap_or(Value::Null)
}

fn slug(s: &str) -> String {
    let t = s.trim().replace('/', "-");
    if t.is_empty() { "program".into() } else { t }
}

/// A write: real when ARMED, "would …" when simulating.
fn write(c: &Ctx, what: String, act: impl FnOnce() -> Result<(), String>) {
    if mode_of(&c.id) != Mode::Armed {
        say(&mut state(), &c.name, &format!("would {what}"), "would");
        return;
    }
    match act() {
        Ok(()) => say(&mut state(), &c.name, &what, "write"),
        Err(e) => say(&mut state(), &c.name, &format!("{what}: FAILED ({e})"), "error"),
    }
}

fn set_mine(c: &Ctx, name: &str, v: Value) {
    {
        let mut s = state();
        let m = s.mine.entry(c.id.clone()).or_default();
        if m.get(name) == Some(&v) {
            return;
        }
        m.insert(name.to_string(), v.clone());
    }
    let path = format!("logic/{}/{}", slug(&c.name), slug(name));
    let body = json!({"lamps": {path.clone(): {"label": format!("LOGIC {} · {name}", c.name), "group": "LOGIC", "value": v}}});
    write(c, format!("set {path} = {v}"), || post("/api/is07", &body));
}

fn run(c: &mut Ctx, b: Option<&Value>) -> Result<(), String> {
    if c.depth >= DEPTH_LIMIT {
        return Err(format!("blocks nested more than {DEPTH_LIMIT} deep"));
    }
    c.depth += 1;
    let r = run_stack(c, b);
    c.depth -= 1;
    r
}

fn run_stack(c: &mut Ctx, mut b: Option<&Value>) -> Result<(), String> {
    while let Some(blk) = b {
        if !alive(c) {
            return Ok(());
        }
        step(c)?;
        if let Some(id) = blk["id"].as_str() {
            let mut s = state();
            s.rev += 1;
            let r = s.rev;
            s.fired.push_front((r, c.id.clone(), id.to_string()));
            s.fired.truncate(200);
        }
        match blk["type"].as_str().unwrap_or_default() {
            "controls_if" => {
                let n = blk.pointer("/extraState/elseIfCount").and_then(|v| v.as_u64()).unwrap_or(0);
                let mut done = false;
                for i in 0..=n {
                    if truth(&val(c, input(blk, &format!("IF{i}")))?) {
                        run(c, input(blk, &format!("DO{i}")))?;
                        done = true;
                        break;
                    }
                }
                if !done && blk.pointer("/extraState/hasElse").and_then(|v| v.as_bool()).unwrap_or(false) {
                    run(c, input(blk, "ELSE"))?;
                }
            }
            "controls_repeat_ext" => {
                let n = num(&val(c, input(blk, "TIMES"))?).clamp(0.0, 10000.0) as u32;
                for _ in 0..n {
                    if !alive(c) {
                        break;
                    }
                    run(c, input(blk, "DO"))?;
                }
            }
            "controls_whileUntil" => {
                let until = fs(blk, "MODE") == "UNTIL";
                while alive(c) && truth(&val(c, input(blk, "BOOL"))?) != until {
                    run(c, input(blk, "DO"))?;
                }
            }
            "wbs_wait" => {
                let end = Instant::now() + Duration::from_millis(fnum(blk, "MS").clamp(0.0, 3.6e6) as u64);
                while Instant::now() < end && alive(c) {
                    std::thread::sleep(Duration::from_millis(20).min(end.saturating_duration_since(Instant::now())));
                }
                c.steps = 0;
            }
            "wbs_flip" => {
                let name = fs(blk, "NAME");
                let now = state().mine.get(&c.id).and_then(|m| m.get(&name)).map(truth).unwrap_or(false);
                set_mine(c, &name, json!(!now));
            }
            "wbs_latch" => {
                let name = fs(blk, "NAME");
                if truth(&val(c, input(blk, "RESET"))?) {
                    set_mine(c, &name, json!(false));
                } else if truth(&val(c, input(blk, "SET"))?) {
                    set_mine(c, &name, json!(true));
                }
            }
            "wbs_set_tally" => {
                let v = val(c, input(blk, "V"))?;
                set_mine(c, &fs(blk, "NAME"), if v.is_null() { json!(false) } else { v });
            }
            "wbs_show" => {
                let v = val(c, input(blk, "V"))?;
                let text = match v { Value::String(s) => s, v => v.to_string() };
                say(&mut state(), &c.name, &text, "show");
            }
            "wbs_post" => {
                let path = fs(blk, "PATH");
                let body = fs(blk, "BODY").replace("$v", &trim_num(c.midi));
                match serde_json::from_str::<Value>(if body.trim().is_empty() { "{}" } else { &body }) {
                    Ok(v) => write(c, format!("POST {path} {body}"), || post(&path, &v)),
                    Err(_) => say(&mut state(), &c.name, &format!("POST {path}: the body is not JSON ({body})"), "error"),
                }
            }
            "wbs_is12_set" => {
                let v = val(c, input(blk, "V"))?;
                let set = json!({"set": {"href": fs(blk, "HREF"), "oid": fnum(blk, "OID") as u64,
                    "id": {"level": fnum(blk, "LEVEL") as u64, "index": fnum(blk, "INDEX") as u64}, "value": v}});
                write(c, format!("IS-12 set {} object {} {}p{} = {v}", fs(blk, "HREF"), fs(blk, "OID"), fs(blk, "LEVEL"), fs(blk, "INDEX")), || post("/api/is12", &set));
            }
            "wbs_midi_send" => {
                let v = num(&val(c, input(blk, "V"))?).round().clamp(0.0, 127.0) as u8;
                let (kind, n, ch, port) = (fs(blk, "KIND"), fnum(blk, "NUM") as u8, fnum(blk, "CH") as u8, fs(blk, "PORT"));
                let bytes = midi::message(&kind, n, v, ch);
                write(c, format!("MIDI {kind} {n} = {v} ch {ch} → {port}"), || midi::send(&port, &bytes));
            }
            _ => {
                val(c, Some(blk))?;
            }
        }
        b = blk.pointer("/next/block");
    }
    Ok(())
}
/// A query value, percent-encoded.
fn quote(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}
fn trim_num(x: f64) -> String {
    if x.fract() == 0.0 { format!("{}", x as i64) } else { format!("{x}") }
}

/// Start the script under a hat in a thread of its own (not again while it is still running).
fn fire(p: &Program, hat: &Value, why: String, midi_value: f64) {
    let Some(first) = hat.pointer("/next/block").cloned() else { return };
    let hid = format!("{}:{}", p.id, hat["id"].as_str().unwrap_or_default());
    let epoch = {
        let mut s = state();
        if !s.running.insert(hid.clone()) {
            return;
        }
        say(&mut s, &p.name, &why, "fire");
        s.rev += 1;
        let r = s.rev;
        s.fired.push_front((r, p.id.clone(), hat["id"].as_str().unwrap_or_default().to_string()));
        s.epoch.get(&p.id).copied().unwrap_or(0)
    };
    let (id, name) = (p.id.clone(), p.name.clone());
    let spawned = std::thread::Builder::new().name("logic-script".into()).stack_size(8 << 20).spawn(move || {
        let mut c = Ctx { id, name, epoch, steps: 0, depth: 0, midi: midi_value };
        if let Err(e) = run(&mut c, Some(&first)) {
            say(&mut state(), &c.name, &format!("stopped: {e}"), "stop");
        }
        state().running.remove(&hid);
    });
    if let Err(e) = spawned {
        wbs_log::warn("logic", &format!("script not started: {e}"));
    }
}

fn active() -> Vec<Program> {
    state().programs.iter().filter(|p| p.mode != Mode::Off).cloned().collect()
}

/// One tick: read what the events watch, then fire what changed.
fn tick() {
    let on = active();
    if on.is_empty() {
        return;
    }
    // the tallies' changes since the last read
    let since = state().tally_rev;
    if let Some(d) = get("/api/is07", &format!("since={since}")) {
        let mut s = state();
        let list: Vec<Value> = match &d["tallies"] {
            Value::Array(a) => a.clone(),
            Value::Object(o) => o.values().cloned().collect(),
            _ => vec![],
        };
        for t in list {
            if let Some(p) = t["path"].as_str() {
                s.tallies.insert(p.to_string(), t["value"].clone());
            }
        }
        s.tally_rev = d["rev"].as_u64().unwrap_or(s.tally_rev);
        s.wild = d["wild"].clone();
        s.rx = d["rx"].clone();
    }
    let ticks = {
        let mut s = state();
        s.ticks += 1;
        s.ticks
    };
    // IS-12 devices and API values a program reads: once a second
    if ticks % 10 == 1 {
        let (hrefs, paths): (Vec<String>, Vec<String>) = {
            let s = state();
            (s.is12.keys().cloned().collect(), s.api.keys().cloned().collect())
        };
        for h in hrefs {
            let q = format!("open={}", quote(&h));
            if let Some(objs) = get("/api/is12", &q).and_then(|d| d.pointer("/receive/open/objects").cloned()) {
                if objs.as_array().map(|a| !a.is_empty()).unwrap_or(false) {
                    state().is12.insert(h, objs);
                }
            }
        }
        for p in paths {
            if let Some(v) = get(&p, "") {
                state().api.insert(p, v);
            }
        }
    }
    let now = Instant::now();
    for p in &on {
        for hat in p.tops() {
            let f = |k: &str| fs(&hat, k);
            let hid = format!("{}:{}", p.id, hat["id"].as_str().unwrap_or_default());
            match hat["type"].as_str().unwrap_or_default() {
                "wbs_when_every" => {
                    let ms = fnum(&hat, "MS").max(100.0);
                    let due = state().last_every.get(&hid).map(|t| t.elapsed().as_secs_f64() * 1000.0 >= ms).unwrap_or(true);
                    if due {
                        state().last_every.insert(hid, now);
                        fire(p, &hat, format!("every {} ms", f("MS")), 0.0);
                    }
                }
                "wbs_when_tally" => {
                    let (pat, edge) = (f("PATH"), f("EDGE"));
                    let hits: Vec<(String, bool)> = state().tallies.iter().filter(|(k, _)| matches(&pat, k)).map(|(k, v)| (k.clone(), truth(v))).collect();
                    let mut why = None;
                    {
                        let mut s = state();
                        for (path, on_now) in hits {
                            let key = format!("{hid}|{path}");
                            let was = s.seen.insert(key, on_now.to_string());
                            if let Some(was) = was {
                                if was != on_now.to_string() && why.is_none() && (edge == "change" || (edge == "on") == on_now) {
                                    why = Some(format!("{path} turned {}", if on_now { "on" } else { "off" }));
                                }
                            }
                        }
                    }
                    if let Some(w) = why {
                        fire(p, &hat, w, 0.0);
                    }
                }
                "wbs_when_is07" | "wbs_when_is12" | "wbs_when_api" => {
                    let v = {
                        let mut s = state();
                        match hat["type"].as_str().unwrap_or_default() {
                            "wbs_when_is07" => is07_value(&s, &f("SOURCE")),
                            "wbs_when_is12" => {
                                let v = is12_prop(s.is12.get(&f("HREF")), fnum(&hat, "OID") as u64, &f("PROP"));
                                s.is12.entry(f("HREF")).or_insert(Value::Null);
                                v
                            }
                            _ => {
                                let v = s.api.get(&f("PATH")).and_then(|v| pointer(v, &f("PTR")).cloned()).unwrap_or(Value::Null);
                                s.api.entry(f("PATH")).or_insert(Value::Null);
                                v
                            }
                        }
                    };
                    if v.is_null() {
                        continue;
                    }
                    let now = v.to_string();
                    let was = state().seen.insert(hid.clone(), now.clone());
                    if was.is_some_and(|w| w != now) {
                        let what = if hat["type"] == "wbs_when_is07" { f("SOURCE") } else if hat["type"] == "wbs_when_is12" { f("PROP") } else { format!("{} {}", f("PATH"), f("PTR")) };
                        fire(p, &hat, format!("{what} = {v}"), num(&v));
                    }
                }
                _ => {}
            }
        }
    }
}

/// A MIDI message from `port`: MIDI LEARN takes it, else every `when MIDI` that matches fires with its value.
fn on_midi(port: &str, bytes: &[u8]) {
    let Some((kind, n, v, ch)) = midi::parse(bytes) else { return };
    {
        let mut s = state();
        if s.learn {
            s.learn = false;
            s.rev += 1;
            s.learned = Some(json!({"rev": s.rev, "port": port, "kind": kind, "num": n, "ch": ch, "value": v}));
            return;
        }
    }
    for p in active() {
        for hat in p.tops() {
            if hat["type"] != "wbs_when_midi" || fs(&hat, "KIND") != kind || fnum(&hat, "NUM") as u8 != n || fnum(&hat, "CH") as u8 != ch {
                continue;
            }
            let want = fs(&hat, "PORT");
            if want != "*" && !want.is_empty() && want != port {
                continue;
            }
            fire(&p, &hat, format!("MIDI {kind} {n} = {v} ch {ch} from {port}"), v as f64);
        }
    }
}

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
        // what its events saw is forgotten, and its own tallies (a value only simulated was never published): it
        // starts from what is there now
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

/// POST /api/logic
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

/// GET /api/logic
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

/// LOGIC's devices (GET /api/plugins): every program (on while simulated or armed) and its MIDI client (the ports it
/// has open). Cheap: the state under its lock and the open ports (no MIDI port scan).
pub fn devices() -> Vec<wbs_plugin::Device> {
    let progs = state().programs.clone();
    devices_of(&progs, midi::open())
}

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

/// Start-up: the programs from logic.json, the tick thread, MIDI in while a program is on.
pub fn start() {
    load();
    std::thread::Builder::new()
        .name("logic".into())
        .spawn(|| {
            let mut last_ports = Instant::now() - Duration::from_secs(10);
            let mut listening = false;
            loop {
                let on = !active().is_empty();
                // a program on holds the Tap awake with no page open (wbs_common::demand)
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

    #[test]
    fn patterns() {
        assert!(matches("faders/*/CH ON", "faders/M470F fader 3/CH ON"));
        assert!(!matches("faders/*/CH ON", "faders/a/b/CH ON"));
        assert!(matches("faders/**", "faders/a/b/CH ON"));
        assert!(matches("tap/sig/wbs-*", "tap/sig/wbs-arena-mix"));
        assert!(!matches("tap/sig/wbs-*", "tap/sig/other"));
        assert!(matches("a/b", "a/b"));
    }

    #[test]
    fn truths_and_pointers() {
        assert!(truth(&json!(1)) && !truth(&json!(0)) && !truth(&json!("false")) && truth(&json!("on")) && !truth(&Value::Null));
        let v = json!({"channels": [{"level_db": -10.0}, {"level_db": -3.5}]});
        assert_eq!(pointer(&v, "channels.1.level_db"), Some(&json!(-3.5)));
        assert_eq!(pointer(&v, "/channels/0/level_db"), Some(&json!(-10.0)));
    }

    #[test]
    fn values() {
        let mut c = Ctx { id: "t".into(), name: "T".into(), epoch: 0, steps: 0, depth: 0, midi: 64.0 };
        let b = json!({"type": "wbs_scale", "fields": {"A": 0, "B": 127, "C": -60, "D": 10}, "inputs": {"X": {"block": {"type": "wbs_midi_value"}}}});
        let v = num(&val(&mut c, Some(&b)).unwrap());
        assert!((v - (-60.0 + 64.0 / 127.0 * 70.0)).abs() < 1e-9);
        let x = json!({"type": "wbs_xor", "inputs": {"A": {"shadow": {"type": "logic_boolean", "fields": {"BOOL": "TRUE"}}}, "B": {"block": {"type": "logic_boolean", "fields": {"BOOL": "FALSE"}}}}});
        assert_eq!(val(&mut c, Some(&x)).unwrap(), json!(true));
        let cmp = json!({"type": "logic_compare", "fields": {"OP": "GT"}, "inputs": {"A": {"block": {"type": "math_number", "fields": {"NUM": 3}}}, "B": {"block": {"type": "math_number", "fields": {"NUM": 2}}}}});
        assert_eq!(val(&mut c, Some(&cmp)).unwrap(), json!(true));
    }

    #[test]
    fn a_loop_that_never_ends_is_stopped() {
        let mut c = Ctx { id: "t".into(), name: "T".into(), epoch: 0, steps: 0, depth: 0, midi: 0.0 };
        let mut deep = json!({"type": "math_number", "fields": {"NUM": 1}});
        for _ in 0..300 {
            deep = json!({"type": "logic_negate", "inputs": {"BOOL": {"block": deep}}});
        }
        assert!(val(&mut c, Some(&deep)).is_err());
        // and a wide one: 1,100 blocks in a row
        let mut c = Ctx { id: "t".into(), name: "T".into(), epoch: 0, steps: 0, depth: 0, midi: 0.0 };
        let wide = json!({"type": "math_arithmetic", "fields": {"OP": "ADD"}});
        for _ in 0..1100 {
            let _ = val(&mut c, Some(&wide));
        }
        assert!(val(&mut c, Some(&wide)).is_err());
    }
}
