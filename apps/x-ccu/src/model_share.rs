// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! One camera model for the CCU (Camera Control Unit) and the PTZ (Pan-Tilt-Zoom) buckets: a model set here reaches the
//! PTZ camera on the same network host, and a camera linked here takes the model the PTZ already has (XTM.WBSps.ca#194).
//!
//! Why through the plugin API (Application Programming Interface): no application uses another's crate, and either
//! bucket may be left out of an install. apps/x-ptz/src/model_share.rs is the other half; it sends nothing that is
//! already so, which is what ends the exchange.

use crate::head::Head;
use serde_json::{json, Value};

/// The host of "host:port" or "host", in small letters. Why: the two buckets may name different ports of one head.
fn host(address: &str) -> String {
    address.trim().split(':').next().unwrap_or("").to_ascii_lowercase()
}

/// The PTZ cameras as (number, host, model). Empty without the PTZ bucket.
fn ptz_cameras() -> Vec<(u64, String, String)> {
    let Some(Ok(wbs_plugin::Reply::Json(_, bytes))) = wbs_plugin::route_get("/api/ptz", "") else { return Vec::new() };
    let reply: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    reply["cameras"]
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(number, camera)| Some((number.parse().ok()?, host(camera["address"].as_str()?), camera["model"].as_str()?.to_string())))
        .collect()
}

/// Settles the model of camera `number` with the PTZ bucket. `named`: the operator just named the model here, so it
/// wins. Without that (a new VISCA (Video System Control Architecture) address), a camera still `standard` takes the
/// PTZ camera's model, and a named one is given to it.
pub fn settle(number: u32, named: bool) {
    let Some(link) = crate::status()["cams"].as_array().and_then(|cameras| cameras.iter().find(|camera| camera["n"] == number)).map(|camera| camera["link"].clone()) else { return };
    let here = host(link["visca"].as_str().unwrap_or(""));
    if here.is_empty() {
        return;
    }
    let model = Head::parse(link["model"].as_str().unwrap_or("")).unwrap_or(Head::Standard).name();
    for (ptz_number, _, ptz_model) in ptz_cameras().into_iter().filter(|(_, address, _)| *address == here) {
        if ptz_model == model {
            continue;
        }
        if !named && model == Head::Standard.name() {
            let _ = crate::post(&json!({"cam": number, "link": {"model": ptz_model}}));
        } else {
            let _ = wbs_plugin::route_post("/api/ptz", &json!({"camera": ptz_number, "model": model}).to_string());
        }
    }
}
