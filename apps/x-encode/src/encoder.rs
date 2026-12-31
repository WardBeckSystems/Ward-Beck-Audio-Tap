// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! X755 ENCODER: the plugin `x-encoder`, route /api/x-encoder. Out to the world over SRT.
//!
//! The far end is mxl-srt-gateway (github.com/LeeO86/mxl-srt-gateway, MIT; its image GPL-2.0+ for x264/x265, run as
//! published): an egress channel reads an MXL (Media eXchange Layer) flow, encodes H.264/HEVC + audio into MPEG-TS and sends it by SRT.
//! The controls (SPOG (Like.audio SPOG) encoder: destination, failover, drm, egress_mbps):
//!
//!   DESTINATION      ring: the gateway's egress channels
//!   PRIMARY / SECONDARY  the leg the channel calls: the Tap keeps two SRT addresses for each channel and puts the
//!                    one picked into the channel (its srt.remote_host / remote_port)
//!   AUTO             the Tap moves to SECONDARY when PRIMARY has been down FAILOVER seconds (no move back by itself:
//!                    the operator presses PRIMARY)
//!   DRM (Digital Rights Management)              SRT AES-256 with the Tap's passphrase (srt.passphrase, srt.pbkeylen 32), or clear
//!   ON AIR           the channel enabled (its Start / Stop)
//!   EGRESS           the send rate, Mbit/s (a readout)

use crate::commands;
use crate::http::{first, id_text, list};
use crate::state::{self, lock};
use crate::types::{Destination, EncoderPost, EncoderState, Link};
use serde_json::{json, Value};
use std::time::Instant;
use wbs_plugin::reply::{json_error, loads};
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The plugin of the X755.
struct EncoderPlugin;

impl Plugin for EncoderPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "x-encoder"
    }
    fn start(&self) {
        // AUTO failover: one look a second, only while AUTO is on.
        wbs_plugin::spawn_named("x-encoder-auto", || loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
            if lock().auto {
                tick(Instant::now());
            }
        });
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        let state = status();
        vec![wbs_plugin::Device {
            id: "x755".into(),
            label: "X755 ENCODER".into(),
            kind: "encoder".into(),
            on: state.on_air && state.connected,
            endpoints: vec!["/api/x-encoder".into()],
            extra: json!({"dest": state.destinations.get(state.destination as usize).map(|destination| destination.label.clone()), "leg": state.leg, "egress_mbps": state.egress_megabits_per_second}),
            ..Default::default()
        }]
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/x-encoder").then(|| Ok(json_reply(&serde_json::to_value(status()).unwrap_or(Value::Null))))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/x-encoder").then(|| {
            Ok(match loads(body).and_then(|value| post(&value)) {
                Ok(state) => json_reply(&serde_json::to_value(state).unwrap_or(Value::Null)),
                Err(error) => json_error(400, &error),
            })
        })
    }
}

/// Registers the plugin and its parameters.
pub fn plug() {
    wbs_plugin::register(&EncoderPlugin);
    wbs_plugin::params::declare(params());
}

/// A state of the gateway that means the SRT link is up.
fn up(state: &str) -> bool {
    matches!(state, "connected" | "streaming" | "running" | "sending")
}

/// Gives "host:port" of a channel's srt settings ("" for a listener or none).
fn peer(channel: &Value) -> String {
    match (channel["srt"]["remote_host"].as_str(), channel["srt"]["remote_port"].as_u64()) {
        (Some(host), Some(port)) if !host.is_empty() => format!("{host}:{port}"),
        _ => String::new(),
    }
}

/// Gives the egress channels of a `GET /channels` answer (a channel with no direction is taken as egress).
pub(crate) fn destinations(answer: &Value) -> Vec<(Destination, Value)> {
    list(answer, "channels")
        .iter()
        .filter(|channel| channel["direction"].as_str().is_none_or(|direction| direction == "egress"))
        .filter_map(|channel| {
            let id = id_text(&channel["id"])?;
            Some((Destination { label: channel["label"].as_str().filter(|label| !label.is_empty()).unwrap_or(&id).to_string(), peer: peer(channel), id }, channel.clone()))
        })
        .collect()
}

/// Tells if a channel's settings show SRT encryption on (the passphrase itself is write-only on the gateway).
fn encrypted(channel: &Value) -> bool {
    first(channel, &["/srt/passphrase_set", "/srt/encrypted", "/srt/encryption", "/encrypted"]).map_or_else(
        || channel["srt"]["passphrase"].as_str().is_some_and(|passphrase| !passphrase.is_empty()),
        |value| value.as_bool().unwrap_or_else(|| value.as_str().is_some_and(|text| !text.is_empty() && text != "none" && text != "off")),
    )
}

/// Gives GET /api/x-encoder.
pub fn status() -> EncoderState {
    let answer = commands::gateway_channels();
    let list = answer.as_ref().map(destinations).unwrap_or_default();
    let (url, index, auto, failover_seconds) = {
        let state = lock();
        (state.gateway.clone(), state.destination.min(list.len().saturating_sub(1)), state.auto, state.failover_seconds)
    };
    let mut out = EncoderState { link: Link { online: answer.is_ok(), error: answer.as_ref().err().cloned().unwrap_or_default(), url }, destination: index as u32, auto, failover_seconds, egress_megabits_per_second: -1.0, ..Default::default() };
    if let Some((destination, document)) = list.get(index) {
        let status_document = commands::gateway_status(&destination.id).unwrap_or(Value::Null);
        out.state = first(&status_document, &["/state", "/channel_state", "/srt/state"]).and_then(|value| value.as_str()).unwrap_or("").to_lowercase();
        // the link itself, not the picture: an egress channel with no source yet answers "waiting" or "no_signal" while
        // its SRT (Secure Reliable Transport) link is up, and AUTO must not leave a good link (XTM.WBSps.ca#204)
        out.connected = status_document["srt"]["connected"].as_bool().unwrap_or_else(|| up(&out.state));
        out.on_air = document["enabled"].as_bool().unwrap_or(true);
        out.drm = encrypted(document);
        if let Some(bits_per_second) = first(&status_document, &["/srt/bitrate_bps", "/bitrate_bps", "/srt_bitrate_bps", "/stats/bitrate_bps", "/srt/stats/bitrate_bps"]).and_then(|value| value.as_f64()) {
            out.egress_megabits_per_second = (bits_per_second / 1e5).round() / 10.0;
        } else if let Some(megabits_per_second) = first(&status_document, &["/srt/mbps_send_rate", "/mbps", "/egress_mbps"]).and_then(|value| value.as_f64()) {
            out.egress_megabits_per_second = (megabits_per_second * 10.0).round() / 10.0;
        }
        let route = lock().routes.get(&destination.id).cloned().unwrap_or_default();
        out.leg = if !destination.peer.is_empty() && destination.peer == route.primary {
            "primary".into()
        } else if !destination.peer.is_empty() && destination.peer == route.secondary {
            "secondary".into()
        } else {
            String::new()
        };
        out.primary = route.primary;
        out.secondary = route.secondary;
    }
    out.destinations = list.into_iter().map(|(destination, _)| destination).collect();
    out
}

/// Gives the driven channel's id, or an error when the gateway has no egress channel.
fn driven() -> Result<String, String> {
    let answer = commands::gateway_channels()?;
    let found = destinations(&answer);
    let index = lock().destination.min(found.len().saturating_sub(1));
    found.get(index).map(|(destination, _)| destination.id.clone()).ok_or_else(|| "the gateway has no egress channel".into())
}

/// Changes channel `id`'s settings document with `change` and sends it back whole.
fn edit(id: &str, change: impl FnOnce(&mut Value)) -> Result<(), String> {
    let mut document = commands::gateway_channel(id)?;
    if !document.is_object() {
        return Err(format!("channel {id}: no settings"));
    }
    change(&mut document);
    commands::gateway_put(id, &document).map(|_| ())
}

/// Splits "host:port".
fn host_port(address: &str) -> Result<(String, u16), String> {
    let (host, port) = address.rsplit_once(':').ok_or_else(|| format!("{address}: host:port"))?;
    let port: u16 = port.parse().map_err(|_| format!("{address}: the port is 1 … 65535"))?;
    if host.is_empty() || port == 0 {
        return Err(format!("{address}: host:port"));
    }
    Ok((host.to_string(), port))
}

/// Puts channel `id` on its `leg` ("primary" or "secondary").
fn switch(id: &str, leg: &str) -> Result<(), String> {
    let route = lock().routes.get(id).cloned().unwrap_or_default();
    let address = if leg == "primary" { route.primary } else { route.secondary };
    if address.is_empty() {
        return Err(format!("{} has no address (POST {{\"{leg}\": \"host:port\"}})", leg.to_uppercase()));
    }
    let (host, port) = host_port(&address)?;
    edit(id, |document| {
        if !document["srt"].is_object() {
            document["srt"] = json!({});
        }
        document["srt"]["remote_host"] = json!(host);
        document["srt"]["remote_port"] = json!(port);
    })?;
    wbs_log::information("x-encoder", &format!("{id}: {} {address}", leg.to_uppercase()));
    Ok(())
}

/// Applies POST /api/x-encoder. The whole body is checked before anything changes.
pub fn post(value: &Value) -> Result<EncoderState, String> {
    let body: EncoderPost = serde_json::from_value(value.clone()).map_err(|error| format!("body: {error}"))?;
    if let Some(leg_name) = &body.leg {
        if leg_name != "primary" && leg_name != "secondary" {
            return Err("leg: primary or secondary".into());
        }
    }
    for address in [&body.primary, &body.secondary].into_iter().flatten() {
        if !address.is_empty() {
            host_port(address)?;
        }
    }
    if let Some(passphrase) = &body.passphrase {
        if !(10..=79).contains(&passphrase.chars().count()) {
            return Err("passphrase: 10 … 79 characters (SRT)".into());
        }
    }
    if let Some(address) = &body.url {
        if !address.starts_with("http") {
            return Err("url: http://host:port".into());
        }
    }
    {
        let mut state = lock();
        if let Some(address) = &body.url {
            state.gateway = address.trim_end_matches('/').into();
        }
        if let Some(place) = body.destination {
            state.destination = place as usize;
            state.down_since = None;
        }
        if let Some(enabled) = body.auto {
            state.auto = enabled;
            state.down_since = None;
        }
        if let Some(seconds) = body.failover_seconds {
            state.failover_seconds = seconds.clamp(1.0, 30.0);
        }
        if let Some(passphrase) = &body.passphrase {
            state.passphrase = passphrase.clone();
        }
    }
    state::stale();
    if body.primary.is_some() || body.secondary.is_some() || body.leg.is_some() || body.drm.is_some() || body.on_air.is_some() {
        let id = driven()?;
        {
            let mut state = lock();
            let route = state.routes.entry(id.clone()).or_default();
            if let Some(address) = &body.primary {
                route.primary = address.clone();
            }
            if let Some(address) = &body.secondary {
                route.secondary = address.clone();
            }
        }
        if let Some(leg_name) = &body.leg {
            switch(&id, leg_name)?;
        }
        if let Some(on) = body.drm {
            let pass = lock().passphrase.clone();
            if on && pass.is_empty() {
                return Err("DRM needs a passphrase: POST {\"passphrase\": …} or WBS_SRT_PASSPHRASE".into());
            }
            edit(&id, |document| {
                if !document["srt"].is_object() {
                    document["srt"] = json!({});
                }
                document["srt"]["passphrase"] = json!(if on { pass.as_str() } else { "" });
                document["srt"]["pbkeylen"] = json!(if on { 32 } else { 0 });
            })?;
            wbs_log::information("x-encoder", &format!("{id}: DRM {}", if on { "AES-256" } else { "CLEAR" }));
        }
        if let Some(on) = body.on_air {
            edit(&id, |document| document["enabled"] = json!(on))?;
            wbs_log::information("x-encoder", &format!("{id}: {}", if on { "ON AIR" } else { "OFF" }));
        }
    }
    state::save();
    Ok(status())
}

/// One look of AUTO at `now`: PRIMARY down for FAILOVER seconds → SECONDARY. Gives true when it moved.
pub fn tick(now: Instant) -> bool {
    let encoder = status();
    let mut state = lock();
    if !state.auto || encoder.leg != "primary" || encoder.secondary.is_empty() || !encoder.on_air || encoder.connected {
        state.down_since = None;
        return false;
    }
    let since = *state.down_since.get_or_insert(now);
    if now.duration_since(since).as_secs_f64() < state.failover_seconds {
        return false;
    }
    state.down_since = None;
    drop(state);
    match driven().and_then(|id| switch(&id, "secondary")) {
        Ok(()) => {
            wbs_log::information("x-encoder", "AUTO: PRIMARY down, on SECONDARY");
            true
        }
        Err(error) => {
            wbs_log::information("x-encoder", &format!("AUTO: {error}"));
            false
        }
    }
}

/// Gives the parameters of the X755.
pub fn params() -> Vec<wbs_plugin::params::Parameter> {
    use wbs_plugin::params::Parameter;
    let module = "x-encoder";
    let route = "/api/x-encoder";
    vec![
        Parameter::boolean(module, "x-encoder/online", "X755 ENCODER · LINK").read(route, "/link/online"),
        Parameter::number(module, "x-encoder/dest", "X755 ENCODER · DESTINATION", 0.0, 99.0, "", 1.0).read(route, "/dest").write(route, r#"{"dest": $v}"#),
        Parameter::options(module, "x-encoder/leg", "X755 ENCODER · PRIMARY / SECONDARY", &["primary", "secondary"]).read(route, "/leg").write(route, r#"{"leg": $v}"#).on_air(),
        Parameter::boolean(module, "x-encoder/auto", "X755 ENCODER · AUTO FAILOVER").read(route, "/auto").write(route, r#"{"auto": $v}"#),
        Parameter::number(module, "x-encoder/failover", "X755 ENCODER · FAILOVER", 1.0, 30.0, "s", 1.0).read(route, "/failover_s").write(route, r#"{"failover_s": $v}"#),
        Parameter::boolean(module, "x-encoder/drm", "X755 ENCODER · DRM").read(route, "/drm").write(route, r#"{"drm": $v}"#).on_air(),
        Parameter::boolean(module, "x-encoder/on_air", "X755 ENCODER · ON AIR").read(route, "/on_air").write(route, r#"{"on_air": $v}"#).on_air(),
        Parameter::boolean(module, "x-encoder/connected", "X755 ENCODER · CONNECTED").read(route, "/connected"),
        Parameter::number(module, "x-encoder/egress", "X755 ENCODER · EGRESS", -1.0, 10000.0, "Mbps", 0.1).read(route, "/egress_mbps"),
    ]
}
