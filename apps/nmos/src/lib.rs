// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The NMOS IS-04 and AoIP discovery. This is the port of ward-beck-audio-tab.py (NMOS_REGISTRY, DANTE_REGISTRY,
//! RAVENNA_REGISTRY, AOIP_TELEMETRY, nmos_discovery_loop).
//!
//! User request: the Tap finds the NMOS nodes, the Dante devices and the RAVENNA streams on the network.
//!
//! Files:
//! - lib.rs: the registries, the AoIP round and the discovery loop (this file).
//! - is04.rs: the NMOS IS-04 node discovery.
//! - plugin.rs: the host plugin, /api/nmos and the NMOS service.

// The host plugin: the routes, the services and the start (plugin.rs).
pub mod plugin;
pub use plugin::plug;

mod is04;
pub use is04::{discover_nmos_nodes, parse_avahi};

use serde_json::{Map, Value};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use wbs_common::{guard, state_lock};
use wbs_plugin::services;
use wbs_pyshim as py;
use wbs_common::is_shutting_down;

/// The registries of the discovery. Why: the routes and the services read what the last round found.
struct Registries {
    /// {ip: node dict}
    nmos: Map<String, Value>,
    /// {name: device dict}
    dante: Map<String, Value>,
    /// {name: stream dict}
    ravenna: Map<String, Value>,
    /// The complete telemetry of the 4th layer ({} until the first discovery round).
    aoip: Value,
}

/// Locks the registries. Why: the discovery thread writes them and the routes read them.
fn reg() -> MutexGuard<'static, Registries> {
    static R: OnceLock<Mutex<Registries>> = OnceLock::new();
    R.get_or_init(|| {
        Mutex::new(Registries {
            nmos: Map::new(),
            dante: Map::new(),
            ravenna: Map::new(),
            aoip: Value::Object(Map::new()),
        })
    })
    .lock()
    .unwrap_or_else(|e| e.into_inner())
}

/// Gives the NMOS nodes: `list(NMOS_REGISTRY.values())`. Why: GET /api/nmos and the NMOS service give them.
pub fn nmos_nodes() -> Vec<Value> {
    reg().nmos.values().cloned().collect()
}

/// Gives the number of NMOS nodes: `len(NMOS_REGISTRY)`. Why: GET /api/nmos gives the count.
pub fn nmos_count() -> usize {
    reg().nmos.len()
}

/// Gives the AoIP telemetry (AOIP_TELEMETRY). Why: `aoip_or_inspect` and `dante_ips` read it.
pub fn aoip_telemetry() -> Value {
    reg().aoip.clone()
}

/// Gives the telemetry, or a new inspection when it is empty: Python `AOIP_TELEMETRY if AOIP_TELEMETRY else
/// inspect_aoip()`. Why: the NMOS service gives the AoIP state before the first round ends.
pub fn aoip_or_inspect() -> Value {
    let t = aoip_telemetry();
    if py::truthy(&t) {
        t
    } else {
        services::pipeline().inspect_aoip(true)
    }
}

/// Gives the IP addresses of the Dante devices in the telemetry (the Dante IP provider of aoip_listener).
/// Why: the NMOS service gives them to the AoIP listener.
pub fn dante_ips() -> Vec<String> {
    let t = aoip_telemetry();
    t.get("dante")
        .and_then(|d| d.get("devices"))
        .and_then(|d| d.as_array())
        .map(|a| a.iter().filter_map(|d| d.get("ip").and_then(|i| i.as_str()).map(String::from)).collect())
        .unwrap_or_default()
}

/// Finds the AoIP announcements on the network: NMOS IS-04, Dante, RAVENNA, AES67 SAP, SIP.
/// Why: each round of the discovery loop calls it.
pub fn discover_aoip_network() {
    discover_nmos_nodes();
    let Some(aoip_data) = guard(|| services::pipeline().inspect_aoip(true)) else { return };
    let _g = state_lock();
    let mut r = reg();
    r.aoip = aoip_data.clone();
    let list = |k: &str, k2: &str| -> Vec<Value> {
        aoip_data.get(k).and_then(|d| d.get(k2)).and_then(|d| d.as_array()).cloned().unwrap_or_default()
    };
    for dev in list("dante", "devices") {
        let Some(name) = dev.get("name") else { return }; // In Python, a KeyError ended the round.
        r.dante.insert(py::str_of(name), dev.clone());
    }
    for rst in list("ravenna", "streams") {
        let Some(name) = rst.get("name") else { return };
        r.ravenna.insert(py::str_of(name), rst.clone());
    }
}

/// Runs in the background: each 5 s it refreshes the NMOS, Dante and RAVENNA announcements, the CBC Test Generator and
/// the sources of the patchbay. It stops when the Tap shuts down.
///
/// Why: the pages find the devices of the network with no scan of their own.
pub fn nmos_discovery_loop() {
    let mut first = true;
    while !is_shutting_down() {
        // While asleep (wbs_common::demand), do not run avahi-browse or pactl each 5 s. Look again when something
        // asks. The first round runs at the start, so that the first request of a page finds the network devices.
        if !first {
            wbs_common::demand::wait_awake();
        }
        first = false;
        let _ = guard(|| {
            discover_aoip_network();
            services::cbc().poll_generator();
            services::patchbay().refresh_sources();
        });
        for _ in 0..50 {
            if is_shutting_down() {
                return;
            }
            if !wbs_common::demand::awake() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
}
