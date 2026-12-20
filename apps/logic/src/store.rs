// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The programs in logic.json beside the log.
//!
//! Why a separate file: the store is one job, apart from the API (Application Programming Interface) in lib.rs and the interpreter (blocks.rs).
//! lib.rs calls `save` after each change and `load` when the Tap starts.

use crate::{say, state, Mode, Program, State};
use serde_json::{json, Value};

/// Gives the path of logic.json: the WBS_LOGIC_FILE environment variable, else logic.json beside the log.
///
/// Why: `save` and `load` use the same file. A test can set a different file with the variable.
fn save_path() -> std::path::PathBuf {
    std::env::var("WBS_LOGIC_FILE").map(Into::into).unwrap_or_else(|_| wbs_log::log_path().with_file_name("logic.json"))
}

/// Writes each program (id, name, mode, Blockly JSON (JavaScript Object Notation)) to logic.json. A failed write gives a warning in the log.
///
/// Why: the programs must stay after a restart of the Tap.
pub(crate) fn save(state_now: &State) {
    let programs: Vec<Value> = state_now.programs.iter().map(|program| json!({"id": program.id, "name": program.name, "mode": program.mode.word(), "ws": program.workspace})).collect();
    if let Err(error) = std::fs::write(save_path(), serde_json::to_string(&programs).unwrap_or_default()) {
        wbs_log::warn("logic", &format!("programs not saved ({}): {error}", save_path().display()));
    }
}

/// Reads the programs from logic.json. Each program that is not OFF writes a line in the LOGIC log.
///
/// Why: a program that is ARMED stays ARMED after a restart, because it is the logic of the plant. The log line
/// tells the operator that the program runs again.
pub(crate) fn load() {
    let Ok(text) = std::fs::read_to_string(save_path()) else { return };
    let Ok(Value::Array(saved)) = serde_json::from_str::<Value>(&text) else { return };
    let mut state_now = state();
    for saved_program in saved {
        let program = Program {
            id: saved_program["id"].as_str().unwrap_or_default().to_string(),
            name: saved_program["name"].as_str().unwrap_or("PROGRAM").to_string(),
            mode: Mode::parse(saved_program["mode"].as_str().unwrap_or("off")).unwrap_or(Mode::Off),
            workspace: saved_program["ws"].clone(),
        };
        if !program.id.is_empty() {
            state_now.programs.push(program);
        }
    }
    let on: Vec<(String, &'static str)> = state_now.programs.iter().filter(|saved_program| saved_program.mode != Mode::Off).map(|saved_program| (saved_program.name.clone(), saved_program.mode.word())).collect();
    for (name, mode) in on {
        say(&mut state_now, &name, &format!("resumed {} after the Tap started", mode.to_uppercase()), "fire");
    }
}
