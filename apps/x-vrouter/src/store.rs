// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The settings of the VIDEO ROUTER in vrouter.json, beside the Tap log: FOLLOW, SCHEDULE, the presets, the yellow
//! names, the fabrics agent and the eight salvos.
//!
//! Why a separate file: the settings file is one job. lib.rs calls `load` once and `save` after each change.

use crate::salvo::{Salvo, SALVOS};
use crate::State;
use serde_json::{json, Value};

/// Gives the path of vrouter.json: beside the Tap log. Why: each Tap setting file is in the log's folder.
fn path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("vrouter.json")
}

/// Reads vrouter.json (a missing or bad file gives the defaults). Why: the salvos must stay after a restart.
pub(crate) fn load() -> State {
    let mut state = State { salvos: vec![None; SALVOS], agent: crate::fabric::base("127.0.0.1"), ..Default::default() };
    let Some(saved) = std::fs::read_to_string(path()).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()) else { return state };
    state.follow = saved["follow"].as_bool().unwrap_or(false);
    state.schedule_seconds = saved["schedule_s"].as_f64().unwrap_or(0.0).clamp(0.0, crate::SCHEDULE_MAXIMUM_SECONDS);
    state.destination = saved["dest"].as_str().unwrap_or("").to_string();
    state.source = saved["source"].as_str().unwrap_or("").to_string();
    if let Some(agent) = saved["agent"].as_str() {
        state.agent = agent.to_string();
    }
    for (key, value) in saved["aliases"].as_object().into_iter().flatten() {
        if let Some(name) = value.as_str() {
            state.aliases.insert(key.clone(), name.to_string());
        }
    }
    for (index, entry) in saved["salvos"].as_array().into_iter().flatten().enumerate().take(SALVOS) {
        state.salvos[index] = Salvo::from_json(entry);
    }
    state
}

/// Writes vrouter.json. A write error is ignored. Why: `load` reads it back after a restart.
pub(crate) fn save(state: &State) {
    let salvos: Vec<Value> = (0..SALVOS).map(|index| state.salvos.get(index).cloned().flatten().map_or(Value::Null, |salvo| salvo.json(true))).collect();
    let saved = json!({ "follow": state.follow, "schedule_s": state.schedule_seconds, "dest": state.destination, "source": state.source, "agent": state.agent, "aliases": state.aliases, "salvos": salvos });
    let _ = std::fs::write(path(), saved.to_string());
}
