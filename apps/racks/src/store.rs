// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The settings of the rack modules in racks.json beside the log.
//!
//! Why a separate file: the store is one job, apart from the API (Application Programming Interface) (lib.rs) and the audio thread (worker.rs).
//! lib.rs calls `save` after each POST. plugin.rs calls `start` when the Tap starts.

use crate::{all_modules, module, worker::set_source};
use serde_json::{json, Map, Value};
use std::path::PathBuf;
use std::sync::Mutex;
use wbs_rackio::lock;

/// Gives the path of racks.json (beside the log). Why: `save` and `start` use the same file.
fn file() -> PathBuf {
    wbs_log::log_path().with_file_name("racks.json")
}

/// Writes each module's source, KEY, KEY level, IN / OUT state, settings and the other setting of its pair to racks.json.
///
/// Why: the racks must come back as they were after a restart of the Tap. A failed write gives a warning in the log. Two
/// routes save one after the other, so that the file has the last change; no route waits for the file otherwise.
pub(crate) fn save() {
    static SAVING: Mutex<()> = Mutex::new(());
    let _one = lock(&SAVING);
    let saved: Map<String, Value> = all_modules()
        .into_iter()
        .map(|(id, module)| {
            let snapshot = lock(&module).snapshot();
            let mut kept = json!({"source": snapshot.source, "key": snapshot.key, "key_db": snapshot.key_decibels, "sidechain": snapshot.sidechain, "on": snapshot.on, "settings": snapshot.settings, "video": snapshot.video});
            // The A and B settings of an equaliser (pair.rs). `settings` is the one in use, so an older Tap plays it;
            // with no B the entry is as an older Tap writes it.
            if let Some(pair) = snapshot.pair_saved {
                kept["pair"] = pair;
            }
            (id, kept)
        })
        .collect();
    let path = file();
    if let Some(folder) = path.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    if let Err(error) = std::fs::write(&path, serde_json::to_string_pretty(&Value::Object(saved)).unwrap_or_default()) {
        wbs_log::warn("racks", &format!("could not save {}: {error}", path.display()));
    }
}

/// Gives the id a saved module has now, and brings its settings with it. The M466P Peak Limiter was retired into the
/// M466L (user, 2026-12-13: "this limiter should be retired and consolidated with the M466L"): M466P, M466P.2 …
/// M466P.10 come back as M466L.11 … M466L.20 (the LEVEL rack's M466Ls; the COMPRESSOR rack's are M466L … M466L.3) in
/// TRUE PEAK, with the same settings; a source or KEY that was an M466P's output flow names the M466L's.
///
/// Why: a Tap that saved M466Ps before the retirement starts with the same limiters, the same sound, the same routing.
pub(crate) fn retired(id: &str, saved: &mut Value) -> String {
    for key in ["source", "key"] {
        if let Some(suffix) = saved.get(key).and_then(Value::as_str).and_then(|text| text.strip_prefix("wbs-rack-m466p")) {
            let number = suffix.strip_prefix('-').and_then(|number| number.parse::<u32>().ok()).unwrap_or(1);
            saved[key] = json!(format!("wbs-rack-m466l-{}", 10 + number));
        }
    }
    let Some(rest) = id.strip_prefix("M466P") else { return id.to_string() };
    let number = rest.strip_prefix('.').and_then(|text| text.parse::<u32>().ok()).unwrap_or(1);
    if let Some(Value::Object(settings)) = saved.get_mut("settings") {
        settings.entry("tp").or_insert(json!(true));
    } else if let Some(object) = saved.as_object_mut() {
        object.insert("settings".into(), json!({"tp": true}));
    }
    format!("M466L.{}", 10 + number)
}

/// Makes the racks again as racks.json keeps them: each module gets its settings and starts to receive its source.
///
/// Why: plugin.rs calls it 3 s after the Tap starts, when the MXL (Media eXchange Layer) engine is up. An unreadable file gives empty racks.
pub fn start() {
    let Ok(text) = std::fs::read_to_string(file()) else { return };
    let Ok(Value::Object(saved)) = serde_json::from_str::<Value>(&text) else {
        wbs_log::warn("racks", "racks.json is not readable; the buckets start empty");
        return;
    };
    for (id, mut saved) in saved {
        let id = retired(&id, &mut saved);
        let model = crate::model_of(&id);
        if let Some((model_name, why)) = wbs_insert_dsp::RETIRED.iter().find(|(retired_model, _)| retired_model.eq_ignore_ascii_case(model)) {
            // The M807 Fade Generator, retired 2026-12-13|59 (user: "this is redundant... we have this in the
            // autofader"): a saved one comes back as nothing; its source's audio is not touched.
            wbs_log::information("racks", &format!("{id}: the {model_name} was retired ({why}); left out, nothing in its place"));
            continue;
        }
        let Ok(module) = module(&id) else { continue };
        {
            let mut locked = lock(&module);
            locked.insert.on = saved.get("on").and_then(Value::as_bool).unwrap_or(true);
            locked.key = saved.get("key").and_then(Value::as_str).unwrap_or_default().to_string();
            locked.key_decibels = saved.get("key_db").and_then(Value::as_f64).unwrap_or(0.0).clamp(-20.0, 20.0) as f32;
            if let Some(Value::Object(settings)) = saved.get("settings") {
                let _ = locked.insert.dsp.set(settings);
            }
            if let Some(sidechain) = saved.get("sidechain").filter(|_| locked.insert.dsp.keyed()) {
                let _ = locked.sidechain.take(sidechain);
            }
            if let Some(pair) = saved.get("pair").filter(|_| crate::pair::has_pair(&id)) {
                crate::pair::restore(&mut locked, pair);
            }
            let settings = locked.insert.dsp.settings();
            locked.sidechain.heed(&settings);
            if let Some(video) = saved.get("video").and_then(|video| serde_json::from_value(video.clone()).ok()) {
                locked.video = video;
                if !locked.video.source.is_empty() {
                    crate::video::start();
                }
            }
        }
        if let Some(source) = saved.get("source").and_then(Value::as_str).filter(|text| !text.is_empty()) {
            set_source(&id, &module, source.to_string());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::retired;
    use serde_json::json;

    /// A saved M466P comes back as the LEVEL rack's M466L in TRUE PEAK, its settings and routing kept.
    #[test]
    fn the_saved_peak_limiter_comes_back_as_the_level_limiter() {
        let mut saved = json!({"source": "wbs-rack-m466p-3", "settings": {"ceiling_dbtp": -2.0}});
        assert_eq!(retired("M466P", &mut saved), "M466L.11");
        assert_eq!(saved["settings"]["tp"], true);
        assert_eq!(saved["settings"]["ceiling_dbtp"], -2.0);
        assert_eq!(saved["source"], "wbs-rack-m466l-13");
        let mut saved = json!({"key": "wbs-rack-m466p"});
        assert_eq!(retired("M466P.10", &mut saved), "M466L.20");
        assert_eq!(saved["key"], "wbs-rack-m466l-11");
        assert_eq!(saved["settings"]["tp"], true);
        let mut saved = json!({"settings": {"lim_thld_db": 4.0}});
        assert_eq!(retired("M466L.2", &mut saved), "M466L.2");
        assert!(saved["settings"].get("tp").is_none());
    }
}
