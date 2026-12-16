// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The block interpreter: it runs the script under a hat block in a thread, block by block, and gives the value of
//! each value block.
//!
//! Why a separate file: the interpreter is one job, apart from the events that start a script (events.rs) and the
//! API (lib.rs). lib.rs and events.rs call `fire`.

use crate::routes::{get, post};
use crate::values::{fnum, fs, input, is07_value, is12_prop, num, pointer, truth};
use crate::{matches, midi, say, state, Mode, Program};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// The most blocks that one script runs with no wait between them.
///
/// Why: a loop that never ends must stop with an error and must not hold the Tap. A wait block sets the count to 0.
const STEP_LIMIT: u32 = 1000;
/// The most levels of blocks inside blocks. Why: a deeper script is refused, so that the stack cannot overflow.
const DEPTH_LIMIT: u32 = 200;

/// The context of one running script: its program, its run (epoch), its counts and the MIDI value that fired it.
///
/// Why: each script thread has its own counts and its own MIDI value.
struct Ctx {
    id: String,
    name: String,
    /// The program's run when the script started. When the mode changes, the epoch changes and the script stops.
    epoch: u64,
    steps: u32,
    depth: u32,
    midi: f64,
}

/// Gives the mode of program `id` (OFF when there is no such program). Why: `write` writes only when ARMED.
fn mode_of(id: &str) -> Mode {
    state().programs.iter().find(|p| p.id == id).map(|p| p.mode.clone()).unwrap_or(Mode::Off)
}

/// Tells if the script can go on: its run is the program's current run, and the program is not OFF.
///
/// Why: OFF, PANIC or a new mode must stop the scripts that still run (a script can wait for a long time).
fn alive(c: &Ctx) -> bool {
    let s = state();
    s.epoch.get(&c.id).copied().unwrap_or(0) == c.epoch && s.programs.iter().any(|p| p.id == c.id && p.mode != Mode::Off)
}

/// Counts one block. More than STEP_LIMIT blocks with no wait gives an error.
///
/// Why: a loop that never ends must stop the script and write the reason in the log.
fn step(c: &mut Ctx) -> Result<(), String> {
    c.steps += 1;
    if c.steps > STEP_LIMIT {
        return Err("more than 1,000 blocks in one go: a loop that never ends?".into());
    }
    Ok(())
}

/// Gives the value of a value block (null for no block). It counts the step and the depth.
///
/// Why: each input of a block is a value block. The limits stop a script that is too wide or too deep.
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

/// Gives the value of one value block by its type (logic, math, text, tallies, MIDI, IS-12, IS-07, API).
/// An unknown type gives null.
///
/// Why: this is the meaning of each value block on the XTM's LOGIC canvas. An IS-12 or API block also adds its
/// device or path to the list that the tick reads each 1 s.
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
        "wbs_panel_value" => {
            let id = fs(b, "CONTROL");
            let known = state().panel.get(&id).cloned();
            // Before the first tick of a program (its "when this program starts" hat) the values are not read yet.
            known.or_else(|| get("/api/touchpanel/values", "").and_then(|d| d["by"].get(&id).cloned())).unwrap_or(Value::Null)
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

/// Gives a name that is safe in a tally path: "/" becomes "-", and an empty name becomes "program".
///
/// Why: a program's tallies have the path logic/<program>/<name>. A "/" in a name must not add a part.
fn slug(s: &str) -> String {
    let t = s.trim().replace('/', "-");
    if t.is_empty() { "program".into() } else { t }
}

/// Does a write: the real write when the program is ARMED, else only a "would …" line in the log.
///
/// Why: SIMULATE runs each block on the live values and writes nothing. The user sees what ARMED would do.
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

/// Sets one of the program's own tallies. When ARMED, it publishes the tally as the IS-07 source
/// logic/<program>/<name>.
///
/// Why: a program's own tallies are its outputs on the IS-07 node. A value with no change writes nothing.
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

/// Runs a stack of blocks one level deeper. More than DEPTH_LIMIT levels gives an error.
///
/// Why: the IF, REPEAT and WHILE blocks hold a stack inside them. The limit stops a script that is too deep.
fn run(c: &mut Ctx, b: Option<&Value>) -> Result<(), String> {
    if c.depth >= DEPTH_LIMIT {
        return Err(format!("blocks nested more than {DEPTH_LIMIT} deep"));
    }
    c.depth += 1;
    let r = run_stack(c, b);
    c.depth -= 1;
    r
}

/// Runs a stack of statement blocks in order, until the end or until the script must stop. Each block goes into the
/// "fired" list, so that the canvas can show it glow.
///
/// Why: this is the meaning of each statement block on the XTM's LOGIC canvas (IF, REPEAT, WHILE, WAIT, FLIP,
/// LATCH, SET TALLY, SHOW, POST, IS-12 SET, MIDI SEND).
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
            "wbs_panel_set" => {
                let (id, v) = (fs(blk, "CONTROL"), val(c, input(blk, "V"))?);
                write(c, format!("set {id} = {v}"), || post("/api/touchpanel", &json!({"set": {"id": id.as_str(), "value": v}})));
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

/// Gives a number as text with no ".0" when it is whole (64, not 64.0).
///
/// Why: a POST body replaces "$v" with the MIDI value. A whole number must stay an integer in the JSON.
fn trim_num(x: f64) -> String {
    if x.fract() == 0.0 { format!("{}", x as i64) } else { format!("{x}") }
}

/// Starts the script under a hat block in its own thread. It does not start the script again while it still runs.
///
/// Why: a script can wait for a long time. Its own thread keeps the tick and the other scripts going.
/// The thread has an 8 MiB stack for deep scripts.
pub(crate) fn fire(p: &Program, hat: &Value, why: String, midi_value: f64) {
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

#[cfg(test)]
mod tests {
    use super::*;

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
        // A wide script: 1,100 blocks in a row.
        let mut c = Ctx { id: "t".into(), name: "T".into(), epoch: 0, steps: 0, depth: 0, midi: 0.0 };
        let wide = json!({"type": "math_arithmetic", "fields": {"OP": "ADD"}});
        for _ in 0..1100 {
            let _ = val(&mut c, Some(&wide));
        }
        assert!(val(&mut c, Some(&wide)).is_err());
    }
}
