// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! X756 MONITOR OUT: the plugin `x-monitor-out`, route /api/x-monitor-out.
//!
//! The far end is mxl-webrtc-monitor (github.com/LeeO86/mxl-webrtc-monitor, MIT): each of its channels is a pair of
//! NMOS receivers (video, audio) with the MXL transport (BCP-007-03); a controller routes a flow to them with IS-05.
//! It has no source picker of its own, so this module is one:
//!
//!   CHANNEL  ring 1 … 4: the channel the SOURCE ring routes to
//!   SOURCE   ring: the MXL flows on this machine (the Tap's scan of every domain); a video flow goes to the
//!            channel's video receiver, an audio flow to its audio receiver (IS-05 PATCH …/staged, activate at once)
//!   lamps    VIDEO and AUDIO: green while media arrives (the leg's state "running")
//!
//! Control only: the monitor shows the picture in its own page; this face shows none.

use crate::cmd;
use crate::http::{first, id_text, list};
use crate::state::{self, lock};
use crate::types::{Link, MonChan, MonLeg, MonitorPost, MonitorState, Source};
use serde_json::Value;
use wbs_plugin::reply::{json_error, loads};
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The plugin of the X756.
struct MonitorPlugin;

impl Plugin for MonitorPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "x-monitor-out"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        let s = status();
        vec![wbs_plugin::Device {
            id: "x756".into(),
            label: "X756 MONITOR OUT".into(),
            kind: "monitor-router".into(),
            on: s.channels.iter().any(|c| c.video.live || c.audio.live),
            reads: s.channels.iter().flat_map(|c| [c.video.flow.clone(), c.audio.flow.clone()]).filter(|f| !f.is_empty()).collect(),
            endpoints: vec!["/api/x-monitor-out".into()],
            ..Default::default()
        }]
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/x-monitor-out").then(|| Ok(json_reply(&serde_json::to_value(status()).unwrap_or(Value::Null))))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/x-monitor-out").then(|| {
            Ok(match loads(body).and_then(|v| post(&v)) {
                Ok(s) => json_reply(&serde_json::to_value(s).unwrap_or(Value::Null)),
                Err(e) => json_error(400, &e),
            })
        })
    }
}

/// Registers the plugin and its parameters.
pub fn plug() {
    wbs_plugin::register(&MonitorPlugin);
    wbs_plugin::params::declare(params());
}

/// The MXL flows of every domain, as the Tap's MXL engine scans them ({domain: {flows: […]}}).
#[cfg(not(test))]
fn scan() -> Value {
    wbs_plugin::services::mxl().scan_all_domains()
}
#[cfg(test)]
pub static TEST_SCAN: std::sync::Mutex<Option<Value>> = std::sync::Mutex::new(None);
#[cfg(test)]
fn scan() -> Value {
    TEST_SCAN.lock().unwrap().clone().unwrap_or(Value::Null)
}

/// Gives the SOURCE ring: the video and audio flows of a scan, video first, each by label.
pub(crate) fn sources(scan: &Value) -> Vec<Source> {
    let mut out: Vec<Source> = scan
        .as_object()
        .into_iter()
        .flat_map(|m| m.values())
        .flat_map(|d| d["flows"].as_array().cloned().unwrap_or_default())
        .filter_map(|f| {
            let flow = first(&f, &["/id", "/flow_id"]).and_then(id_text)?;
            let fmt = f["format"].as_str().unwrap_or("");
            let kind = ["video", "audio", "data"].into_iter().find(|k| fmt.ends_with(k))?;
            Some(Source { label: f["label"].as_str().filter(|l| !l.is_empty()).unwrap_or(&flow).to_string(), domain: id_text(&f["domain_id"]).unwrap_or_default(), kind: kind.into(), flow })
        })
        .filter(|s| s.kind != "data")
        .collect();
    out.sort_by(|a, b| (a.kind != "video", &a.label).cmp(&(b.kind != "video", &b.label)));
    out.dedup_by(|a, b| a.flow == b.flow);
    out
}

/// Gives one leg of a monitor channel; its receiver from the channel, else the node's `n`-th receiver of that kind.
fn leg(c: &Value, kind: &str, n: usize, receivers: &[Value]) -> MonLeg {
    let l = first(c, &[&format!("/{kind}"), &format!("/legs/{kind}"), &format!("/receivers/{kind}"), &format!("/is05/{kind}")]).cloned().unwrap_or(Value::Null);
    let receiver = first(&l, &["/receiver_id", "/receiver/id", "/id"]).and_then(id_text).or_else(|| {
        let mut of: Vec<&Value> = receivers.iter().filter(|r| r["format"].as_str().is_some_and(|f| f.ends_with(kind))).collect();
        of.sort_by_key(|r| r["label"].as_str().unwrap_or("").to_string());
        of.get(n).and_then(|r| id_text(&r["id"]))
    });
    let state = first(&l, &["/state", "/status"]).and_then(|v| v.as_str()).unwrap_or("").to_lowercase();
    MonLeg {
        receiver: receiver.unwrap_or_default(),
        live: state == "running",
        state,
        flow: first(&l, &["/flow", "/flow_id", "/mxl_flow_id"]).and_then(id_text).unwrap_or_default(),
    }
}

/// Gives GET /api/x-monitor-out.
pub fn status() -> MonitorState {
    let r = cmd::mon_channels();
    let rx = cmd::mon_receivers().unwrap_or(Value::Null);
    let receivers = list(&rx, "receivers").to_vec();
    let st = r.as_ref().ok().cloned().unwrap_or(Value::Null);
    let channels = list(&st, "channels")
        .iter()
        .enumerate()
        .map(|(i, c)| MonChan {
            n: first(c, &["/n", "/channel", "/index"]).and_then(|v| v.as_u64()).map_or(i as u32 + 1, |n| n as u32),
            label: c["label"].as_str().map_or_else(|| format!("CH {}", i + 1), String::from),
            video: leg(c, "video", i, &receivers),
            audio: leg(c, "audio", i, &receivers),
        })
        .collect();
    let s = lock();
    MonitorState { link: Link { online: r.is_ok(), error: r.as_ref().err().cloned().unwrap_or_default(), url: s.monitor.clone() }, channel: s.mon_channel as u32 + 1, channels, sources: sources(&scan()) }
}

/// Applies POST /api/x-monitor-out: the addresses, the CHANNEL ring, a SOURCE (routed at once).
pub fn post(v: &Value) -> Result<MonitorState, String> {
    let b: MonitorPost = serde_json::from_value(v.clone()).map_err(|e| format!("body: {e}"))?;
    if let Some(c) = b.channel {
        if !(1..=4).contains(&c) {
            return Err("channel: 1 … 4".into());
        }
    }
    for u in [&b.url, &b.nmos].into_iter().flatten() {
        if !u.starts_with("http") {
            return Err("url: http://host:port".into());
        }
    }
    let src = match b.source.as_deref() {
        Some("") => {
            let l = b.leg.as_deref().ok_or("source \"\" takes a leg: video or audio")?;
            if l != "video" && l != "audio" {
                return Err("leg: video or audio".into());
            }
            Some(None)
        }
        Some(f) => Some(Some(sources(&scan()).into_iter().find(|s| s.flow == f).ok_or_else(|| format!("{f}: not an MXL video or audio flow on this machine"))?)),
        None => None,
    };
    {
        let mut s = lock();
        if let Some(u) = &b.url {
            s.monitor = u.trim_end_matches('/').into();
        }
        if let Some(u) = &b.nmos {
            s.monitor_nmos = u.trim_end_matches('/').into();
        }
        if let Some(c) = b.channel {
            s.mon_channel = c as usize - 1;
        }
    }
    state::stale();
    if let Some(src) = src {
        let st = status();
        let n = lock().mon_channel;
        let ch = st.channels.get(n).ok_or_else(|| format!("the monitor has no channel {}", n + 1))?;
        let kind = src.as_ref().map_or_else(|| b.leg.clone().unwrap_or_default(), |s| s.kind.clone());
        let rid = if kind == "video" { &ch.video.receiver } else { &ch.audio.receiver };
        if rid.is_empty() {
            return Err(format!("channel {}: no {kind} receiver found", n + 1));
        }
        cmd::mon_route(rid, src.as_ref().map(|s| (s.domain.as_str(), s.flow.as_str())))?;
        wbs_log::info("x-monitor-out", &format!("CH {} {kind}: {}", n + 1, src.as_ref().map_or("OFF", |s| s.label.as_str())));
    }
    state::save();
    Ok(status())
}

/// Gives the parameters of the X756: the CHANNEL ring, each channel's video / audio flow (text: a flow id), the lamps.
pub fn params() -> Vec<wbs_plugin::params::Param> {
    use wbs_plugin::params::Param;
    let m = "x-monitor-out";
    let r = "/api/x-monitor-out";
    let mut v = vec![
        Param::boolean(m, "x-monitor-out/online", "X756 MONITOR OUT · LINK").read(r, "/link/online"),
        Param::number(m, "x-monitor-out/channel", "X756 MONITOR OUT · CHANNEL", 1.0, 4.0, "", 1.0).read(r, "/channel").write(r, r#"{"channel": $v}"#),
    ];
    for n in 1..=4 {
        for kind in ["video", "audio"] {
            v.push(
                Param::text(m, format!("x-monitor-out/{n}/{kind}"), format!("X756 MONITOR OUT · CH {n} {}", kind.to_uppercase()))
                    .read(r, format!("/channels/{}/{kind}/flow", n - 1))
                    .write(r, format!(r#"{{"channel": {n}, "source": $v, "leg": "{kind}"}}"#)),
            );
            v.push(Param::boolean(m, format!("x-monitor-out/{n}/{kind}_live"), format!("X756 MONITOR OUT · CH {n} {} LIVE", kind.to_uppercase())).read(r, format!("/channels/{}/{kind}/live", n - 1)));
        }
    }
    v
}
