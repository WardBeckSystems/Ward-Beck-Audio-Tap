// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The saved wrapped streams and AUTO in discovery.json beside the log.
//!
//! Why a separate file: the store is one job, apart from the lists (lib.rs) and the announcements (wrap.rs).
//! lib.rs calls `load` when it makes the state and `save` after each change; owned.rs and bonjour.rs call `save`.

use crate::{Auto, State, Wrapped};
use serde_json::{json, Value};
use wbs_common::now_f64;

/// Gives the path of discovery.json: the WBS_DISCOVERY_FILE environment variable, else discovery.json beside the log.
///
/// Why: `load` and `save` use the same file. A test can set a different file with the variable.
fn save_path() -> std::path::PathBuf {
    std::env::var("WBS_DISCOVERY_FILE").map(Into::into).unwrap_or_else(|_| wbs_log::log_path().with_file_name("discovery.json"))
}

/// Reads the wrapped streams, AUTO, the next id and the old DA list from discovery.json. A missing or bad file gives
/// empty lists.
///
/// Why: the wrapped streams must come back after a restart. AUTO's own wraps are not read: they follow their sources.
pub(crate) fn load() -> (Vec<Wrapped>, Auto, u64, Value) {
    let Ok(t) = std::fs::read_to_string(save_path()) else { return (Vec::new(), Auto::default(), 1, Value::Null) };
    let Ok(v) = serde_json::from_str::<Value>(&t) else { return (Vec::new(), Auto::default(), 1, Value::Null) };
    let b = |v: &Value, k: &str| v.get(k).and_then(|x| x.as_bool()).unwrap_or(false);
    let auto = Auto { sap: b(&v["auto"], "sap"), ravenna: b(&v["auto"], "ravenna"), local: b(&v["auto"], "local") };
    let wrapped: Vec<Wrapped> = v["wrapped"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter(|w| !b(w, "auto"))
                .filter_map(|w| {
                    Some(Wrapped {
                        id: w["id"].as_str()?.to_string(),
                        name: w["name"].as_str()?.to_string(),
                        from: w["from"].as_str().unwrap_or("sdp").to_string(),
                        rtsp_source: w["rtsp_source"].as_str().map(String::from),
                        sdp: w["sdp"].as_str()?.to_string(),
                        sap: b(w, "sap"),
                        ravenna: b(w, "ravenna"),
                        nmos: b(w, "nmos"),
                        nmos_at: now_f64(),
                        auto: false,
                        version: w["version"].as_u64().unwrap_or(0) as u32,
                        mdns: None,
                        sap_sent: false,
                        dup: None,
                        error: None,
                        dist: None,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let next = v["next_id"].as_u64().unwrap_or(1).max(wrapped.len() as u64 + 1);
    (wrapped, auto, next, v["dist"].clone())
}

/// Writes the wrapped streams (not AUTO's and not a DA's), AUTO, the next id and the old DA list to discovery.json.
///
/// Why: the user's wrapped streams must stay after a restart. A failed write gives a warning in the log.
pub(crate) fn save(st: &State) {
    let mut v = json!({
        "auto": {"sap": st.auto.sap, "ravenna": st.auto.ravenna, "local": st.auto.local},
        "next_id": st.next_id,
        // AUTO's own wraps follow their sources. The store does not keep them.
        "wrapped": st.wrapped.iter().filter(|w| !w.auto && w.dist.is_none()).map(|w| json!({
            "id": w.id, "name": w.name, "from": w.from, "rtsp_source": w.rtsp_source, "sdp": w.sdp,
            "sap": w.sap, "ravenna": w.ravenna, "nmos": w.nmos, "version": w.version,
        })).collect::<Vec<_>>(),
    });
    if !st.legacy_dist.is_null() {
        v["dist"] = st.legacy_dist.clone();
    }
    if let Err(e) = std::fs::write(save_path(), serde_json::to_string_pretty(&v).unwrap_or_default()) {
        wbs_log::warn("Discovery", &format!("save {}: {e}", save_path().display()));
    }
}
