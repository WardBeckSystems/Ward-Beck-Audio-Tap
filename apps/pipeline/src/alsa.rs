// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Layer 1, the kernel and hardware layer: the ALSA (Advanced Linux Sound Architecture) cards, the PCM (Pulse-Code Modulation) devices and the mixer controls.
//!
//! Why a separate file: each layer of the report is one job. lib.rs (the full report) and plugin.rs
//! (GET /api/pipeline/alsa) call `inspect_alsa`.

use crate::text::{first_bracket, first_quoted, is_decibels, is_percent, run};
use serde_json::{json, Value};
use wbs_pyshim::text::{python_splitlines, python_strip};

/// Reads the ALSA layer: the cards from `aplay -l`, each mixer control from `amixer`, and if a PCM capture device
/// is there.
///
/// Why: the pipeline inspector shows the hardware layer first. A missing tool gives "no_cards", not an error.
pub fn inspect_alsa() -> Value {
    let mut cards: Vec<Value> = Vec::new();
    let (code, out) = run(&["aplay", "-l"], 2.0);
    if code == 0 {
        for line in python_splitlines(&out) {
            let line = python_strip(line);
            if line.starts_with("card ") {
                cards.push(Value::String(line.to_string()));
            }
        }
    }

    let mut mixer_controls: Vec<Value> = Vec::new();
    let (code, simple_controls) = run(&["amixer", "scontrols"], 2.0);
    if code == 0 {
        for line in python_splitlines(&simple_controls) {
            if let Some(control_name) = first_quoted(line) {
                let (_, control_text) = run(&["amixer", "sget", &control_name], 2.0);
                let not_available = || "N/A".to_string();
                mixer_controls.push(json!({
                    "name": control_name,
                    "volume": first_bracket(&control_text, is_percent).unwrap_or_else(not_available),
                    "db": first_bracket(&control_text, is_decibels).unwrap_or_else(not_available),
                    "state": first_bracket(&control_text, |word| word == "on" || word == "off").unwrap_or_else(not_available),
                }));
            }
        }
    }

    let pcm = std::path::Path::new("/dev/snd/pcmC0D0c").exists() || std::path::Path::new("/proc/asound").exists();
    json!({
        "status": if cards.is_empty() { "no_cards" } else { "active" },
        "card_count": cards.len(),
        "cards": cards,
        "mixer_controls": mixer_controls,
        "pcm_capture_available": pcm,
    })
}
