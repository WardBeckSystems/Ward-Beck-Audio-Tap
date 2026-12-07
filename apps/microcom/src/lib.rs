// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! MICROCOM: the MicroCOM intercom matrix engine running behind the scenes in the Tap, the same engine
//! the MicroCOM simulator runs in the browser (2048 ports in 32 productions of 64: panels, IFB/Mic,
//! remotes, utility; keys, groups, call and camera arrays, ISOs, conferences, EPC pegboard events,
//! extended cross-production keys, relays, talent mics, people and places). The XTM's MicroCOM III
//! screen talks to it with the simulator's WebSocket messages, carried over HTTP:
//!
//! POST /api/microcom/open  {}                     {"id": n, "msgs": [hello, snapshot]}
//! POST /api/microcom/send  {"id": n, "data": msg} {"msgs": [direct reply?, ...queued broadcasts]}
//! GET  /api/microcom/poll?id=n                    {"msgs": [...queued broadcasts]}
//! POST /api/microcom/close {"id": n}              {"ok": true}
//! GET  /api/microcom                              {"ok", "ports", "productions", "slice", "clients", "routes", "active", "proto"}
//!
//! A connection neither polled nor sent to for 150 s is dropped (404 after that: open a new one).
//! Not carried here (answered {"t": "error", "message": "not in the Tap engine"}): intercom audio,
//! proximity, said-history and clips, the serial FacilityLink (MCOM.EXE), MCOM setup import, panel links.
//! Kept in microcom.json beside the log; a first start loads the demo programming.

pub mod config;
pub mod demo;
pub mod engine;
pub mod host;
pub mod js;
pub mod omap;
pub mod plugin;
pub mod profile;
pub mod routing;

pub use plugin::plug;

use host::Host;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::Duration;

/// The engine's tick (state broadcasts are coalesced to this, as in the browser engine).
pub const TICK: Duration = Duration::from_millis(150);

/// Where the engine state is kept.
pub fn store_path() -> PathBuf {
    wbs_log::log_path().with_file_name("microcom.json")
}

/// The one engine of this Tap (loaded, or demo-programmed, on first use).
pub fn host() -> MutexGuard<'static, Host> {
    static H: OnceLock<Mutex<Host>> = OnceLock::new();
    H.get_or_init(|| Mutex::new(Host::new(Some(store_path())))).lock().unwrap_or_else(|e| e.into_inner())
}

/// Start the engine and its ticker.
pub fn start() {
    drop(host());
    std::thread::Builder::new()
        .name("microcom".into())
        .spawn(|| loop {
            std::thread::sleep(TICK);
            host().tick();
        })
        .ok();
}
