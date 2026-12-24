// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The calls to an mxl-scopes (github.com/LeeO86/mxl-scopes, MIT, its own container; SPECIFICATION §9–10): what it
//! measures, its mode, and its one video input routed over NMOS (Networked Media Open Specifications) IS-05 (BCP-007-03 `urn:x-nmos:transport:mxl`).
//!
//! Why a separate file: talking to the scope is one job. The functions take the base address and give what they
//! read, so the bucket's lock is never held over the network.
//!
//!   GET   /metrics                  Prometheus: `mxl_scopes_luma_{min,max,mean}_code`, luma_{below,above}_legal_ratio,
//!                                   input_state{state=…} 1, update_rate_hz
//!   GET   /api/v1/info              receiver_id, ports.nmos
//!   GET   /api/v1/input             state, route {flow_id, domain_id}, label, width, height, rate
//!   GET   /api/v1/scope, PATCH      mode, layout (live; saved by the scope)
//!   PATCH :<nmos>/x-nmos/connection/v1.2/single/receivers/<id>/staged   the route (activate_immediate)

use crate::edits::percent;
use crate::prom;
use crate::remote::{self, url};
use serde_json::{json, Value};

/// The modes of the scope (its /api/v1/info `modes`). Why: the MODE ring of the X776.
pub const MODES: &[&str] = &["luma", "ycbcr-parade", "rgb-parade", "yrgb-parade", "rgb-overlay", "ycbcr-overlay", "vectorscope"];
/// The layouts of the scope. Why: SPLIT on the X776 puts the vectorscope beside the mode.
pub const LAYOUTS: &[&str] = &["single", "split"];

/// What the metrics say now. Why: the X775's readouts.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Reading {
    /// not_routed, waiting, running, holding, no_signal, format_mismatch
    pub state: String,
    /// average, lowest and highest luma of the last update, %; None where the mode has no Y′ plane
    pub mean: Option<f64>,
    pub minimum: Option<f64>,
    pub maximum: Option<f64>,
    /// share of samples below 64 / above 940, %
    pub below: Option<f64>,
    pub above: Option<f64>,
    pub rate_hertz: Option<f64>,
}

/// Reads `/metrics`. Why: the meter's numbers come from the Prometheus gauges (the issue's "metrics read by the Tap").
pub fn reading(base: &str) -> Result<Reading, String> {
    let samples = prom::parse(&remote::get_text(&url(base, "/metrics"))?);
    let gauge_of = |name: &str| prom::gauge(&samples, &format!("mxl_scopes_{name}"));
    Ok(Reading {
        state: prom::state(&samples, "mxl_scopes_input_state", "state").unwrap_or_default(),
        mean: gauge_of("luma_mean_code").map(percent),
        minimum: gauge_of("luma_min_code").map(percent),
        maximum: gauge_of("luma_max_code").map(percent),
        below: gauge_of("luma_below_legal_ratio").map(|ratio| ratio * 100.0),
        above: gauge_of("luma_above_legal_ratio").map(|ratio| ratio * 100.0),
        rate_hertz: gauge_of("update_rate_hz"),
    })
}

/// What the input is: its state, the routed flow and its format. Why: the source readouts of both modules.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Input {
    pub state: String,
    pub flow_id: String,
    pub label: String,
    /// "1080p50" and the like
    pub format: String,
}

/// Gives "1080p50", "1080i59.94" and the like; "" without a height. `rate` is the scope's own text: "50" for a whole
/// rate, "60000/1001" otherwise. Why: the SOURCE screens show the format.
pub fn format_of(height: u64, rate: &str, interlaced: bool) -> String {
    let (numerator, denominator) = rate.split_once('/').unwrap_or((rate, "1"));
    let frames = numerator.parse::<f64>().ok().zip(denominator.parse::<f64>().ok()).map(|(numerator, denominator)| numerator / denominator.max(1.0));
    match (height, frames) {
        (0, _) => String::new(),
        (height, Some(frames)) => format!("{height}{}{}", if interlaced { "i" } else { "p" }, (frames * 100.0).round() / 100.0),
        (height, None) => format!("{height}"),
    }
}

/// Reads `/api/v1/input`. Why: the SOURCE screen shows what is routed, whoever routed it.
pub fn input(base: &str) -> Result<Input, String> {
    let reply = remote::get(&url(base, "/api/v1/input"))?;
    let format = format_of(reply["height"].as_u64().unwrap_or(0), reply["rate"].as_str().unwrap_or(""), reply["interlaced"].as_bool() == Some(true));
    let on = reply["route"]["enable"].as_bool().unwrap_or(false);
    Ok(Input {
        state: reply["state"].as_str().unwrap_or("").into(),
        flow_id: if on { reply["route"]["flow_id"].as_str().unwrap_or("").into() } else { String::new() },
        label: reply["label"].as_str().unwrap_or("").into(),
        format,
    })
}

/// Reads the display settings: mode and layout. Why: the MODE ring shows what the scope does now.
pub fn scope(base: &str) -> Result<(String, String), String> {
    let reply = remote::get(&url(base, "/api/v1/scope"))?;
    Ok((reply["mode"].as_str().unwrap_or("").into(), reply["layout"].as_str().unwrap_or("single").into()))
}

/// Sets display settings (any of mode, layout). Why: the MODE ring and SPLIT; the scope checks and keeps them.
pub fn set_scope(base: &str, body: &Value) -> Result<(), String> {
    remote::call("PATCH", &url(base, "/api/v1/scope"), Some(body)).map(|_| ())
}

/// Routes the scope's one receiver to flow `flow` of MXL (Media eXchange Layer) domain `domain` (None: unrouted), over IS-05 on the
/// scope's own Connection API (Application Programming Interface). Why: the SOURCE pick; a controller routes a scope like any other MXL function.
pub fn route(base: &str, flow: Option<(&str, &str)>) -> Result<(), String> {
    let information = remote::get(&url(base, "/api/v1/info"))?;
    let receiver = information["receiver_id"].as_str().filter(|text| !text.is_empty()).ok_or("NO RECEIVER ID")?;
    let port = information["ports"]["nmos"].as_u64().ok_or("NO NMOS PORT")?;
    let host_name = remote::host(base);
    let host_name = if host_name.contains(':') { format!("[{host_name}]") } else { host_name.to_string() };
    let body = match flow {
        Some((domain, id)) => json!({"sender_id": null, "master_enable": true, "activation": {"mode": "activate_immediate"},
            "transport_params": [{"mxl_domain_id": domain, "mxl_flow_id": id}]}),
        None => json!({"sender_id": null, "master_enable": false, "activation": {"mode": "activate_immediate"}}),
    };
    remote::call("PATCH", &format!("http://{host_name}:{port}/x-nmos/connection/v1.2/single/receivers/{receiver}/staged"), Some(&body)).map(|_| ())
}
