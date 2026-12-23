// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The far calls of the ENCODE bucket, in one place: mxl-srt-gateway's REST API (Application Programming Interface) (`/api/v1/…`), mxl-webrtc-monitor's
//! REST API and its NMOS (Networked Media Open Specifications) node (IS-05 Connection API); the shapes are those of their sources (XTM.WBSps.ca#204).
//!
//! Why a separate file: the far APIs in one place; HTTP (HyperText Transfer Protocol) only, nothing of their code. The reads are cached 400 milliseconds;
//! each change forgets the cache.

use crate::http::Far;
use crate::state::{cached, lock, stale};
use serde_json::{json, Value};

/// The gateway's channels (each with its settings: direction, srt, enabled …).
pub fn gateway_channels() -> Result<Value, String> {
    let gateway = lock().gateway.clone();
    cached(&gateway, "/api/v1/channels")
}

/// One channel's status (state, SRT (Secure Reliable Transport) statistics).
pub fn gateway_status(id: &str) -> Result<Value, String> {
    let gateway = lock().gateway.clone();
    cached(&gateway, &format!("/api/v1/channels/{id}/status"))
}

/// One channel's settings document, fresh (it is sent back changed).
pub fn gateway_channel(id: &str) -> Result<Value, String> {
    let gateway = lock().gateway.clone();
    Far::new(&gateway).get(&format!("/api/v1/channels/{id}"))
}

/// Replaces one channel's settings with `doc`.
pub fn gateway_put(id: &str, document: &Value) -> Result<Value, String> {
    let gateway = lock().gateway.clone();
    let answer = Far::new(&gateway).call("PUT", &format!("/api/v1/channels/{id}"), Some(document));
    stale();
    answer
}

/// The monitor's channels (labels, both IS-05 legs, state).
pub fn monitor_channels() -> Result<Value, String> {
    let monitor = lock().monitor.clone();
    cached(&monitor, "/api/v1/channels")
}

/// The monitor's own list of its NMOS receivers, in channel order: `{"receivers": [{id, kind, label, state, …}]}`.
/// Why: `GET /api/v1/channels` names no receiver, and a receiver's label is whatever the user typed.
pub fn monitor_receivers() -> Result<Value, String> {
    let monitor = lock().monitor.clone();
    cached(&monitor, "/api/v1/nmos")
}

/// Stages and activates at once a route on receiver `rid` (IS-05, the MXL (Media eXchange Layer) transport of BCP-007-03): `flow` of
/// `domain`, or off when `flow` is None.
pub fn monitor_route(receiver_id: &str, route: Option<(&str, &str)>) -> Result<Value, String> {
    let node = lock().monitor_nmos.clone();
    let body = match route {
        Some((domain, flow)) => json!({
            "master_enable": true,
            "activation": {"mode": "activate_immediate"},
            "transport_params": [{"mxl_domain_id": domain, "mxl_flow_id": flow}],
        }),
        None => json!({"master_enable": false, "activation": {"mode": "activate_immediate"}}),
    };
    let answer = Far::new(&node).call("PATCH", &format!("/x-nmos/connection/v1.2/single/receivers/{receiver_id}/staged"), Some(&body));
    stale();
    answer
}
