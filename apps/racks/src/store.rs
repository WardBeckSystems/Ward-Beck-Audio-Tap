// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The settings of the rack modules in racks.json beside the log.
//!
//! Why a separate file: the store is one job, apart from the API (lib.rs) and the audio thread (worker.rs).
//! lib.rs calls `save` after each POST. plugin.rs calls `start` when the Tap starts.

use crate::{module, state, worker::set_source};
use serde_json::{json, Map, Value};
use std::path::PathBuf;
use wbs_rackio::lock;

/// Gives the path of racks.json (beside the log). Why: `save` and `start` use the same file.
fn file() -> PathBuf {
    wbs_log::log_path().with_file_name("racks.json")
}

/// Writes each module's source, KEY, KEY level, IN / OUT state and settings to racks.json.
///
/// Why: the racks must come back as they were after a restart of the Tap. A failed write gives a warning in the log.
pub(crate) fn save() {
    let s = lock(state());
    let m: Map<String, Value> = s
        .iter()
        .map(|(id, m)| {
            let g = lock(m);
            (id.clone(), json!({"source": g.source, "key": g.key, "key_db": g.key_db, "on": g.insert.on, "settings": g.insert.dsp.settings()}))
        })
        .collect();
    let f = file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Err(e) = std::fs::write(&f, serde_json::to_string_pretty(&Value::Object(m)).unwrap_or_default()) {
        wbs_log::warn("racks", &format!("could not save {}: {e}", f.display()));
    }
}

/// Makes the racks again as racks.json keeps them: each module gets its settings and starts to receive its source.
///
/// Why: plugin.rs calls it 3 s after the Tap starts, when the MXL engine is up. An unreadable file gives empty racks.
pub fn start() {
    let Ok(text) = std::fs::read_to_string(file()) else { return };
    let Ok(Value::Object(saved)) = serde_json::from_str::<Value>(&text) else {
        wbs_log::warn("racks", "racks.json is not readable; the racks start empty");
        return;
    };
    for (id, v) in saved {
        let Ok(m) = module(&id) else { continue };
        {
            let mut g = lock(&m);
            g.insert.on = v.get("on").and_then(Value::as_bool).unwrap_or(true);
            g.key = v.get("key").and_then(Value::as_str).unwrap_or_default().to_string();
            g.key_db = v.get("key_db").and_then(Value::as_f64).unwrap_or(0.0).clamp(-20.0, 20.0) as f32;
            if let Some(Value::Object(s)) = v.get("settings") {
                let _ = g.insert.dsp.set(s);
            }
        }
        if let Some(src) = v.get("source").and_then(Value::as_str).filter(|s| !s.is_empty()) {
            set_source(&id, &m, src.to_string());
        }
    }
}
