// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The settings of the MULTIVIEWER bucket in mv.json, beside the Tap log: the multiviewer's address, the IS-05 base
//! set by hand, the head and the tile picked. The layouts, memories, UMD labels and TSL settings are the
//! multiviewer's own (its book and config), not kept here twice.
//!
//! Why a separate file: the settings file is one job. lib.rs calls `load` once and `save` after each change.

use crate::State;
use serde_json::{json, Value};

/// Gives the path of mv.json: beside the Tap log. Why: each Tap setting file is in the log's folder.
fn path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("mv.json")
}

/// Reads mv.json (a missing or bad file gives the defaults: the multiviewer on this host). Why: after a restart.
pub(crate) fn load() -> State {
    let mut s = State { url: crate::mv::base("127.0.0.1", crate::mv::WEB_PORT), head: 1, tile: 1, ..Default::default() };
    let Some(v) = std::fs::read_to_string(path()).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()) else { return s };
    if let Some(u) = v["url"].as_str() {
        s.url = u.to_string();
    }
    s.nmos = v["nmos"].as_str().unwrap_or("").to_string();
    s.head = v["head"].as_u64().unwrap_or(1).clamp(1, 4) as usize;
    s.tile = v["tile"].as_u64().unwrap_or(1).clamp(1, crate::mv::MAX_INPUTS as u64) as u32;
    s
}

/// Writes mv.json. A write error is ignored. Why: `load` reads it back after a restart.
pub(crate) fn save(s: &State) {
    let _ = std::fs::write(path(), json!({ "url": s.url, "nmos": s.nmos, "head": s.head, "tile": s.tile }).to_string());
}
