// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The MXL (Media eXchange Layer) reader and writer (crate wbs-mxl-sdk).
//!
//! Why: the user asked for it (user, 2026-12-11: "a second MXL reader and writer ... this SDK (Software Development Kit) in the purest form as
//! an SDK, used as a reference and changeable into play").
//!
//! There are two readers and two writers, side by side, so that each can be tested against the other:
//! - **WBS (Ward-Beck Systems) reader and writer** (apps/mxl): the Tap's own Rust. It uses the engine's rings and a byte-offset reader of
//!   the flows of other writers.
//! - **MXL reader and writer** (this crate): the official MXL SDK (submodule `MXL-SDK`, github.com/dmf-mxl/mxl, not
//!   changed). It uses its own Rust bindings to the C API (Application Programming Interface) of the SDK's docs/Usage.md: one instance for each domain,
//!   one flow reader or writer for each flow, samples read and written by index, and released after use.
//!
//! The settings:
//! - `reader`: "WBS" or "MXL". This reader reads every flow that the engine does not write itself. The receivers,
//!   the meters and the router all read through the engine, which asks `services::mxl_sdk().reader_in_play()`.
//! - `writer`: when on, the MXL writer copies the engine's flows into domain `domain-wbs-mxl-sdk`, one flow for each
//!   flow, at the same TAI (International Atomic Time) index. `flows` selects the flows (the engine's own "wbs-flow-…" flows by default). Each
//!   copy gets an id made from the WBS flow's id, and the label + " · MXL". The Tap finds these flows like all
//!   other flows. Thus the WBS reader reads what the MXL writer wrote, and the MXL reader reads what the WBS writer
//!   wrote.
//! - `GET /api/mxlsdk/compare?flow=<id>` reads the same samples through both readers and gives the difference.
//!
//! The Tap loads libmxl at run time from the first of: `WBS_MXL_SO`, the SDK's own build
//! (linux/build-mxl-sdk.sh), the folder of the Tap, /opt/mxl/lib, the system's libraries. Without libmxl, the MXL
//! side answers NO SDK, and the WBS side continues.
//!
//! This file holds the settings, the status and the devices. Other files:
//! - sdk.rs: the libmxl bindings, the MXL reader, the writer's copy loop and the compare (Unix only).
//! - data.rs: the ANC (Ancillary data) data flows (video/smpte291) that the M5040T chat room writes and reads, grain by grain
//!   (ANC.WBSps.ca#1; Unix only).
//! - picture.rs: one look at a video or data flow (head, mean luma, fingerprint) for the M445 changeover (Unix only).
//! - plugin.rs: the plugin that connects the crate to the Tap host.

pub mod plugin;
pub use plugin::plug;

#[cfg(unix)]
mod data;
#[cfg(unix)]
mod picture;
#[cfg(unix)]
mod reader;
#[cfg(unix)]
mod sdk;
#[cfg(unix)]
mod writer;

use serde_json::{json, Value};
use std::sync::atomic::{AtomicBool, Ordering};

/// True when the MXL reader is in use (false: the WBS reader). Why: the engine asks for it at each read.
static READER_MXL: AtomicBool = AtomicBool::new(false);
/// True when the MXL writer copies the engine's flows. Why: the copy loop in sdk.rs checks it.
static WRITER_ON: AtomicBool = AtomicBool::new(false);
/// The engine flows that the MXL writer copies.
/// - Empty: the engine's own flows (ids "wbs-flow-…": the master, the POD-33 reference tones, the 8-channel ID, the Bit
///   Spitters).
/// - ["*"]: every flow that the engine writes (about 250 flows: about one more CPU (Central Processing Unit) core).
/// - Else: the given ids.
///
/// Why: a copy of all flows costs a CPU core, so the default is a small set.
static WRITER_FLOWS: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());

/// Gives the selected flows (see `WRITER_FLOWS`). Why: the status and the devices show them.
pub fn writer_flows() -> Vec<String> {
    WRITER_FLOWS.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
}

/// Gives true when the MXL writer copies the engine flow `id`. Why: the copy loop selects its flows with it.
pub fn writer_copies(id: &str) -> bool {
    let selection = WRITER_FLOWS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if selection.is_empty() {
        id.starts_with("wbs-flow-")
    } else {
        selection.iter().any(|selected| selected == "*" || selected == id)
    }
}

/// Sets the selected flows (POST /api/mxlsdk "flows"). Why: the user chooses what the writer copies.
pub fn set_writer_flows(flows: Vec<String>) {
    *WRITER_FLOWS.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = flows;
}

/// The domain that the MXL writer writes into, under the MXL root (`wbs_common::shared_memory_base()`).
/// Why: the copies must not mix with the engine's own domain.
pub const SDK_DOMAIN_FOLDER: &str = "domain-wbs-mxl-sdk";

/// Gives true when the MXL reader is in use. Why: the engine and the status ask for it.
pub fn reader_in_play() -> bool {
    READER_MXL.load(Ordering::Relaxed)
}

/// Puts the MXL reader (`mxl` true) or the WBS reader in use, and logs it. Gives NO SDK when libmxl is not loaded.
///
/// Why: POST /api/mxlsdk "reader" changes the reader, so that the two readers can be compared in use.
pub fn set_reader(mxl: bool) -> Result<(), String> {
    if mxl && !sdk_loaded() {
        return Err(no_sdk());
    }
    READER_MXL.store(mxl, Ordering::Relaxed);
    wbs_log::information("MXL", &format!("reader in play: {}", if mxl { "MXL (SDK)" } else { "WBS" }));
    Ok(())
}

/// Gives true when the MXL writer is on. Why: the status and the devices show it.
pub fn writer_on() -> bool {
    WRITER_ON.load(Ordering::Relaxed)
}

/// Sets the MXL writer on or off, and logs it. Gives NO SDK when libmxl is not loaded.
///
/// Why: POST /api/mxlsdk "writer" starts or stops the copies.
pub fn set_writer(on: bool) -> Result<(), String> {
    if on && !sdk_loaded() {
        return Err(no_sdk());
    }
    WRITER_ON.store(on, Ordering::Relaxed);
    wbs_log::information("MXL", &format!("MXL (SDK) writer {}", if on { "on" } else { "off" }));
    #[cfg(unix)]
    sdk::writer_switched(on);
    Ok(())
}

/// Gives the NO SDK error text with the load error. Why: `set_reader` and `set_writer` refuse with it.
fn no_sdk() -> String {
    format!("NO SDK: libmxl not loaded ({})", sdk_error())
}

/// Gives true when libmxl is loaded. Why: the MXL side works only with libmxl.
#[cfg(unix)]
fn sdk_loaded() -> bool {
    sdk::api().is_some()
}
/// Gives false: the MXL SDK builds only for Linux and macOS. Why: the same call on all systems.
#[cfg(not(unix))]
fn sdk_loaded() -> bool {
    false
}

/// Gives the reason why libmxl did not load. Why: the errors and the status show it.
#[cfg(unix)]
fn sdk_error() -> String {
    sdk::load_error()
}
/// Gives the reason on systems without the SDK. Why: the same call on all systems.
#[cfg(not(unix))]
fn sdk_error() -> String {
    "the MXL SDK builds for Linux and macOS".into()
}

/// Gives the MXL reader and the MXL writer as devices (GET /api/plugins): which reader is in use, and the copies
/// that the writer makes (each copy reads a WBS flow and writes its MXL twin in domain-wbs-mxl-sdk).
/// It is fast: it reads flags and the writer's list, and does not load the SDK.
///
/// Why: each plugin lists its instances (Plugin::devices), so that the pages show what each plugin does.
pub fn devices() -> Vec<wbs_plugin::Device> {
    #[cfg(unix)]
    let copies = sdk::writer_flows();
    #[cfg(not(unix))]
    let copies = json!([]);
    devices_of(reader_in_play(), writer_on(), &copies)
}

/// Makes the two devices from the given state. Why: the unit test calls it without the SDK.
fn devices_of(reader: bool, writer: bool, copies: &Value) -> Vec<wbs_plugin::Device> {
    let column_of = |key: &str| copies.as_array().into_iter().flatten().filter_map(|copy| copy.get(key).and_then(Value::as_str).map(String::from)).collect::<Vec<_>>();
    vec![
        wbs_plugin::Device {
            id: "reader".into(),
            label: "MXL READER".into(),
            kind: "mxl-reader".into(),
            on: reader,
            writes: Vec::new(),
            reads: Vec::new(),
            endpoints: vec!["/api/mxlsdk#reader".into(), "/api/mxlsdk/compare".into()],
            extra: json!({"in_play": if reader { "MXL" } else { "WBS" }}),
        },
        wbs_plugin::Device {
            id: "writer".into(),
            label: "MXL WRITER".into(),
            kind: "mxl-writer".into(),
            on: writer,
            writes: column_of("flow"),
            reads: column_of("from"),
            endpoints: vec!["/api/mxlsdk#writer".into()],
            extra: json!({"domain": SDK_DOMAIN_FOLDER, "flows": writer_flows()}),
        },
    ]
}

/// Gives the answer of GET /api/mxlsdk: the reader, the writers, the SDK, the domain and the copies.
/// Why: the face shows the state of both sides.
pub fn status() -> Value {
    #[cfg(unix)]
    let (sdk, writes, data) = (sdk::describe(), sdk::writer_flows(), json!({"domain": data::DATA_DOMAIN_FOLDER, "writes": data::written()}));
    #[cfg(not(unix))]
    let (sdk, writes, data) = (json!({"loaded": false, "error": sdk_error()}), json!([]), json!({"writes": []}));
    json!({
        "reader": if reader_in_play() { "MXL" } else { "WBS" },
        "writer": {"WBS": true, "MXL": writer_on(), "flows": writer_flows()},
        "sdk": sdk,
        "domain": SDK_DOMAIN_FOLDER,
        "writes": writes,
        "data": data,
    })
}

/// Gives the answer of GET /api/mxlsdk/compare?flow=<id>&count=<n>: the last `count` samples of a flow (before its
/// head), through the WBS reader and through the MXL reader.
///
/// Why: the user tests one reader against the other.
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

/// The `services::MxlSdk` service that the engine reads through. Why: the engine does not depend on this crate.
pub(crate) struct Service;

impl wbs_plugin::services::MxlSdk for Service {
    /// Gives true when the MXL reader is in use. Why: the engine asks before each read of another flow.
    fn reader_in_play(&self) -> bool {
        reader_in_play()
    }
    /// Gives the facts of a flow through the MXL reader. Why: the engine sizes its reads with them.
    #[cfg(unix)]
    fn flow_information(&self, flow_id: &str) -> Option<wbs_plugin::services::FlowInformation> {
        sdk::reader(flow_id).map(|flow_reader| flow_reader.flow_information())
    }
    /// Gives the ring position of the head through the MXL reader. Why: the engine reads up to it.
    #[cfg(unix)]
    fn write_head(&self, flow_id: &str) -> Option<usize> {
        sdk::reader(flow_id)?.write_head()
    }
    /// Gives the absolute head index through the MXL reader. Why: the receivers align to it.
    #[cfg(unix)]
    fn write_index(&self, flow_id: &str) -> Option<u64> {
        sdk::reader(flow_id)?.head_index()
    }
    /// Reads planar frames through the MXL reader. Why: the engine reads other flows with it.
    #[cfg(unix)]
    fn read_planar(&self, flow_id: &str, start: usize, count: usize) -> Vec<Vec<f32>> {
        sdk::reader(flow_id).map(|flow_reader| flow_reader.read_planar(start, count)).unwrap_or_default()
    }
    /// Tells if libmxl is loaded. Why: the M5040T shows MXL off without it.
    fn sdk_loaded(&self) -> bool {
        sdk_loaded()
    }
    /// Writes one ANC grain of a data flow (data.rs). Why: the M5040T writes each talker's lines as an MXL flow.
    #[cfg(unix)]
    fn data_write(&self, key: &str, label: &str, grain: &[u8]) -> Result<String, String> {
        if !sdk_loaded() {
            return Err(no_sdk());
        }
        data::data_write(key, label, grain)
    }
    /// Gives the ANC data flows on this machine (data.rs). Why: a chat seat can listen to one.
    #[cfg(unix)]
    fn data_flows(&self) -> Vec<Value> {
        data::data_flows()
    }
    /// Reads the new grains of a data flow (data.rs). Why: a chat seat reads its talker's MXL flow.
    #[cfg(unix)]
    fn data_read(&self, flow_id: &str, after: u64) -> Result<(u64, Vec<Vec<u8>>), String> {
        if !sdk_loaded() {
            return Err(no_sdk());
        }
        data::data_read(flow_id, after)
    }
    /// Looks at the newest grain of a video or data flow (picture.rs). Why: the M445 changeover probes pictures.
    #[cfg(unix)]
    fn picture_probe(&self, flow_id: &str) -> Result<wbs_plugin::services::PictureProbe, String> {
        if !sdk_loaded() {
            return Err(no_sdk());
        }
        picture::picture_probe(flow_id)
    }
}

/// Starts the background work: the MXL writer's copy loop. Why: the host calls it at start (Plugin::start).
pub(crate) fn start() {
    #[cfg(unix)]
    sdk::start();
}

#[cfg(test)]
mod tests {
    #[test]
    fn devices_reader_and_writer() {
        let copies = serde_json::json!([{"from": "wbs-flow-master", "flow": "4d584c00-0000-8000-8000-000000000000"}]);
        let devices = super::devices_of(true, false, &copies);
        assert_eq!(devices.iter().map(|device| device.id.as_str()).collect::<Vec<_>>(), ["reader", "writer"]);
        assert!(devices[0].on && !devices[1].on);
        assert_eq!((devices[1].reads[0].as_str(), devices[1].writes[0].as_str()), ("wbs-flow-master", "4d584c00-0000-8000-8000-000000000000"));
        assert_eq!(devices[0].extra["in_play"], "MXL");
    }
}
