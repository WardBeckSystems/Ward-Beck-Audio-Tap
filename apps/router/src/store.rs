// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The store of the router: router.json beside the log.
//!
//! Why a separate file: the save and the restore of the routes are one job. `post` and `start` in lib.rs call
//! `save` and `restore`.

use serde_json::{json, Value};
use std::path::PathBuf;
use wbs_rackio::lock;

use crate::{destination_kind, router, usable, INSERT_CHANNELS, INSERT_CHANNELS_BEFORE, INSERT_SUBGROUPS, OUTPUTS, DESTINATIONS, GAIN_LOWEST, GAIN_HIGHEST};

/// Gives the path of router.json, beside the log. Why: the routes stay after a restart.
fn file() -> PathBuf {
    wbs_log::log_path().with_file_name("router.json")
}

/// Writes the routes and the labels to router.json. Why: `post` calls it after each change.
pub(crate) fn save() {
    let locked = lock(router());
    // Write each destination with its kind and number ({kind, n}), so that router.json stays correct when the number of
    // destinations grows again.
    let saved: Vec<Value> = locked.outputs.iter().enumerate().map(|(index, output)| { let (kind, number) = destination_kind(index + 1); json!({"kind": kind, "n": number, "inputs": output.inputs, "label": output.label, "gain_decibels": output.gain_decibels}) }).collect();
    drop(locked);
    if let Err(error) = std::fs::write(file(), serde_json::to_string_pretty(&json!({"outputs": saved})).unwrap_or_default()) {
        wbs_log::information("router", &format!("router.json not saved: {error}"));
    }
}

/// Reads router.json into the state. Routes to a router output are removed. Why: `start` restores the routes.
pub(crate) fn restore() {
    let Ok(text) = std::fs::read_to_string(file()) else { return };
    let Ok(saved) = serde_json::from_str::<Value>(&text) else { return };
    let saved = saved["outputs"].as_array().cloned().unwrap_or_default();
    let mut locked = lock(router());
    for (index, entry) in saved.iter().enumerate() {
        let Some(destination) = saved_destination(index, saved.len(), entry) else { continue };
        let output = &mut locked.outputs[destination - 1];
        output.inputs = entry["inputs"].as_array().into_iter().flatten().filter_map(Value::as_str).filter(|flow| usable(flow)).map(String::from).collect();
        output.label = entry["label"].as_str().unwrap_or("").to_string();
        output.gain_decibels = entry["gain_decibels"].as_f64().unwrap_or(0.0).clamp(GAIN_LOWEST, GAIN_HIGHEST);
    }
}

/// Gives the destination (from 1) of the saved entry `index` of `length`. It uses the {kind, n} of the entry; else it uses the
/// place. In a file from before the 48 channels (outputs + 24 + INSERT_SUBGROUPS entries), the sub-group returns move past the new
/// channels.
///
/// Why: router.json files from before 2026-12-12 must keep their routes.
pub(crate) fn saved_destination(index: usize, length: usize, entry: &Value) -> Option<usize> {
    let destination = if let (Some(kind), Some(number)) = (entry["kind"].as_str(), entry["n"].as_u64().map(|number| number as usize)) {
        match kind {
            "out" if (1..=OUTPUTS).contains(&number) => number,
            "ins_ch" if (1..=INSERT_CHANNELS).contains(&number) => OUTPUTS + number,
            "ins_sg" if (1..=INSERT_SUBGROUPS).contains(&number) => OUTPUTS + INSERT_CHANNELS + number,
            _ => return None,
        }
    } else if length == OUTPUTS + INSERT_CHANNELS_BEFORE + INSERT_SUBGROUPS && index >= OUTPUTS + INSERT_CHANNELS_BEFORE {
        index + 1 + INSERT_CHANNELS - INSERT_CHANNELS_BEFORE
    } else {
        index + 1
    };
    (1..=DESTINATIONS).contains(&destination).then_some(destination)
}
