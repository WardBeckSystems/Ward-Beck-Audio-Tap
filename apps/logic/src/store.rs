// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The programs in logic.json beside the log.
//!
//! Why a separate file: the store is one job, apart from the API (lib.rs) and the interpreter (blocks.rs).
//! lib.rs calls `save` after each change and `load` when the Tap starts.

use crate::{say, state, Mode, Program, State};
use serde_json::{json, Value};

/// Gives the path of logic.json: the WBS_LOGIC_FILE environment variable, else logic.json beside the log.
///
/// Why: `save` and `load` use the same file. A test can set a different file with the variable.
fn save_path() -> std::path::PathBuf {
    std::env::var("WBS_LOGIC_FILE").map(Into::into).unwrap_or_else(|_| wbs_log::log_path().with_file_name("logic.json"))
}

/// Writes each program (id, name, mode, Blockly JSON) to logic.json. A failed write gives a warning in the log.
///
/// Why: the programs must stay after a restart of the Tap.
pub(crate) fn save(s: &State) {
    let v: Vec<Value> = s.programs.iter().map(|p| json!({"id": p.id, "name": p.name, "mode": p.mode.word(), "ws": p.ws})).collect();
    if let Err(e) = std::fs::write(save_path(), serde_json::to_string(&v).unwrap_or_default()) {
        wbs_log::warn("logic", &format!("programs not saved ({}): {e}", save_path().display()));
    }
}

/// Reads the programs from logic.json. Each program that is not OFF writes a line in the LOGIC log.
///
/// Why: a program that is ARMED stays ARMED after a restart, because it is the logic of the plant. The log line
/// tells the operator that the program runs again.
pub(crate) fn load() {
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
