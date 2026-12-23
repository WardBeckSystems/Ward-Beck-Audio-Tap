// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! X755 ENCODER: the plugin `x-encoder`, route /api/x-encoder. Out to the world over SRT.
//!
//! The far end is mxl-srt-gateway (github.com/LeeO86/mxl-srt-gateway, MIT; its image GPL-2.0+ for x264/x265, run as
//! published): an egress channel reads an MXL flow, encodes H.264/HEVC + audio into MPEG-TS and sends it by SRT.
//! The controls (SPOG encoder: destination, failover, drm, egress_mbps):
//!
//!   DESTINATION      ring: the gateway's egress channels
//!   PRIMARY / SECONDARY  the leg the channel calls: the Tap keeps two SRT addresses for each channel and puts the
//!                    one picked into the channel (its srt.remote_host / remote_port)
//!   AUTO             the Tap moves to SECONDARY when PRIMARY has been down FAILOVER seconds (no move back by itself:
//!                    the operator presses PRIMARY)
//!   DRM              SRT AES-256 with the Tap's passphrase (srt.passphrase, srt.pbkeylen 32), or clear
//!   ON AIR           the channel enabled (its Start / Stop)
//!   EGRESS           the send rate, Mbit/s (a readout)

use crate::cmd;
use crate::http::{first, id_text, list};
use crate::state::{self, lock};
use crate::types::{Dest, EncoderPost, EncoderState, Link};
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
        let s = status();
        vec![wbs_plugin::Device {
            id: "x755".into(),
            label: "X755 ENCODER".into(),
            kind: "encoder".into(),
            on: s.on_air && s.connected,
            endpoints: vec!["/api/x-encoder".into()],
            extra: json!({"dest": s.dests.get(s.dest as usize).map(|d| d.label.clone()), "leg": s.leg, "egress_mbps": s.egress_mbps}),
            ..Default::default()
        }]
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/x-encoder").then(|| Ok(json_reply(&serde_json::to_value(status()).unwrap_or(Value::Null))))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/x-encoder").then(|| {
            Ok(match loads(body).and_then(|v| post(&v)) {
                Ok(s) => json_reply(&serde_json::to_value(s).unwrap_or(Value::Null)),
                Err(e) => json_error(400, &e),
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
fn peer(c: &Value) -> String {
    match (c["srt"]["remote_host"].as_str(), c["srt"]["remote_port"].as_u64()) {
        (Some(h), Some(p)) if !h.is_empty() => format!("{h}:{p}"),
        _ => String::new(),
    }
}

/// Gives the egress channels of a `GET /channels` answer (a channel with no direction is taken as egress).
pub(crate) fn dests(v: &Value) -> Vec<(Dest, Value)> {
    list(v, "channels")
        .iter()
        .filter(|c| c["direction"].as_str().is_none_or(|d| d == "egress"))
        .filter_map(|c| {
            let id = id_text(&c["id"])?;
            Some((Dest { label: c["label"].as_str().filter(|l| !l.is_empty()).unwrap_or(&id).to_string(), peer: peer(c), id }, c.clone()))
        })
        .collect()
}

/// Tells if a channel's settings show SRT encryption on (the passphrase itself is write-only on the gateway).
fn encrypted(c: &Value) -> bool {
    first(c, &["/srt/passphrase_set", "/srt/encrypted", "/srt/encryption", "/encrypted"]).map_or_else(
        || c["srt"]["passphrase"].as_str().is_some_and(|p| !p.is_empty()),
        |v| v.as_bool().unwrap_or_else(|| v.as_str().is_some_and(|s| !s.is_empty() && s != "none" && s != "off")),
    )
}

/// Gives GET /api/x-encoder.
pub fn status() -> EncoderState {
    let r = cmd::gw_channels();
    let list = r.as_ref().map(dests).unwrap_or_default();
    let (url, i, auto, failover_s) = {
        let s = lock();
        (s.gateway.clone(), s.dest.min(list.len().saturating_sub(1)), s.auto, s.failover_s)
    };
    let mut out = EncoderState { link: Link { online: r.is_ok(), error: r.as_ref().err().cloned().unwrap_or_default(), url }, dest: i as u32, auto, failover_s, egress_mbps: -1.0, ..Default::default() };
    if let Some((d, doc)) = list.get(i) {
        let st = cmd::gw_status(&d.id).unwrap_or(Value::Null);
        out.state = first(&st, &["/state", "/channel_state", "/srt/state"]).and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
        // the link itself, not the picture: an egress channel with no source yet answers "waiting" or "no_signal" while
        // its SRT (Secure Reliable Transport) link is up, and AUTO must not leave a good link (XTM.WBSps.ca#204)
        out.connected = st["srt"]["connected"].as_bool().unwrap_or_else(|| up(&out.state));
        out.on_air = doc["enabled"].as_bool().unwrap_or(true);
        out.drm = encrypted(doc);
        if let Some(bps) = first(&st, &["/srt/bitrate_bps", "/bitrate_bps", "/srt_bitrate_bps", "/stats/bitrate_bps", "/srt/stats/bitrate_bps"]).and_then(|v| v.as_f64()) {
            out.egress_mbps = (bps / 1e5).round() / 10.0;
        } else if let Some(mbps) = first(&st, &["/srt/mbps_send_rate", "/mbps", "/egress_mbps"]).and_then(|v| v.as_f64()) {
            out.egress_mbps = (mbps * 10.0).round() / 10.0;
        }
        let route = lock().routes.get(&d.id).cloned().unwrap_or_default();
        out.leg = if !d.peer.is_empty() && d.peer == route.primary {
            "primary".into()
        } else if !d.peer.is_empty() && d.peer == route.secondary {
            "secondary".into()
        } else {
            String::new()
        };
        out.primary = route.primary;
        out.secondary = route.secondary;
    }
    out.dests = list.into_iter().map(|(d, _)| d).collect();
    out
}

/// Gives the driven channel's id, or an error when the gateway has no egress channel.
fn driven() -> Result<String, String> {
    let v = cmd::gw_channels()?;
    let l = dests(&v);
    let i = lock().dest.min(l.len().saturating_sub(1));
    l.get(i).map(|(d, _)| d.id.clone()).ok_or_else(|| "the gateway has no egress channel".into())
}

/// Changes channel `id`'s settings document with `change` and sends it back whole.
fn edit(id: &str, change: impl FnOnce(&mut Value)) -> Result<(), String> {
    let mut doc = cmd::gw_channel(id)?;
    if !doc.is_object() {
        return Err(format!("channel {id}: no settings"));
    }
    change(&mut doc);
    cmd::gw_put(id, &doc).map(|_| ())
}

/// Splits "host:port".
fn host_port(a: &str) -> Result<(String, u16), String> {
    let (h, p) = a.rsplit_once(':').ok_or_else(|| format!("{a}: host:port"))?;
    let p: u16 = p.parse().map_err(|_| format!("{a}: the port is 1 … 65535"))?;
    if h.is_empty() || p == 0 {
        return Err(format!("{a}: host:port"));
    }
    Ok((h.to_string(), p))
}

/// Puts channel `id` on its `leg` ("primary" or "secondary").
fn switch(id: &str, leg: &str) -> Result<(), String> {
    let r = lock().routes.get(id).cloned().unwrap_or_default();
    let addr = if leg == "primary" { r.primary } else { r.secondary };
    if addr.is_empty() {
        return Err(format!("{} has no address (POST {{\"{leg}\": \"host:port\"}})", leg.to_uppercase()));
    }
    let (h, p) = host_port(&addr)?;
    edit(id, |d| {
        if !d["srt"].is_object() {
            d["srt"] = json!({});
        }
        d["srt"]["remote_host"] = json!(h);
        d["srt"]["remote_port"] = json!(p);
    })?;
    wbs_log::info("x-encoder", &format!("{id}: {} {addr}", leg.to_uppercase()));
    Ok(())
}

/// Applies POST /api/x-encoder. The whole body is checked before anything changes.
pub fn post(v: &Value) -> Result<EncoderState, String> {
    let b: EncoderPost = serde_json::from_value(v.clone()).map_err(|e| format!("body: {e}"))?;
    if let Some(l) = &b.leg {
        if l != "primary" && l != "secondary" {
            return Err("leg: primary or secondary".into());
        }
    }
    for a in [&b.primary, &b.secondary].into_iter().flatten() {
        if !a.is_empty() {
            host_port(a)?;
        }
    }
    if let Some(p) = &b.passphrase {
        if !(10..=79).contains(&p.chars().count()) {
            return Err("passphrase: 10 … 79 characters (SRT)".into());
        }
    }
    if let Some(u) = &b.url {
        if !u.starts_with("http") {
            return Err("url: http://host:port".into());
        }
    }
    {
        let mut s = lock();
        if let Some(u) = &b.url {
            s.gateway = u.trim_end_matches('/').into();
        }
        if let Some(d) = b.dest {
            s.dest = d as usize;
            s.down_since = None;
        }
        if let Some(a) = b.auto {
            s.auto = a;
            s.down_since = None;
        }
        if let Some(f) = b.failover_s {
            s.failover_s = f.clamp(1.0, 30.0);
        }
        if let Some(p) = &b.passphrase {
            s.passphrase = p.clone();
        }
    }
    state::stale();
    if b.primary.is_some() || b.secondary.is_some() || b.leg.is_some() || b.drm.is_some() || b.on_air.is_some() {
        let id = driven()?;
        {
            let mut s = lock();
            let r = s.routes.entry(id.clone()).or_default();
            if let Some(a) = &b.primary {
                r.primary = a.clone();
            }
            if let Some(a) = &b.secondary {
                r.secondary = a.clone();
            }
        }
        if let Some(l) = &b.leg {
            switch(&id, l)?;
        }
        if let Some(on) = b.drm {
            let pass = lock().passphrase.clone();
            if on && pass.is_empty() {
                return Err("DRM needs a passphrase: POST {\"passphrase\": …} or WBS_SRT_PASSPHRASE".into());
            }
            edit(&id, |d| {
                if !d["srt"].is_object() {
                    d["srt"] = json!({});
                }
                d["srt"]["passphrase"] = json!(if on { pass.as_str() } else { "" });
                d["srt"]["pbkeylen"] = json!(if on { 32 } else { 0 });
            })?;
            wbs_log::info("x-encoder", &format!("{id}: DRM {}", if on { "AES-256" } else { "CLEAR" }));
        }
        if let Some(on) = b.on_air {
            edit(&id, |d| d["enabled"] = json!(on))?;
            wbs_log::info("x-encoder", &format!("{id}: {}", if on { "ON AIR" } else { "OFF" }));
        }
    }
    state::save();
    Ok(status())
}

/// One look of AUTO at `now`: PRIMARY down for FAILOVER seconds → SECONDARY. Gives true when it moved.
pub fn tick(now: Instant) -> bool {
    let s = status();
    let mut g = lock();
    if !g.auto || s.leg != "primary" || s.secondary.is_empty() || !s.on_air || s.connected {
        g.down_since = None;
        return false;
    }
    let since = *g.down_since.get_or_insert(now);
    if now.duration_since(since).as_secs_f64() < g.failover_s {
        return false;
    }
    g.down_since = None;
    drop(g);
    match driven().and_then(|id| switch(&id, "secondary")) {
        Ok(()) => {
            wbs_log::info("x-encoder", "AUTO: PRIMARY down, on SECONDARY");
            true
        }
        Err(e) => {
            wbs_log::info("x-encoder", &format!("AUTO: {e}"));
            false
        }
    }
}

/// Gives the parameters of the X755.
pub fn params() -> Vec<wbs_plugin::params::Param> {
    use wbs_plugin::params::Param;
    let m = "x-encoder";
    let r = "/api/x-encoder";
    vec![
        Param::boolean(m, "x-encoder/online", "X755 ENCODER · LINK").read(r, "/link/online"),
        Param::number(m, "x-encoder/dest", "X755 ENCODER · DESTINATION", 0.0, 99.0, "", 1.0).read(r, "/dest").write(r, r#"{"dest": $v}"#),
        Param::options(m, "x-encoder/leg", "X755 ENCODER · PRIMARY / SECONDARY", &["primary", "secondary"]).read(r, "/leg").write(r, r#"{"leg": $v}"#).on_air(),
        Param::boolean(m, "x-encoder/auto", "X755 ENCODER · AUTO FAILOVER").read(r, "/auto").write(r, r#"{"auto": $v}"#),
        Param::number(m, "x-encoder/failover", "X755 ENCODER · FAILOVER", 1.0, 30.0, "s", 1.0).read(r, "/failover_s").write(r, r#"{"failover_s": $v}"#),
        Param::boolean(m, "x-encoder/drm", "X755 ENCODER · DRM").read(r, "/drm").write(r, r#"{"drm": $v}"#).on_air(),
        Param::boolean(m, "x-encoder/on_air", "X755 ENCODER · ON AIR").read(r, "/on_air").write(r, r#"{"on_air": $v}"#).on_air(),
        Param::boolean(m, "x-encoder/connected", "X755 ENCODER · CONNECTED").read(r, "/connected"),
        Param::number(m, "x-encoder/egress", "X755 ENCODER · EGRESS", -1.0, 10000.0, "Mbps", 0.1).read(r, "/egress_mbps"),
    ]
}
