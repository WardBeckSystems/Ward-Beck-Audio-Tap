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
    let mut s = State { salvos: vec![None; SALVOS], agent: crate::fabric::base("127.0.0.1"), ..Default::default() };
    let Some(v) = std::fs::read_to_string(path()).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { return s };
    s.follow = v["follow"].as_bool().unwrap_or(false);
    s.schedule_s = v["schedule_s"].as_f64().unwrap_or(0.0).clamp(0.0, crate::SCHEDULE_MAX_S);
    s.dest = v["dest"].as_str().unwrap_or("").to_string();
    s.source = v["source"].as_str().unwrap_or("").to_string();
    if let Some(a) = v["agent"].as_str() {
        s.agent = a.to_string();
    }
    for (k, n) in v["aliases"].as_object().into_iter().flatten() {
        if let Some(n) = n.as_str() {
            s.aliases.insert(k.clone(), n.to_string());
        }
    }
    for (i, x) in v["salvos"].as_array().into_iter().flatten().enumerate().take(SALVOS) {
        s.salvos[i] = Salvo::from_json(x);
    }
    s
}

/// Writes vrouter.json. A write error is ignored. Why: `load` reads it back after a restart.
pub(crate) fn save(s: &State) {
    let salvos: Vec<Value> = (0..SALVOS).map(|i| s.salvos.get(i).cloned().flatten().map_or(Value::Null, |x| x.json(true))).collect();
    let v = json!({ "follow": s.follow, "schedule_s": s.schedule_s, "dest": s.dest, "source": s.source, "agent": s.agent, "aliases": s.aliases, "salvos": salvos });
    let _ = std::fs::write(path(), v.to_string());
}
