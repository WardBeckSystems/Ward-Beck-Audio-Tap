// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The block interpreter: it runs the script under a hat block in a thread, block by block, and gives the value of
//! each value block.
//!
//! Why a separate file: the interpreter is one job, apart from the events that start a script (events.rs) and the
//! API (Application Programming Interface) in lib.rs. lib.rs and events.rs call `fire`.

use crate::routes::{get, post};
use crate::values::{field_number, field_text, input, is07_value, is12_property, number_of, pointer, truth};
use crate::{matches, midi, say, state, Mode, Program};
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// The most blocks that one script runs with no wait between them.
///
/// Why: a loop that never ends must stop with an error and must not hold the Tap. A wait block sets the count to 0.
const STEP_LIMIT: u32 = 1000;
/// The most levels of blocks inside blocks. Why: a deeper script is refused, so that the stack cannot overflow.
const DEPTH_LIMIT: u32 = 200;

/// The context of one running script: its program, its run (epoch), its counts and the MIDI (Musical Instrument Digital Interface) value that fired it.
///
/// Why: each script thread has its own counts and its own MIDI value.
struct ScriptContext {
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
    state().programs.iter().find(|program| program.id == id).map(|program| program.mode.clone()).unwrap_or(Mode::Off)
}

/// Tells if the script can go on: its run is the program's current run, and the program is not OFF.
///
/// Why: OFF, PANIC or a new mode must stop the scripts that still run (a script can wait for a long time).
fn alive(context: &ScriptContext) -> bool {
    let state_now = state();
    state_now.epoch.get(&context.id).copied().unwrap_or(0) == context.epoch && state_now.programs.iter().any(|program| program.id == context.id && program.mode != Mode::Off)
}

/// Counts one block. More than STEP_LIMIT blocks with no wait gives an error.
///
/// Why: a loop that never ends must stop the script and write the reason in the log.
fn step(context: &mut ScriptContext) -> Result<(), String> {
    context.steps += 1;
    if context.steps > STEP_LIMIT {
        return Err("more than 1,000 blocks in one go: a loop that never ends?".into());
    }
    Ok(())
}

/// Gives the value of a value block (null for no block). It counts the step and the depth.
///
/// Why: each input of a block is a value block. The limits stop a script that is too wide or too deep.
fn value_of_block(context: &mut ScriptContext, block: Option<&Value>) -> Result<Value, String> {
    let Some(block) = block else { return Ok(Value::Null) };
    step(context)?;
    if context.depth >= DEPTH_LIMIT {
        return Err(format!("blocks nested more than {DEPTH_LIMIT} deep"));
    }
    context.depth += 1;
    let value = value_by_type(context, block);
    context.depth -= 1;
    value
}

/// Gives the value of one value block: the script's context and the block.
type ValueFunction = fn(&mut ScriptContext, &Value) -> Result<Value, String>;

/// The function of each value block, by the block's type name (logic, math, text, tallies, MIDI, IS-12, IS-07, API).
///
/// Why: this is the meaning of each value block on the XTM (Ward-Beck XTM console)'s LOGIC canvas.
const VALUE_BLOCK_TYPES: &[(&str, ValueFunction)] = &[
    ("logic_boolean", |_, block| Ok(json!(field_text(block, "BOOL") == "TRUE"))),
    ("logic_negate", |context, block| Ok(json!(!truth(&value_of_block(context, input(block, "BOOL"))?)))),
    ("logic_operation", logic_operation),
    ("wbs_xor", |context, block| Ok(json!(truth(&value_of_block(context, input(block, "A"))?) != truth(&value_of_block(context, input(block, "B"))?)))),
    ("logic_compare", compare),
    ("math_number", |_, block| Ok(json!(field_number(block, "NUM")))),
    ("text", |_, block| Ok(json!(field_text(block, "TEXT")))),
    ("math_arithmetic", arithmetic),
    ("wbs_tally", |_, block| Ok(json!(state().tallies.get(&field_text(block, "PATH")).map(truth).unwrap_or(false)))),
    ("wbs_any_of", any_of),
    ("wbs_edge", edge),
    ("wbs_held", held),
    ("wbs_my_tally", |context, block| Ok(json!(state().mine.get(&context.id).and_then(|mine| mine.get(&field_text(block, "NAME"))).map(truth).unwrap_or(false)))),
    ("wbs_midi_value", |context, _| Ok(json!(context.midi))),
    ("wbs_scale", scale),
    ("wbs_is12_value", is12_value),
    ("wbs_panel_value", panel_value),
    ("wbs_is07_value", |_, block| Ok(is07_value(&state(), &field_text(block, "SOURCE")))),
    ("wbs_api_value", api_value),
];

/// Gives the value of one value block by its type. An unknown type gives null.
///
/// Why: `value_of_block` counts and limits; the table says what each type gives.
fn value_by_type(context: &mut ScriptContext, block: &Value) -> Result<Value, String> {
    let kind = block["type"].as_str().unwrap_or_default();
    match VALUE_BLOCK_TYPES.iter().find(|(known, _)| *known == kind) {
        Some((_, value_function)) => value_function(context, block),
        None => Ok(Value::Null),
    }
}

/// AND and OR. The second input is read only when the first one does not decide.
fn logic_operation(context: &mut ScriptContext, block: &Value) -> Result<Value, String> {
    let first = truth(&value_of_block(context, input(block, "A"))?);
    Ok(json!(if field_text(block, "OP") == "AND" { first && truth(&value_of_block(context, input(block, "B"))?) } else { first || truth(&value_of_block(context, input(block, "B"))?) }))
}

/// The comparisons: equal, not equal, less and greater. Equality is by number when one side is a number, else by value.
fn compare(context: &mut ScriptContext, block: &Value) -> Result<Value, String> {
    let (left, right) = (value_of_block(context, input(block, "A"))?, value_of_block(context, input(block, "B"))?);
    let (first, second) = (number_of(&left), number_of(&right));
    let same = if left.is_number() || right.is_number() { first == second } else { left == right };
    Ok(json!(match field_text(block, "OP").as_str() {
        "EQ" => same,
        "NEQ" => !same,
        "LT" => first < second,
        "LTE" => first <= second,
        "GT" => first > second,
        "GTE" => first >= second,
        _ => false,
    }))
}

/// ADD, MINUS, MULTIPLY, DIVIDE and POWER. A division by 0 gives 0.
fn arithmetic(context: &mut ScriptContext, block: &Value) -> Result<Value, String> {
    let (first, second) = (number_of(&value_of_block(context, input(block, "A"))?), number_of(&value_of_block(context, input(block, "B"))?));
    Ok(json!(match field_text(block, "OP").as_str() {
        "ADD" => first + second,
        "MINUS" => first - second,
        "MULTIPLY" => first * second,
        "DIVIDE" if second != 0.0 => first / second,
        "POWER" => first.powf(second),
        _ => 0.0,
    }))
}

/// Any (or all) of the tallies that match a pattern.
fn any_of(_context: &mut ScriptContext, block: &Value) -> Result<Value, String> {
    let pattern = field_text(block, "PATH");
    let state_now = state();
    let on: Vec<bool> = state_now.tallies.iter().filter(|(path, _)| matches(&pattern, path)).map(|(_, value)| truth(value)).collect();
    Ok(json!(if field_text(block, "HOW") == "all" { !on.is_empty() && on.iter().all(|left| *left) } else { on.iter().any(|left| *left) }))
}

/// True at the moment its input turns on (or off).
fn edge(context: &mut ScriptContext, block: &Value) -> Result<Value, String> {
    let now = truth(&value_of_block(context, input(block, "A"))?);
    let id = block["id"].as_str().unwrap_or_default().to_string();
    let mut state_now = state();
    let was = *state_now.edge.get(&id).unwrap_or(&now);
    state_now.edge.insert(id, now);
    Ok(json!(if field_text(block, "EDGE") == "off" { was && !now } else { !was && now }))
}

/// True once its input has been on for the block's time.
fn held(context: &mut ScriptContext, block: &Value) -> Result<Value, String> {
    let now = truth(&value_of_block(context, input(block, "A"))?);
    let id = block["id"].as_str().unwrap_or_default().to_string();
    let mut state_now = state();
    Ok(if !now {
        state_now.held.remove(&id);
        json!(false)
    } else {
        let since = *state_now.held.entry(id).or_insert_with(Instant::now);
        json!(since.elapsed().as_secs_f64() * 1000.0 >= field_number(block, "MS"))
    })
}

/// Maps its input from the range A … B to C … D, and keeps it inside.
fn scale(context: &mut ScriptContext, block: &Value) -> Result<Value, String> {
    let left = number_of(&value_of_block(context, input(block, "X"))?);
    let (first, second, low, high) = (field_number(block, "A"), field_number(block, "B"), field_number(block, "C"), field_number(block, "D"));
    let fraction = if second == first { 0.0 } else { ((left - first) / (second - first)).clamp(0.0, 1.0) };
    Ok(json!(low + fraction * (high - low)))
}

/// A property of an IS-12 object. The device goes into the list that the tick reads each 1 s.
fn is12_value(_context: &mut ScriptContext, block: &Value) -> Result<Value, String> {
    let href = field_text(block, "HREF");
    let mut state_now = state();
    let value = is12_property(state_now.is12.get(&href), field_number(block, "OID") as u64, &field_text(block, "PROP"));
    state_now.is12.entry(href).or_insert(Value::Null);
    Ok(value)
}

/// The value of a control of the touch panel.
fn panel_value(_context: &mut ScriptContext, block: &Value) -> Result<Value, String> {
    let id = field_text(block, "CONTROL");
    let known = state().panel.get(&id).cloned();
    // Before the first tick of a program (its "when this program starts" hat) the values are not read yet.
    Ok(known.or_else(|| get("/api/touchpanel/values", "").and_then(|answer| answer["by"].get(&id).cloned())).unwrap_or(Value::Null))
}

/// A value of an API (Application Programming Interface) path's JSON. The path goes into the list that the tick reads.
fn api_value(_context: &mut ScriptContext, block: &Value) -> Result<Value, String> {
    let path = field_text(block, "PATH");
    let mut state_now = state();
    let value = state_now.api.get(&path).and_then(|value| pointer(value, &field_text(block, "PTR")).cloned()).unwrap_or(Value::Null);
    state_now.api.entry(path).or_insert(Value::Null);
    Ok(value)
}

/// Gives a name that is safe in a tally path: "/" becomes "-", and an empty name becomes "program".
///
/// Why: a program's tallies have the path logic/<program>/<name>. A "/" in a name must not add a part.
fn slug(name: &str) -> String {
    let trimmed = name.trim().replace('/', "-");
    if trimmed.is_empty() { "program".into() } else { trimmed }
}

/// Does a write: the real write when the program is ARMED, else only a "would …" line in the log.
///
/// Why: SIMULATE runs each block on the live values and writes nothing. The user sees what ARMED would do.
fn write(context: &ScriptContext, what: String, action: impl FnOnce() -> Result<(), String>) {
    if mode_of(&context.id) != Mode::Armed {
        say(&mut state(), &context.name, &format!("would {what}"), "would");
        return;
    }
    match action() {
        Ok(()) => say(&mut state(), &context.name, &what, "write"),
        Err(error) => say(&mut state(), &context.name, &format!("{what}: FAILED ({error})"), "error"),
    }
}

/// Sets one of the program's own tallies. When ARMED, it publishes the tally as the IS-07 source
/// logic/<program>/<name>.
///
/// Why: a program's own tallies are its outputs on the IS-07 node. A value with no change writes nothing.
fn set_mine(context: &ScriptContext, name: &str, value: Value) {
    {
        let mut state_now = state();
        let mine = state_now.mine.entry(context.id.clone()).or_default();
        if mine.get(name) == Some(&value) {
            return;
        }
        mine.insert(name.to_string(), value.clone());
    }
    let path = format!("logic/{}/{}", slug(&context.name), slug(name));
    let body = json!({"lamps": {path.clone(): {"label": format!("LOGIC {} · {name}", context.name), "group": "LOGIC", "value": value}}});
    write(context, format!("set {path} = {value}"), || post("/api/is07", &body));
}

/// Runs a stack of blocks one level deeper. More than DEPTH_LIMIT levels gives an error.
///
/// Why: the IF, REPEAT and WHILE blocks hold a stack inside them. The limit stops a script that is too deep.
fn run(context: &mut ScriptContext, block: Option<&Value>) -> Result<(), String> {
    if context.depth >= DEPTH_LIMIT {
        return Err(format!("blocks nested more than {DEPTH_LIMIT} deep"));
    }
    context.depth += 1;
    let result = run_stack(context, block);
    context.depth -= 1;
    result
}

/// Runs a stack of statement blocks in order, until the end or until the script must stop. Each block goes into the
/// "fired" list, so that the canvas can show it glow.
///
/// Why: this is the meaning of each statement block on the XTM's LOGIC canvas (IF, REPEAT, WHILE, WAIT, FLIP,
/// LATCH, SET TALLY, SHOW, POST, IS-12 SET, MIDI SEND).
fn run_stack(context: &mut ScriptContext, mut next: Option<&Value>) -> Result<(), String> {
    while let Some(block) = next {
        if !alive(context) {
            return Ok(());
        }
        step(context)?;
        if let Some(id) = block["id"].as_str() {
            let mut state_now = state();
            state_now.revision += 1;
            let revision = state_now.revision;
            state_now.fired.push_front((revision, context.id.clone(), id.to_string()));
            state_now.fired.truncate(200);
        }
        match block["type"].as_str().unwrap_or_default() {
            "controls_if" => {
                let count = block.pointer("/extraState/elseIfCount").and_then(|value| value.as_u64()).unwrap_or(0);
                let mut done = false;
                for index in 0..=count {
                    if index > 0 {
                        step(context)?; // the script gives the count: an empty ELSE IF is a step too
                    }
                    if truth(&value_of_block(context, input(block, &format!("IF{index}")))?) {
                        run(context, input(block, &format!("DO{index}")))?;
                        done = true;
                        break;
                    }
                }
                if !done && block.pointer("/extraState/hasElse").and_then(|value| value.as_bool()).unwrap_or(false) {
                    run(context, input(block, "ELSE"))?;
                }
            }
            "controls_repeat_ext" => {
                let count = number_of(&value_of_block(context, input(block, "TIMES"))?).clamp(0.0, 10000.0) as u32;
                for _ in 0..count {
                    if !alive(context) {
                        break;
                    }
                    run(context, input(block, "DO"))?;
                }
            }
            "controls_whileUntil" => {
                let until = field_text(block, "MODE") == "UNTIL";
                while alive(context) && truth(&value_of_block(context, input(block, "BOOL"))?) != until {
                    step(context)?; // a loop with nothing in it never ends either
                    run(context, input(block, "DO"))?;
                }
            }
            "wbs_wait" => {
                let end = Instant::now() + Duration::from_millis(field_number(block, "MS").clamp(0.0, 3.6e6) as u64);
                while Instant::now() < end && alive(context) {
                    std::thread::sleep(Duration::from_millis(20).min(end.saturating_duration_since(Instant::now())));
                }
                context.steps = 0;
            }
            "wbs_flip" => {
                let name = field_text(block, "NAME");
                let now = state().mine.get(&context.id).and_then(|mine| mine.get(&name)).map(truth).unwrap_or(false);
                set_mine(context, &name, json!(!now));
            }
            "wbs_latch" => {
                let name = field_text(block, "NAME");
                if truth(&value_of_block(context, input(block, "RESET"))?) {
                    set_mine(context, &name, json!(false));
                } else if truth(&value_of_block(context, input(block, "SET"))?) {
                    set_mine(context, &name, json!(true));
                }
            }
            "wbs_set_tally" => {
                let value = value_of_block(context, input(block, "V"))?;
                set_mine(context, &field_text(block, "NAME"), if value.is_null() { json!(false) } else { value });
            }
            "wbs_show" => {
                let value = value_of_block(context, input(block, "V"))?;
                let text = match value { Value::String(text) => text, value => value.to_string() };
                say(&mut state(), &context.name, &text, "show");
            }
            "wbs_post" => {
                let path = field_text(block, "PATH");
                let body = field_text(block, "BODY").replace("$v", &trim_number(context.midi));
                match serde_json::from_str::<Value>(if body.trim().is_empty() { "{}" } else { &body }) {
                    Ok(value) => write(context, format!("POST {path} {body}"), || crate::routes::post_as(&context.id, &path, &value)),
                    Err(_) => say(&mut state(), &context.name, &format!("POST {path}: the body is not JSON ({body})"), "error"),
                }
            }
            "wbs_panel_set" => {
                let (id, value) = (field_text(block, "CONTROL"), value_of_block(context, input(block, "V"))?);
                write(context, format!("set {id} = {value}"), || post("/api/touchpanel", &json!({"set": {"id": id.as_str(), "value": value}})));
            }
            "wbs_is12_set" => {
                let value = value_of_block(context, input(block, "V"))?;
                let set = json!({"set": {"href": field_text(block, "HREF"), "oid": field_number(block, "OID") as u64,
                    "id": {"level": field_number(block, "LEVEL") as u64, "index": field_number(block, "INDEX") as u64}, "value": value}});
                write(context, format!("IS-12 set {} object {} {}p{} = {value}", field_text(block, "HREF"), field_text(block, "OID"), field_text(block, "LEVEL"), field_text(block, "INDEX")), || post("/api/is12", &set));
            }
            "wbs_midi_send" => {
                let value = number_of(&value_of_block(context, input(block, "V"))?).round().clamp(0.0, 127.0) as u8;
                let (kind, note_number, channel, port) = (field_text(block, "KIND"), field_number(block, "NUM") as u8, field_number(block, "CH") as u8, field_text(block, "PORT"));
                let bytes = midi::message(&kind, note_number, value, channel);
                write(context, format!("MIDI {kind} {note_number} = {value} ch {channel} → {port}"), || midi::send(&port, &bytes));
            }
            _ => {
                value_of_block(context, Some(block))?;
            }
        }
        next = block.pointer("/next/block");
    }
    Ok(())
}

/// Gives a number as text with no ".0" when it is whole (64, not 64.0).
///
/// Why: a POST body replaces "$v" with the MIDI value. A whole number must stay an integer in the JSON (JavaScript Object Notation).
fn trim_number(number: f64) -> String {
    if number.fract() == 0.0 { format!("{}", number as i64) } else { format!("{number}") }
}

/// Starts the script under a hat block in its own thread. It does not start the script again while it still runs.
///
/// Why: a script can wait for a long time. Its own thread keeps the tick and the other scripts going.
/// The thread has an 8 MiB stack for deep scripts.
pub(crate) fn fire(program: &Program, hat: &Value, why: String, midi_value: f64) {
    let Some(first) = hat.pointer("/next/block").cloned() else { return };
    let hat_key = format!("{}:{}", program.id, hat["id"].as_str().unwrap_or_default());
    let epoch = {
        let mut state_now = state();
        if !state_now.running.insert(hat_key.clone()) {
            return;
        }
        say(&mut state_now, &program.name, &why, "fire");
        state_now.revision += 1;
        let revision = state_now.revision;
        state_now.fired.push_front((revision, program.id.clone(), hat["id"].as_str().unwrap_or_default().to_string()));
        state_now.epoch.get(&program.id).copied().unwrap_or(0)
    };
    let (id, name) = (program.id.clone(), program.name.clone());
    let spawned = std::thread::Builder::new().name("logic-script".into()).stack_size(8 << 20).spawn(move || {
        let mut context = ScriptContext { id, name, epoch, steps: 0, depth: 0, midi: midi_value };
        if let Err(error) = run(&mut context, Some(&first)) {
            say(&mut state(), &context.name, &format!("stopped: {error}"), "stop");
        }
        state().running.remove(&hat_key);
    });
    if let Err(error) = spawned {
        wbs_log::warn("logic", &format!("script not started: {error}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values() {
        let mut context = ScriptContext { id: "t".into(), name: "T".into(), epoch: 0, steps: 0, depth: 0, midi: 64.0 };
        let scale = json!({"type": "wbs_scale", "fields": {"A": 0, "B": 127, "C": -60, "D": 10}, "inputs": {"X": {"block": {"type": "wbs_midi_value"}}}});
        let value = number_of(&value_of_block(&mut context, Some(&scale)).unwrap());
        assert!((value - (-60.0 + 64.0 / 127.0 * 70.0)).abs() < 1e-9);
        let exclusive_or = json!({"type": "wbs_xor", "inputs": {"A": {"shadow": {"type": "logic_boolean", "fields": {"BOOL": "TRUE"}}}, "B": {"block": {"type": "logic_boolean", "fields": {"BOOL": "FALSE"}}}}});
        assert_eq!(value_of_block(&mut context, Some(&exclusive_or)).unwrap(), json!(true));
        let compare = json!({"type": "logic_compare", "fields": {"OP": "GT"}, "inputs": {"A": {"block": {"type": "math_number", "fields": {"NUM": 3}}}, "B": {"block": {"type": "math_number", "fields": {"NUM": 2}}}}});
        assert_eq!(value_of_block(&mut context, Some(&compare)).unwrap(), json!(true));
    }

    /// The empty branches of an IF and the passes of an empty loop count as steps.
    #[test]
    fn empty_branches_and_loops_are_stopped() {
        state().programs.push(crate::Program { id: "empty".into(), name: "EMPTY".into(), mode: Mode::Simulate, workspace: Value::Null });
        let script = || ScriptContext { id: "empty".into(), name: "EMPTY".into(), epoch: 0, steps: 0, depth: 0, midi: 0.0 };
        let branches = |count: u64| json!({"type": "controls_if", "extraState": {"elseIfCount": count}});
        assert!(run(&mut script(), Some(&branches(3))).is_ok());
        assert!(run(&mut script(), Some(&branches(5_000))).is_err());
        let endless = json!({"type": "controls_whileUntil", "fields": {"MODE": "UNTIL"}});
        assert!(run(&mut script(), Some(&endless)).is_err());
        state().programs.retain(|program| program.id != "empty");
    }

    #[test]
    fn a_loop_that_never_ends_is_stopped() {
        let mut context = ScriptContext { id: "t".into(), name: "T".into(), epoch: 0, steps: 0, depth: 0, midi: 0.0 };
        let mut deep = json!({"type": "math_number", "fields": {"NUM": 1}});
        for _ in 0..300 {
            deep = json!({"type": "logic_negate", "inputs": {"BOOL": {"block": deep}}});
        }
        assert!(value_of_block(&mut context, Some(&deep)).is_err());
        // A wide script: 1,100 blocks in a row.
        let mut context = ScriptContext { id: "t".into(), name: "T".into(), epoch: 0, steps: 0, depth: 0, midi: 0.0 };
        let wide = json!({"type": "math_arithmetic", "fields": {"OP": "ADD"}});
        for _ in 0..1100 {
            let _ = value_of_block(&mut context, Some(&wide));
        }
        assert!(value_of_block(&mut context, Some(&wide)).is_err());
    }

    /// The names of the value blocks. An unknown name gives null.
    const VALUE_BLOCKS: [&str; 19] = [
        "logic_boolean", "logic_negate", "logic_operation", "wbs_xor", "logic_compare", "math_number", "text", "math_arithmetic", "wbs_tally", "wbs_any_of",
        "wbs_edge", "wbs_held", "wbs_my_tally", "wbs_midi_value", "wbs_scale", "wbs_is12_value", "wbs_panel_value", "wbs_is07_value", "wbs_api_value",
    ];

    /// Puts the values that the blocks of `each_value_block_name_reaches_its_own_value` read into the state.
    fn seed_state() {
        let mut state_now = state();
        state_now.tallies.insert("seed/one/on".into(), json!(true));
        state_now.tallies.insert("seed/two/on".into(), json!(false));
        state_now.mine.entry("seed".into()).or_default().insert("LAMP".into(), json!("on"));
        state_now.is12.insert("seed-device".into(), json!([{"oid": 7, "props": [{"name": "gain", "value": 3.5}]}]));
        state_now.panel.insert("seed-knob".into(), json!(42));
        state_now.tally_in = json!({"source_id": "seed-source", "value": "lit"});
        state_now.api.insert("/api/seed".into(), json!({"level": {"db": -6}}));
    }

    #[test]
    fn each_value_block_name_reaches_its_own_value() {
        seed_state();
        let mut context = ScriptContext { id: "seed".into(), name: "SEED".into(), epoch: 0, steps: 0, depth: 0, midi: 99.0 };
        let number = |value: f64| json!({"block": {"type": "math_number", "fields": {"NUM": value}}});
        let boolean = |value: &str| json!({"block": {"type": "logic_boolean", "fields": {"BOOL": value}}});
        let cases = [
            (json!({"type": "logic_boolean", "fields": {"BOOL": "TRUE"}}), json!(true)),
            (json!({"type": "logic_negate", "inputs": {"BOOL": boolean("TRUE")}}), json!(false)),
            (json!({"type": "logic_operation", "fields": {"OP": "AND"}, "inputs": {"A": boolean("TRUE"), "B": boolean("FALSE")}}), json!(false)),
            (json!({"type": "logic_operation", "fields": {"OP": "OR"}, "inputs": {"A": boolean("TRUE"), "B": boolean("FALSE")}}), json!(true)),
            (json!({"type": "wbs_xor", "inputs": {"A": boolean("TRUE"), "B": boolean("TRUE")}}), json!(false)),
            (json!({"type": "math_number", "fields": {"NUM": 2.5}}), json!(2.5)),
            (json!({"type": "text", "fields": {"TEXT": "hello"}}), json!("hello")),
            (json!({"type": "wbs_tally", "fields": {"PATH": "seed/one/on"}}), json!(true)),
            (json!({"type": "wbs_tally", "fields": {"PATH": "seed/none"}}), json!(false)),
            (json!({"type": "wbs_any_of", "fields": {"PATH": "seed/*/on", "HOW": "any"}}), json!(true)),
            (json!({"type": "wbs_any_of", "fields": {"PATH": "seed/*/on", "HOW": "all"}}), json!(false)),
            (json!({"type": "wbs_any_of", "fields": {"PATH": "absent/*", "HOW": "all"}}), json!(false)),
            (json!({"type": "wbs_my_tally", "fields": {"NAME": "LAMP"}}), json!(true)),
            (json!({"type": "wbs_midi_value"}), json!(99.0)),
            (json!({"type": "wbs_scale", "fields": {"A": 0, "B": 10, "C": 0, "D": 100}, "inputs": {"X": number(5.0)}}), json!(50.0)),
            (json!({"type": "wbs_scale", "fields": {"A": 1, "B": 1, "C": 4, "D": 8}, "inputs": {"X": number(5.0)}}), json!(4.0)),
            (json!({"type": "wbs_is12_value", "fields": {"HREF": "seed-device", "OID": 7, "PROP": "gain"}}), json!(3.5)),
            (json!({"type": "wbs_is12_value", "fields": {"HREF": "seed-absent", "OID": 7, "PROP": "gain"}}), Value::Null),
            (json!({"type": "wbs_panel_value", "fields": {"CONTROL": "seed-knob"}}), json!(42)),
            (json!({"type": "wbs_panel_value", "fields": {"CONTROL": "seed-absent"}}), Value::Null),
            (json!({"type": "wbs_is07_value", "fields": {"SOURCE": "seed-source"}}), json!("lit")),
            (json!({"type": "wbs_api_value", "fields": {"PATH": "/api/seed", "PTR": "level.db"}}), json!(-6)),
            (json!({"type": "wbs_api_value", "fields": {"PATH": "/api/seed-absent", "PTR": ""}}), Value::Null),
            (json!({"type": "no_such_block"}), Value::Null),
        ];
        for (block, expected) in &cases {
            assert_eq!(value_of_block(&mut context, Some(block)).unwrap(), *expected, "{block}");
        }
        assert_eq!(VALUE_BLOCK_TYPES.iter().map(|(name, _)| *name).collect::<Vec<_>>(), VALUE_BLOCKS);
        // The blocks that keep a memory or compare are below and in the next test.
        let covered: Vec<&str> = cases.iter().filter_map(|(block, _)| block["type"].as_str()).chain(["logic_compare", "math_arithmetic", "wbs_edge", "wbs_held"]).collect();
        assert!(VALUE_BLOCKS.iter().all(|name| covered.contains(name)));
        // A device or path that is read once goes into the list that the tick reads.
        assert!(state().is12.contains_key("seed-absent") && state().api.contains_key("/api/seed-absent"));

        let edge = |way: &str, id: &str, input_value: &str| json!({"type": "wbs_edge", "id": id, "fields": {"EDGE": way}, "inputs": {"A": boolean(input_value)}});
        for (way, id, input_value, expected) in [("on", "rise", "FALSE", false), ("on", "rise", "TRUE", true), ("on", "rise", "TRUE", false), ("off", "fall", "TRUE", false), ("off", "fall", "FALSE", true)] {
            assert_eq!(value_of_block(&mut context, Some(&edge(way, id, input_value))).unwrap(), json!(expected), "{way} {input_value}");
        }
        let held = |milliseconds: u64, input_value: &str| json!({"type": "wbs_held", "id": "held", "fields": {"MS": milliseconds}, "inputs": {"A": boolean(input_value)}});
        for (milliseconds, input_value, expected) in [(0, "TRUE", true), (3_600_000, "TRUE", false), (0, "FALSE", false)] {
            assert_eq!(value_of_block(&mut context, Some(&held(milliseconds, input_value))).unwrap(), json!(expected), "{milliseconds} {input_value}");
        }
        assert!(!state().held.contains_key("held"));
    }

    #[test]
    fn each_compare_and_arithmetic_operation() {
        let mut context = ScriptContext { id: "t".into(), name: "T".into(), epoch: 0, steps: 0, depth: 0, midi: 0.0 };
        let mut give = |kind: &str, operation: &str, first: f64, second: f64| {
            let number = |value: f64| json!({"block": {"type": "math_number", "fields": {"NUM": value}}});
            let block = json!({"type": kind, "fields": {"OP": operation}, "inputs": {"A": number(first), "B": number(second)}});
            value_of_block(&mut context, Some(&block)).unwrap()
        };
        for (operation, below, equal, above) in [("EQ", false, true, false), ("NEQ", true, false, true), ("LT", true, false, false), ("LTE", true, true, false), ("GT", false, false, true), ("GTE", false, true, true), ("??", false, false, false)] {
            let results = [give("logic_compare", operation, 1.0, 2.0), give("logic_compare", operation, 2.0, 2.0), give("logic_compare", operation, 3.0, 2.0)];
            assert_eq!(results, [json!(below), json!(equal), json!(above)], "{operation}");
        }
        for (operation, expected) in [("ADD", 8.0), ("MINUS", 4.0), ("MULTIPLY", 12.0), ("DIVIDE", 3.0), ("POWER", 36.0), ("??", 0.0)] {
            assert_eq!(give("math_arithmetic", operation, 6.0, 2.0), json!(expected), "{operation}");
        }
        assert_eq!(give("math_arithmetic", "DIVIDE", 6.0, 0.0), json!(0.0));
    }
}
