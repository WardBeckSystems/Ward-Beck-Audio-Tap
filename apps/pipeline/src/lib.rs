// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The pipeline inspector: a report of the four layers of the Linux audio and AoIP pipeline.
//!
//! Why: this crate is the port of pipeline_inspector.py. The XTM and the `--check` command show the state of each
//! layer, from the sound card to the network. The layers:
//!   1. Kernel and hardware layer: the ALSA cards, the PCM devices and the mixer controls (aplay, amixer).
//!   2. Graph and session layer: the PipeWire graph and the WirePlumber session manager (wpctl, pw-dump).
//!   3. Shared-memory layer: the EBU DMF / MXL Float32 rings in /dev/shm/mxl.
//!   4. AoIP network layer: Dante, RAVENNA, AES67 SAP and NMOS IS-04 (avahi-browse).
//!
//! This file holds the full report and the layer-3 fallback. Other files:
//! - text.rs: the text helpers that copy the Python parse.
//! - alsa.rs: layer 1.
//! - pipewire.rs: layer 2.
//! - aoip.rs: layer 4, with its cache.
//! - plugin.rs: the plugin that connects the crate to the Tap host.
//!
//! API: GET /api/pipeline (the four layers), GET /api/pipeline/alsa, GET /api/pipeline/pipewire.
//!
//! CONTRACT: keep these pub signatures.

// The plugin connects the crate to the host: routes, services and start (plugin.rs).
pub mod plugin;
pub use plugin::plug;

mod alsa;
mod aoip;
mod pipewire;
mod text;

pub use alsa::inspect_alsa;
pub use aoip::inspect_aoip;
pub use pipewire::inspect_pipewire;

use serde_json::{json, Map, Value};

use wbs_common::{now_f64, shm_base};

/// The Python-compatible string helpers (they are in wbs_pyshim::text).
///
/// Why: this crate gave them before they moved to wbs_pyshim. The re-export keeps the public API.
pub use wbs_pyshim::text::{py_is_space, py_splitlines, py_strip};

/// Gives the layer-3 telemetry when no MXL engine runs: the domain folders under the MXL root.
///
/// Why: the report must show layer 3 also when the MXL plugin is not plugged in.
fn mxl_fallback() -> Value {
    let shm_path = shm_base();
    let exists = std::path::Path::new(&shm_path).exists();
    let mut domains: Vec<String> = Vec::new();
    if exists {
        if let Ok(rd) = std::fs::read_dir(&shm_path) {
            for e in rd.flatten() {
                if e.path().is_dir() {
                    domains.push(e.file_name().to_string_lossy().into_owned());
                }
            }
        }
    }
    let mut m = Map::new();
    m.insert("domain_id".into(), json!(domains.first().cloned().unwrap_or_else(|| "none".into())));
    m.insert("shm_base_dir".into(), json!(shm_path));
    m.insert("flows".into(), json!([]));
    m.insert("available".into(), json!(exists));
    Value::Object(m)
}

/// Gives the report of the four layers. `mxl_telemetry` is the MXL engine's telemetry. With None (or null), the
/// report reads the folders under the MXL root.
///
/// Why: GET /api/pipeline and `services::Pipeline::inspect_full` give this report. The AoIP layer comes from its
/// cache, so that the report does not wait for avahi-browse each time.
pub fn inspect_full_pipeline(mxl_telemetry: Option<Value>) -> Value {
    let mxl_info = match mxl_telemetry {
        Some(t) if !t.is_null() => t,
        _ => mxl_fallback(),
    };
    json!({
        "timestamp": now_f64(),
        "architecture": "Layered Linux Audio Pipeline & DMF/MXL Media Exchange",
        "layers": {
            "layer1_kernel_hardware": {
                "name": "Kernel & Hardware Layer (ALSA)",
                "description": "Kernel drivers, hardware mixer controls, and low-level PCM audio interfaces",
                "telemetry": inspect_alsa(),
            },
            "layer2_graph_session": {
                "name": "Graph & Session Layer (PipeWire & WirePlumber)",
                "description": "Unified multimedia graph server, routing nodes, links, and audio quantum management",
                "telemetry": inspect_pipewire(),
            },
            "layer3_shared_memory_mxl": {
                "name": "High-Throughput Shared-Memory Layer (EBU DMF / MXL)",
                "description": "Lock-free circular ring buffers in POSIX shared memory (/dev/shm/mxl) for Float32 continuous audio",
                "telemetry": mxl_info,
            },
            "layer4_network_aoip": {
                "name": "Network Audio-over-IP (AoIP) Layer",
                "description": "Dante, Ravenna/AES67 (Archwave), SAP announcements, NMOS IS-04 & MoipBuddy integration",
                "telemetry": inspect_aoip(true),
            },
        },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitlines_like_python() {
        assert_eq!(py_splitlines("a\r\nb\rc\n"), vec!["a", "b", "c"]);
        assert_eq!(py_splitlines(""), Vec::<&str>::new());
    }

    /// Prints the live JSON, to compare with the Python daemon: cargo test --lib -- --ignored --nocapture
    #[test]
    #[ignore]
    fn print_live() {
        println!("ALSA {}", inspect_alsa());
        println!("PIPEWIRE {}", inspect_pipewire());
        println!("AOIP {}", inspect_aoip(true));
        println!("FULL {}", inspect_full_pipeline(None));
    }
}
