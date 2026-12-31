// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The module inserts: the DSP (Digital Signal Processing) blocks of Ward-Beck modules (M404, M464, M462 / M462A /
//! M462B, M466, M467) in the path of a receiver, in order. Each insert is switched in or out. The FILTERS / DYNAMICS
//! racks (the same DSP blocks as MXL (Media eXchange Layer) reader → DSP → MXL writer) are in apps/racks.
//!
//! - The DSP blocks come from Ward-Beck-Plugin-Core/inserts. Each module's own repository
//!   (MODULES.<CATEGORY>.<Mxxx>/plugin) has the crate that builds its VST3 (Virtual Studio Technology 3) / CLAP (CLever
//!   Audio Plug-in) plugin. The XTM (Ward-Beck XTM console) runs the same crate in the browser.
//! - The receivers ask `services::inserts()` for each packet. A slot with no insert switched in costs nothing.
//!
//! ```text
//! GET /api/inserts                     every slot's inserts, their settings and meters, and the modules on offer
//! POST /api/inserts {slot, add: "M466"}               add a module at the end of the slot
//! POST /api/inserts {slot, index, remove: true}       take it out
//! POST /api/inserts {slot, index, on: true|false}     switch it in / out (out = bypassed)
//! POST /api/inserts {slot, index, settings: {...}}    change any of its controls
//! POST /api/inserts {slot, module, copy?, on | settings}   the same, the insert named by its module
//! ```
//! The settings stay in inserts.json beside the log.
//!
//! User request: the module DSP blocks as inserts in the path of a receiver.
//!
//! Files:
//! - lib.rs: the chains, the POST, the devices and inserts.json (this file). The store stays here because it is
//!   three short functions of the same state.
//! - params.rs: the controls of the inserts as parameters of the registry (XTM.WBSps.ca#258).
//! - plugin.rs: the host plugin, /api/inserts and the inserts service.

mod params;
mod plugin;
pub use plugin::plug;

use serde_json::{Map, Value};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use wbs_insert_dsp::InsertChains;

/// The receivers that can have inserts. Why: the chains have one slot for each.
pub const SLOTS: [&str; 2] = ["network", "moip"];

/// Gives the chains. The first call loads inserts.json. Why: the routes and the receivers share one set of chains.
fn state() -> &'static Mutex<InsertChains> {
    static CHAINS: OnceLock<Mutex<InsertChains>> = OnceLock::new();
    CHAINS.get_or_init(|| Mutex::new(load()))
}

/// Locks the chains. Why: the receiver threads and the routes use them at the same time.
fn lock() -> std::sync::MutexGuard<'static, InsertChains> {
    state().lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Tells if a slot has an insert switched in. Why: a receiver skips `process` when it is false.
pub fn active(slot: &str) -> bool {
    lock().active(slot)
}

/// Runs the inserts of a slot on planar audio, in place. Why: the receivers call it for each packet.
pub fn process(slot: &str, sample_rate: u32, planar: &mut [Vec<f32>]) {
    let mut channels: Vec<&mut [f32]> = planar.iter_mut().map(|channel| channel.as_mut_slice()).collect();
    lock().process(slot, sample_rate, &mut channels);
}

/// Gives GET /api/inserts: the inserts of each slot, their settings and meters, and the modules on offer.
/// Why: the inserts face of the XTM shows it.
pub fn status() -> Value {
    let chains = lock();
    let mut status = chains.status();
    status["by_module"] = params::by_module(&chains);
    status
}

/// Gives the insert chains as devices: one for each receiver slot (network, moip), with its modules in order.
///
/// Why: GET /api/plugins lists them. It reads the chains under their lock (no file read after the load), so it is fast.
pub fn devices() -> Vec<wbs_plugin::Device> {
    devices_of(&lock())
}

/// Makes the devices from a set of chains. Why: the unit test can give fixed chains.
fn devices_of(chains: &InsertChains) -> Vec<wbs_plugin::Device> {
    chains.slots
        .iter()
        .map(|slot| {
            let chain = chains.chains.get(slot).map(Vec::as_slice).unwrap_or(&[]);
            wbs_plugin::Device {
                id: slot.clone(),
                label: format!("{} INSERTS", slot.to_ascii_uppercase()),
                kind: "insert-chain".into(),
                on: chain.iter().any(|insert| insert.on),
                writes: Vec::new(),
                reads: Vec::new(),
                endpoints: vec![format!("/api/inserts#{slot}")],
                extra: serde_json::json!({
                    "receiver": slot,
                    "modules": chain.iter().map(|insert| serde_json::json!({"module": insert.module, "on": insert.on})).collect::<Vec<_>>(),
                }),
            }
        })
        .collect()
}

/// Applies one POST and saves inserts.json. Gives the whole status. Why: the inserts face changes the chains with it.
pub fn post(body: &Map<String, Value>) -> Result<Value, String> {
    let what = apply(&mut lock(), body).inspect_err(|error| wbs_log::warn("inserts", error))?;
    wbs_log::information("inserts", &what);
    params::declare_chains(&lock());
    save();
    Ok(status())
}

/// Declares the parameters of the inserts that are in the chains now. Why: `plug` calls it, so that the inserts of
/// inserts.json have their parameters from the start.
fn declare_parameters() {
    params::declare_chains(&lock());
}

/// Applies one command to the chains. A command with `module` and no `index` names the insert by its module and copy
/// number. Why: a parameter of the registry must reach the same insert after a move in the chain.
fn apply(chains: &mut InsertChains, body: &Map<String, Value>) -> Result<String, String> {
    match (body.get("module").and_then(Value::as_str), body.get("index")) {
        (Some(module), None) => {
            let slot = body.get("slot").and_then(Value::as_str).unwrap_or_default();
            let copy = body.get("copy").and_then(Value::as_u64).unwrap_or(1) as usize;
            let mut command = body.clone();
            command.insert("index".into(), params::position(chains, slot, module, copy)?.into());
            chains.post(&command)
        }
        _ => chains.post(body),
    }
}

/// Gives the path of inserts.json, beside the log. Why: the inserts stay after a restart.
fn file() -> PathBuf {
    wbs_log::log_path().with_file_name("inserts.json")
}

/// Writes the chains to inserts.json. Why: `post` calls it after each change.
fn save() {
    let saved = lock().save();
    let path = file();
    if let Some(folder) = path.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    if let Err(error) = std::fs::write(&path, serde_json::to_string_pretty(&saved).unwrap_or_default()) {
        wbs_log::warn("inserts", &format!("could not save {}: {error}", path.display()));
    }
}

/// Reads inserts.json into new chains and logs each chain. A bad file gives no inserts.
/// Why: `state` loads the chains one time.
fn load() -> InsertChains {
    let mut chains = InsertChains::new(&SLOTS);
    let Ok(text) = std::fs::read_to_string(file()) else { return chains };
    match serde_json::from_str::<Value>(&text) {
        Ok(value) => chains.load(&value),
        Err(_) => wbs_log::warn("inserts", "inserts.json is not readable; starting with no inserts"),
    }
    for (slot, chain) in &chains.chains {
        if !chain.is_empty() {
            wbs_log::information("inserts", &format!("{slot}: {}", chain.iter().map(|insert| format!("{}{}", insert.module, if insert.on { "" } else { " (out)" })).collect::<Vec<_>>().join(" → ")));
        }
    }
    chains
}

/// The unit test of the devices.
#[cfg(test)]
mod tests {
    /// Checks that the devices are the slots, with their modules.
    #[test]
    fn devices_are_the_slots_with_their_modules() {
        let mut chains = wbs_insert_dsp::InsertChains::new(&super::SLOTS);
        chains.chains.insert("moip".into(), vec![wbs_insert_dsp::InsertSlot::new("M466").unwrap()]);
        let devices = super::devices_of(&chains);
        assert_eq!(devices.iter().map(|device| device.id.as_str()).collect::<Vec<_>>(), ["network", "moip"]);
        assert!(!devices[0].on);
        assert_eq!((devices[1].kind.as_str(), devices[1].endpoints[0].as_str()), ("insert-chain", "/api/inserts#moip"));
        assert_eq!(devices[1].extra["modules"][0]["module"], "M466");
    }
}
