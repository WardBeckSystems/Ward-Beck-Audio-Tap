// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! One camera model for the PTZ (Pan-Tilt-Zoom) and the CCU (Camera Control Unit) buckets: a model set here reaches the CCU
//! camera on the same network host, and a new camera here takes the model the CCU already has (XTM.WBSps.ca#194).
//!
//! Why through the plugin API (Application Programming Interface): no application uses another's crate, and either
//! bucket may be left out of an install. apps/x-ccu/src/model_share.rs is the other half; it sends nothing that is
//! already so, which is what ends the exchange.

use crate::engine::Engine;
use crate::profile::{Profile, STANDARD};
use serde_json::{json, Value};

/// The host of "host:port" or "host", in small letters. Why: the two buckets may name different ports of one head.
fn host(address: &str) -> String {
    address.trim().split(':').next().unwrap_or("").to_ascii_lowercase()
}

/// The CCU's cameras as (number, VISCA (Video System Control Architecture) host, model). Empty without the CCU.
fn ccu_cameras() -> Vec<(u64, String, String)> {
    let Some(Ok(wbs_plugin::Reply::Json(_, bytes))) = wbs_plugin::route_get("/api/ccu", "") else { return Vec::new() };
    let reply: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
    reply["cams"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|camera| {
            let address = host(camera["link"]["visca"].as_str()?);
            let model = camera["link"]["model"].as_str().filter(|model| !model.is_empty()).unwrap_or(STANDARD.name);
            (!address.is_empty()).then(|| (camera["n"].as_u64().unwrap_or(0), address, model.to_string()))
        })
        .collect()
}

/// Settles the model of camera `number` with the CCU. `named`: the operator just named the model here, so it wins.
/// Without that, a camera still `standard` takes the CCU's model, and a named one is given to the CCU.
pub fn settle(engine: &Engine, number: u32, named: bool) {
    let Some(camera) = engine.camera(number) else { return };
    let configuration = camera.configuration();
    let here = host(&configuration.address);
    for (ccu_number, _, ccu_model) in ccu_cameras().into_iter().filter(|(_, address, _)| *address == here) {
        let model = camera.configuration().profile.name;
        if ccu_model == model {
            continue;
        }
        if !named && model == STANDARD.name {
            if let Some(profile) = Profile::parse(&ccu_model) {
                let _ = engine.configure(number, |settings| settings.profile = profile);
            }
        } else {
            let body = json!({"cam": ccu_number, "link": {"model": model}}).to_string();
            let _ = wbs_plugin::route_post("/api/ccu", &body);
        }
    }
}
