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

/// Gives the id a saved module has now, and brings its settings with it. The M466P Peak Limiter was retired into the
/// M466L (user, 2026-12-13: "this limiter should be retired and consolidated with the M466L"): M466P, M466P.2 …
/// M466P.10 come back as M466L.11 … M466L.20 (the LEVEL rack's M466Ls; the COMPRESSOR rack's are M466L … M466L.3) in
/// TRUE PEAK, with the same settings; a source or KEY that was an M466P's output flow names the M466L's.
///
/// Why: a Tap that saved M466Ps before the retirement starts with the same limiters, the same sound, the same routing.
pub(crate) fn retired(id: &str, v: &mut Value) -> String {
    for k in ["source", "key"] {
        if let Some(s) = v.get(k).and_then(Value::as_str).and_then(|s| s.strip_prefix("wbs-rack-m466p")) {
            let n = s.strip_prefix('-').and_then(|n| n.parse::<u32>().ok()).unwrap_or(1);
            v[k] = json!(format!("wbs-rack-m466l-{}", 10 + n));
        }
    }
    let Some(rest) = id.strip_prefix("M466P") else { return id.to_string() };
    let n = rest.strip_prefix('.').and_then(|n| n.parse::<u32>().ok()).unwrap_or(1);
    if let Some(Value::Object(s)) = v.get_mut("settings") {
        s.entry("tp").or_insert(json!(true));
    } else if let Some(o) = v.as_object_mut() {
        o.insert("settings".into(), json!({"tp": true}));
    }
    format!("M466L.{}", 10 + n)
}

/// Makes the racks again as racks.json keeps them: each module gets its settings and starts to receive its source.
///
/// Why: plugin.rs calls it 3 s after the Tap starts, when the MXL engine is up. An unreadable file gives empty racks.
pub fn start() {
    let Ok(text) = std::fs::read_to_string(file()) else { return };
    let Ok(Value::Object(saved)) = serde_json::from_str::<Value>(&text) else {
        wbs_log::warn("racks", "racks.json is not readable; the buckets start empty");
        return;
    };
    for (id, mut v) in saved {
        let id = retired(&id, &mut v);
        let model = id.split('.').next().unwrap_or_default();
        if let Some((m, why)) = wbs_insert_dsp::RETIRED.iter().find(|(m, _)| m.eq_ignore_ascii_case(model)) {
            // The M807 Fade Generator, retired 2026-12-13|59 (user: "this is redundant... we have this in the
            // autofader"): a saved one comes back as nothing; its source's audio is not touched.
            wbs_log::info("racks", &format!("{id}: the {m} was retired ({why}); left out, nothing in its place"));
            continue;
        }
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

#[cfg(test)]
mod tests {
    use super::retired;
    use serde_json::json;

    /// A saved M466P comes back as the LEVEL rack's M466L in TRUE PEAK, its settings and routing kept.
    #[test]
    fn a_saved_m466p_comes_back_as_an_m466l() {
        let mut v = json!({"source": "wbs-rack-m466p-3", "settings": {"ceiling_dbtp": -2.0}});
        assert_eq!(retired("M466P", &mut v), "M466L.11");
        assert_eq!(v["settings"]["tp"], true);
        assert_eq!(v["settings"]["ceiling_dbtp"], -2.0);
        assert_eq!(v["source"], "wbs-rack-m466l-13");
        let mut v = json!({"key": "wbs-rack-m466p"});
        assert_eq!(retired("M466P.10", &mut v), "M466L.20");
        assert_eq!(v["key"], "wbs-rack-m466l-11");
        assert_eq!(v["settings"]["tp"], true);
        let mut v = json!({"settings": {"lim_thld_db": 4.0}});
        assert_eq!(retired("M466L.2", &mut v), "M466L.2");
        assert!(v["settings"].get("tp").is_none());
    }
}
