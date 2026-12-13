// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The module inserts: the DSPs of Ward-Beck modules (M404, M464, M462 / M462A / M462B, M466, M467) in the path of a
//! receiver, in order. Each insert is switched in or out. The FILTERS / DYNAMICS racks (the same DSPs as MXL reader →
//! DSP → MXL writer) are in apps/racks.
//!
//! - The DSPs come from Ward-Beck-Plugin-Core/inserts. Each module's own repo (MODULES.<CATEGORY>.<Mxxx>/plugin) has
//!   the crate that builds its VST3 / CLAP plugin. The XTM runs the same crate in the browser.
//! - The receivers ask `services::inserts()` for each packet. A slot with no insert switched in costs nothing.
//!
//! ```text
//! GET /api/inserts                     every slot's inserts, their settings and meters, and the modules on offer
//! POST /api/inserts {slot, add: "M466"}               add a module at the end of the slot
//! POST /api/inserts {slot, index, remove: true}       take it out
//! POST /api/inserts {slot, index, on: true|false}     switch it in / out (out = bypassed)
//! POST /api/inserts {slot, index, settings: {...}}    change any of its controls
//! ```
//! The settings stay in inserts.json beside the log.
//!
//! User request: the module DSPs as inserts in the path of a receiver.
//!
//! Files:
//! - lib.rs: the chains, the POST, the devices and inserts.json (this file). The store stays here because it is
//!   three short functions of the same state.
//! - plugin.rs: the host plugin, /api/inserts and the inserts service.

mod plugin;
pub use plugin::plug;

use serde_json::{Map, Value};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use wbs_insert_dsp::Chains;

/// The receivers that can have inserts. Why: the chains have one slot for each.
pub const SLOTS: [&str; 2] = ["network", "moip"];

/// Gives the chains. The first call loads inserts.json. Why: the routes and the receivers share one set of chains.
fn state() -> &'static Mutex<Chains> {
    static S: OnceLock<Mutex<Chains>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(load()))
}

/// Locks the chains. Why: the receiver threads and the routes use them at the same time.
fn lock() -> std::sync::MutexGuard<'static, Chains> {
    state().lock().unwrap_or_else(|e| e.into_inner())
}

/// Tells if a slot has an insert switched in. Why: a receiver skips `process` when it is false.
pub fn active(slot: &str) -> bool {
    lock().active(slot)
}

/// Runs the inserts of a slot on planar audio, in place. Why: the receivers call it for each packet.
pub fn process(slot: &str, sample_rate: u32, planar: &mut [Vec<f32>]) {
    let mut chans: Vec<&mut [f32]> = planar.iter_mut().map(|c| c.as_mut_slice()).collect();
    lock().process(slot, sample_rate, &mut chans);
}

/// Gives GET /api/inserts: the inserts of each slot, their settings and meters, and the modules on offer.
/// Why: the inserts face of the XTM shows it.
pub fn status() -> Value {
    lock().status()
}

/// Gives the insert chains as devices: one for each receiver slot (network, moip), with its modules in order.
///
/// Why: GET /api/plugins lists them. It reads the chains under their lock (no file read after the load), so it is fast.
pub fn devices() -> Vec<wbs_plugin::Device> {
    devices_of(&lock())
}

/// Makes the devices from a set of chains. Why: the unit test can give fixed chains.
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

/// Applies one POST and saves inserts.json. Gives the whole status. Why: the inserts face changes the chains with it.
pub fn post(d: &Map<String, Value>) -> Result<Value, String> {
    let what = lock().post(d).inspect_err(|e| wbs_log::warn("inserts", e))?;
    wbs_log::info("inserts", &what);
    save();
    Ok(status())
}

/// Gives the path of inserts.json, beside the log. Why: the inserts stay after a restart.
fn file() -> PathBuf {
    wbs_log::log_path().with_file_name("inserts.json")
}

/// Writes the chains to inserts.json. Why: `post` calls it after each change.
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

/// Reads inserts.json into new chains and logs each chain. A bad file gives no inserts.
/// Why: `state` loads the chains one time.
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

/// The unit test of the devices.
#[cfg(test)]
mod tests {
    /// Checks that the devices are the slots, with their modules.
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
