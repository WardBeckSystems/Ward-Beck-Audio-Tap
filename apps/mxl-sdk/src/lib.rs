// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MXL reader and writer (user, 2026-12-11: "a second MXL reader and writer ... this SDK in the purest form as
//! an SDK, used as a reference and changeable into play").
//!
//! Two readers and two writers, side by side, so each can be tested against the other:
//! - **WBS reader and writer** (apps/mxl): the Tap's own Rust, the engine's rings and a byte-offset reader of
//!   other writers' flows.
//! - **MXL reader and writer** (this crate): the official MXL SDK (submodule `MXL-SDK`, github.com/dmf-mxl/mxl,
//!   untouched) through its own Rust bindings, the C API of its docs/Usage.md: an instance per domain, a flow
//!   reader / writer per flow, samples read and written by index, released when done.
//!
//! In play:
//! - `reader`: "WBS" or "MXL" — which one reads every flow the engine does not write itself (the receivers, the
//!   meters, the router all go through the engine, which asks `services::mxl_sdk().reader_in_play()`).
//! - `writer`: on = the MXL writer copies the engine's flows (`flows`: its own "wbs-flow-…" unless told otherwise)
//!   into domain `domain-wbs-mxl-sdk`, a flow each
//!   (its id from the WBS flow's, label + " · MXL"), at the same TAI index. Those flows are found like any other, so
//!   the WBS reader reads what the MXL writer wrote and the MXL reader what the WBS writer wrote.
//! - `GET /api/mxlsdk/compare?flow=<id>` reads the same samples through both readers and says how far apart they are.
//!
//! libmxl is loaded at run time: `WBS_MXL_SO`, else the SDK's own build (linux/build-mxl-sdk.sh), else beside the
//! Tap, else /opt/mxl/lib, else the system's. Without it the MXL side answers NO SDK and the WBS side carries on.

pub mod plugin;
pub use plugin::plug;

#[cfg(unix)]
mod sdk;

use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};

/// The MXL reader in play (else the WBS reader).
static READER_MXL: AtomicBool = AtomicBool::new(false);
/// The MXL writer copying the engine's flows.
static WRITER_ON: AtomicBool = AtomicBool::new(false);
/// Which of the engine's flows it copies: empty = the engine's own (ids "wbs-flow-…": the master, the POD-33 REFs,
/// the 8-channel ID, the Bit Spitters), ["*"] = every flow the engine writes (some 250: about a core more), else these.
static WRITER_FLOWS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

pub fn writer_flows() -> Vec<String> {
    WRITER_FLOWS.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Is the engine flow `id` one the MXL writer copies?
pub fn writer_copies(id: &str) -> bool {
    let sel = WRITER_FLOWS.lock().unwrap_or_else(|e| e.into_inner());
    if sel.is_empty() {
        id.starts_with("wbs-flow-")
    } else {
        sel.iter().any(|s| s == "*" || s == id)
    }
}

pub fn set_writer_flows(flows: Vec<String>) {
    *WRITER_FLOWS.lock().unwrap_or_else(|e| e.into_inner()) = flows;
}

/// The domain the MXL writer writes in, under the MXL root (util::shm_base()).
pub const SDK_DOMAIN_DIR: &str = "domain-wbs-mxl-sdk";

pub fn reader_in_play() -> bool {
    READER_MXL.load(Ordering::Relaxed)
}

pub fn set_reader(mxl: bool) -> Result<(), String> {
    if mxl && !sdk_loaded() {
        return Err(no_sdk());
    }
    READER_MXL.store(mxl, Ordering::Relaxed);
    wbs_log::info("MXL", &format!("reader in play: {}", if mxl { "MXL (SDK)" } else { "WBS" }));
    Ok(())
}

pub fn writer_on() -> bool {
    WRITER_ON.load(Ordering::Relaxed)
}

pub fn set_writer(on: bool) -> Result<(), String> {
    if on && !sdk_loaded() {
        return Err(no_sdk());
    }
    WRITER_ON.store(on, Ordering::Relaxed);
    wbs_log::info("MXL", &format!("MXL (SDK) writer {}", if on { "on" } else { "off" }));
    #[cfg(unix)]
    sdk::writer_switched(on);
    Ok(())
}

fn no_sdk() -> String {
    format!("NO SDK: libmxl not loaded ({})", sdk_error())
}

#[cfg(unix)]
fn sdk_loaded() -> bool {
    sdk::api().is_some()
}
#[cfg(not(unix))]
fn sdk_loaded() -> bool {
    false
}

#[cfg(unix)]
fn sdk_error() -> String {
    sdk::load_error()
}
#[cfg(not(unix))]
fn sdk_error() -> String {
    "the MXL SDK builds for Linux and macOS".into()
}

/// GET /api/mxlsdk
pub fn status() -> Value {
    #[cfg(unix)]
    let (sdk, writes) = (sdk::describe(), sdk::writer_flows());
    #[cfg(not(unix))]
    let (sdk, writes) = (json!({"loaded": false, "error": sdk_error()}), json!([]));
    json!({
        "reader": if reader_in_play() { "MXL" } else { "WBS" },
        "writer": {"WBS": true, "MXL": writer_on(), "flows": writer_flows()},
        "sdk": sdk,
        "domain": SDK_DOMAIN_DIR,
        "writes": writes,
    })
}

/// GET /api/mxlsdk/compare?flow=<id>&count=<n>: the last `count` samples of a flow (before its head) through the
/// WBS reader and through the MXL reader.
pub fn compare(flow_id: &str, count: usize) -> Value {
    #[cfg(unix)]
    {
        sdk::compare(flow_id, count)
    }
    #[cfg(not(unix))]
    {
        let _ = (flow_id, count);
        json!({"error": sdk_error()})
    }
}

pub(crate) struct Service;

impl wbs_plugin::services::MxlSdk for Service {
    fn reader_in_play(&self) -> bool {
        reader_in_play()
    }
    #[cfg(unix)]
    fn flow_info(&self, flow_id: &str) -> Option<wbs_plugin::services::FlowInfo> {
        sdk::reader(flow_id).map(|r| r.info())
    }
    #[cfg(unix)]
    fn write_head(&self, flow_id: &str) -> Option<usize> {
        sdk::reader(flow_id)?.write_head()
    }
    #[cfg(unix)]
    fn write_index(&self, flow_id: &str) -> Option<u64> {
        sdk::reader(flow_id)?.head_index()
    }
    #[cfg(unix)]
    fn read_planar(&self, flow_id: &str, start: usize, count: usize) -> Vec<Vec<f32>> {
        sdk::reader(flow_id).map(|r| r.read_planar(start, count)).unwrap_or_default()
    }
}

/// Background work: the MXL writer's copy loop.
pub(crate) fn start() {
    #[cfg(unix)]
    sdk::start();
}
