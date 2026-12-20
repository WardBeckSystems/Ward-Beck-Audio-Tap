// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The settings of the MULTIVIEWER bucket in mv.json, beside the Tap log: the multiviewer's address, the IS-05 base
//! set by hand, the head and the tile picked. The layouts, memories, UMD (Under-Monitor Display) labels and TSL (Television Systems Limited tally protocol) settings are the
//! multiviewer's own (its book and configuration), not kept here twice.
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
    let mut state = State { url: crate::multiviewer::base("127.0.0.1", crate::multiviewer::WEB_PORT), head: 1, tile: 1, ..Default::default() };
    let Some(saved) = std::fs::read_to_string(path()).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()) else { return state };
    if let Some(url) = saved["url"].as_str() {
        state.url = url.to_string();
    }
    state.nmos = saved["nmos"].as_str().unwrap_or("").to_string();
    state.head = saved["head"].as_u64().unwrap_or(1).clamp(1, 4) as usize;
    state.tile = saved["tile"].as_u64().unwrap_or(1).clamp(1, crate::multiviewer::MAXIMUM_INPUTS as u64) as u32;
    state
}

/// Writes mv.json. A write error is ignored. Why: `load` reads it back after a restart.
pub(crate) fn save(state: &State) {
    let _ = std::fs::write(path(), json!({ "url": state.url, "nmos": state.nmos, "head": state.head, "tile": state.tile }).to_string());
}
