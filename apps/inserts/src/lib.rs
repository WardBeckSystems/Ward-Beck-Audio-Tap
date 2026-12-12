// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Module inserts: Ward-Beck module DSPs (M404, M464, M462 / M462A / M462B, M466, M467) in a receiver's path, in order,
//! each switched in or out. (The FILTERS / DYNAMICS racks, the same DSPs as MXL reader → DSP → MXL writer, are apps/racks.)
//!
//! The DSPs come from Ward-Beck-Plugin-Core/inserts (each module's own repo, MODULES.<CATEGORY>.<Mxxx>/plugin, the
//! crate that builds its VST3 / CLAP plugin), the same crate the XTM runs in the browser. The receivers ask `services::inserts()` for every packet;
//! a slot with nothing switched in costs nothing.
//!
//! GET /api/inserts                     every slot's inserts, their settings and meters, and the modules on offer
//! POST /api/inserts {slot, add: "M466"}               add a module at the end of the slot
//! POST /api/inserts {slot, index, remove: true}       take it out
//! POST /api/inserts {slot, index, on: true|false}     switch it in / out (out = bypassed)
//! POST /api/inserts {slot, index, settings: {...}}    change any of its controls
//! Settings are kept in inserts.json beside the log.

mod plugin;
pub use plugin::plug;

use serde_json::{Map, Value};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use wbs_insert_dsp::Chains;

/// The receivers that can carry inserts.
pub const SLOTS: [&str; 2] = ["network", "moip"];

fn state() -> &'static Mutex<Chains> {
    static S: OnceLock<Mutex<Chains>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(load()))
}

fn lock() -> std::sync::MutexGuard<'static, Chains> {
    state().lock().unwrap_or_else(|e| e.into_inner())
}

pub fn active(slot: &str) -> bool {
    lock().active(slot)
}

pub fn process(slot: &str, sample_rate: u32, planar: &mut [Vec<f32>]) {
    let mut chans: Vec<&mut [f32]> = planar.iter_mut().map(|c| c.as_mut_slice()).collect();
    lock().process(slot, sample_rate, &mut chans);
}

pub fn status() -> Value {
    lock().status()
}

/// The insert chains as devices (GET /api/plugins): one per receiver slot (network, moip), its modules in order. Cheap:
/// the chains under their lock (no file read once loaded).
pub fn devices() -> Vec<wbs_plugin::Device> {
    devices_of(&lock())
}

fn devices_of(c: &Chains) -> Vec<wbs_plugin::Device> {
    c.slots
        .iter()
        .map(|slot| {
            let chain = c.chains.get(slot).map(Vec::as_slice).unwrap_or(&[]);
            wbs_plugin::Device {
                id: slot.clone(),
                label: format!("{} INSERTS", slot.to_ascii_uppercase()),
                kind: "insert-chain".into(),
                on: chain.iter().any(|i| i.on),
                writes: Vec::new(),
                reads: Vec::new(),
                endpoints: vec![format!("/api/inserts#{slot}")],
                extra: serde_json::json!({
                    "receiver": slot,
                    "modules": chain.iter().map(|i| serde_json::json!({"module": i.module, "on": i.on})).collect::<Vec<_>>(),
                }),
            }
        })
        .collect()
}

/// Apply one POST; the reply is the whole status.
pub fn post(d: &Map<String, Value>) -> Result<Value, String> {
    let what = lock().post(d).inspect_err(|e| wbs_log::warn("inserts", e))?;
    wbs_log::info("inserts", &what);
    save();
    Ok(status())
}

fn file() -> PathBuf {
    wbs_log::log_path().with_file_name("inserts.json")
}

fn save() {
    let saved = lock().save();
    let f = file();
    if let Some(d) = f.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    if let Err(e) = std::fs::write(&f, serde_json::to_string_pretty(&saved).unwrap_or_default()) {
        wbs_log::warn("inserts", &format!("could not save {}: {e}", f.display()));
    }
}

fn load() -> Chains {
    let mut c = Chains::new(&SLOTS);
    let Ok(text) = std::fs::read_to_string(file()) else { return c };
    match serde_json::from_str::<Value>(&text) {
        Ok(v) => c.load(&v),
        Err(_) => wbs_log::warn("inserts", "inserts.json is not readable; starting with no inserts"),
    }
    for (slot, chain) in &c.chains {
        if !chain.is_empty() {
            wbs_log::info("inserts", &format!("{slot}: {}", chain.iter().map(|i| format!("{}{}", i.module, if i.on { "" } else { " (out)" })).collect::<Vec<_>>().join(" → ")));
        }
    }
    c
}

#[cfg(test)]
mod tests {
    #[test]
    fn devices_are_the_slots_with_their_modules() {
        let mut c = wbs_insert_dsp::Chains::new(&super::SLOTS);
        c.chains.insert("moip".into(), vec![wbs_insert_dsp::Insert::new("M466").unwrap()]);
        let d = super::devices_of(&c);
        assert_eq!(d.iter().map(|x| x.id.as_str()).collect::<Vec<_>>(), ["network", "moip"]);
        assert!(!d[0].on);
        assert_eq!((d[1].kind.as_str(), d[1].endpoints[0].as_str()), ("insert-chain", "/api/inserts#moip"));
        assert_eq!(d[1].extra["modules"][0]["module"], "M466");
    }
}
