// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The store of the router: router.json beside the log.
//!
//! Why a separate file: the save and the restore of the routes are one job. `post` and `start` in lib.rs call
//! `save` and `restore`.

use serde_json::{json, Value};
use std::path::PathBuf;
use wbs_rackio::lock;

use crate::{dest_kind, router, usable, INS_CH, INS_CH_WAS, INS_SG, OUTS, DESTS};

/// Gives the path of router.json, beside the log. Why: the routes stay after a restart.
fn file() -> PathBuf {
    wbs_log::log_path().with_file_name("router.json")
}

/// Writes the routes and the labels to router.json. Why: `post` calls it after each change.
pub(crate) fn save() {
    let r = lock(router());
    // Write each destination with its kind and number ({kind, n}), so that router.json stays correct when the number of
    // destinations grows again.
    let v: Vec<Value> = r.outs.iter().enumerate().map(|(i, o)| { let (kind, n) = dest_kind(i + 1); json!({"kind": kind, "n": n, "inputs": o.inputs, "label": o.label}) }).collect();
    drop(r);
    if let Err(e) = std::fs::write(file(), serde_json::to_string_pretty(&json!({"outputs": v})).unwrap_or_default()) {
        wbs_log::info("router", &format!("router.json not saved: {e}"));
    }
}

/// Reads router.json into the state. Routes to a router output are removed. Why: `start` restores the routes.
pub(crate) fn restore() {
    let Ok(s) = std::fs::read_to_string(file()) else { return };
    let Ok(v) = serde_json::from_str::<Value>(&s) else { return };
    let saved = v["outputs"].as_array().cloned().unwrap_or_default();
    let mut r = lock(router());
    for (i, j) in saved.iter().enumerate() {
        let Some(n) = saved_dest(i, saved.len(), j) else { continue };
        let o = &mut r.outs[n - 1];
        o.inputs = j["inputs"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|f| usable(f)).map(String::from).collect();
        o.label = j["label"].as_str().unwrap_or("").to_string();
    }
}

/// Gives the destination (from 1) of the saved entry `i` of `len`. It uses the {kind, n} of the entry; else it uses the
/// place. In a file from before the 48 channels (OUTS + 24 + INS_SG entries), the sub-group returns move past the new
/// channels.
///
/// Why: router.json files from before 2026-12-12 must keep their routes.
pub(crate) fn saved_dest(i: usize, len: usize, j: &Value) -> Option<usize> {
    let n = if let (Some(kind), Some(k)) = (j["kind"].as_str(), j["n"].as_u64().map(|k| k as usize)) {
        match kind {
            "out" if (1..=OUTS).contains(&k) => k,
            "ins_ch" if (1..=INS_CH).contains(&k) => OUTS + k,
            "ins_sg" if (1..=INS_SG).contains(&k) => OUTS + INS_CH + k,
            _ => return None,
        }
    } else if len == OUTS + INS_CH_WAS + INS_SG && i >= OUTS + INS_CH_WAS {
        i + 1 + INS_CH - INS_CH_WAS
    } else {
        i + 1
    };
    (1..=DESTS).contains(&n).then_some(n)
}
