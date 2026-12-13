// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Layer 1, the kernel and hardware layer: the ALSA cards, the PCM devices and the mixer controls.
//!
//! Why a separate file: each layer of the report is one job. lib.rs (the full report) and plugin.rs
//! (GET /api/pipeline/alsa) call `inspect_alsa`.

use crate::text::{first_bracket, first_quoted, is_db, is_percent, run};
use serde_json::{json, Value};
use wbs_pyshim::text::{py_splitlines, py_strip};

/// Reads the ALSA layer: the cards from `aplay -l`, each mixer control from `amixer`, and if a PCM capture device
/// is there.
///
/// Why: the pipeline inspector shows the hardware layer first. A missing tool gives "no_cards", not an error.
pub fn inspect_alsa() -> Value {
    let mut cards: Vec<Value> = Vec::new();
    let (code, out) = run(&["aplay", "-l"], 2.0);
    if code == 0 {
        for line in py_splitlines(&out) {
            let line = py_strip(line);
            if line.starts_with("card ") {
                cards.push(Value::String(line.to_string()));
            }
        }
    }

    let mut mixer_controls: Vec<Value> = Vec::new();
    let (code, sctrls) = run(&["amixer", "scontrols"], 2.0);
    if code == 0 {
        for line in py_splitlines(&sctrls) {
            if let Some(cname) = first_quoted(line) {
                let (_, sc) = run(&["amixer", "sget", &cname], 2.0);
                let na = || "N/A".to_string();
                mixer_controls.push(json!({
                    "name": cname,
                    "volume": first_bracket(&sc, is_percent).unwrap_or_else(na),
                    "db": first_bracket(&sc, is_db).unwrap_or_else(na),
                    "state": first_bracket(&sc, |s| s == "on" || s == "off").unwrap_or_else(na),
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
