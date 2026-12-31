// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The saved wrapped streams and AUTO in discovery.json beside the log.
//!
//! Why a separate file: the store is one job, apart from the lists (lib.rs) and the announcements (wrap.rs).
//! lib.rs calls `load` when it makes the state and `save` after each change; owned.rs and bonjour.rs call `save`.

use crate::{Auto, State, Wrapped};
use serde_json::{json, Value};
use wbs_common::now_seconds;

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
    let Ok(text) = std::fs::read_to_string(save_path()) else { return (Vec::new(), Auto::default(), 1, Value::Null) };
    let Ok(saved) = serde_json::from_str::<Value>(&text) else { return (Vec::new(), Auto::default(), 1, Value::Null) };
    let flag = |saved: &Value, key: &str| saved.get(key).and_then(|value| value.as_bool()).unwrap_or(false);
    let auto = Auto { sap: flag(&saved["auto"], "sap"), ravenna: flag(&saved["auto"], "ravenna"), local: flag(&saved["auto"], "local") };
    let wrapped: Vec<Wrapped> = saved["wrapped"]
        .as_array()
        .map(|entry| {
            entry.iter()
                .filter(|wild_entry| !flag(wild_entry, "auto"))
                .filter_map(|wild_entry| {
                    Some(Wrapped {
                        id: wild_entry["id"].as_str()?.to_string(),
                        name: wild_entry["name"].as_str()?.to_string(),
                        from: wild_entry["from"].as_str().unwrap_or("sdp").to_string(),
                        rtsp_source: wild_entry["rtsp_source"].as_str().map(String::from),
                        sdp: wild_entry["sdp"].as_str()?.to_string(),
                        sap: flag(wild_entry, "sap"),
                        ravenna: flag(wild_entry, "ravenna"),
                        nmos: flag(wild_entry, "nmos"),
                        nmos_at: now_seconds(),
                        auto: false,
                        version: wild_entry["version"].as_u64().unwrap_or(0) as u32,
                        mdns: None,
                        sap_sent: false,
                        double: None,
                        error: None,
                        distribution_owner: None,
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let next = saved["next_id"].as_u64().unwrap_or(1).max(wrapped.len() as u64 + 1);
    (wrapped, auto, next, saved["dist"].clone())
}

/// Writes the wrapped streams (not AUTO's and not a DA's), AUTO, the next id and the old DA list to discovery.json.
///
/// Why: the user's wrapped streams must stay after a restart. A failed write gives a warning in the log.
pub(crate) fn save(st: &State) {
    let mut saved = json!({
        "auto": {"sap": st.auto.sap, "ravenna": st.auto.ravenna, "local": st.auto.local},
        "next_id": st.next_id,
        // AUTO's own wraps follow their sources. The store does not keep them.
        "wrapped": st.wrapped.iter().filter(|wrapped_entry| !wrapped_entry.auto && wrapped_entry.distribution_owner.is_none()).map(|wrapped_entry| json!({
            "id": wrapped_entry.id, "name": wrapped_entry.name, "from": wrapped_entry.from, "rtsp_source": wrapped_entry.rtsp_source, "sdp": wrapped_entry.sdp,
            "sap": wrapped_entry.sap, "ravenna": wrapped_entry.ravenna, "nmos": wrapped_entry.nmos, "version": wrapped_entry.version,
        })).collect::<Vec<_>>(),
    });
    if !st.legacy_distribution.is_null() {
        saved["dist"] = st.legacy_distribution.clone();
    }
    if let Err(error) = std::fs::write(save_path(), serde_json::to_string_pretty(&saved).unwrap_or_default()) {
        wbs_log::warn("Discovery", &format!("save {}: {error}", save_path().display()));
    }
}
