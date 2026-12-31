// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! X756 MONITOR OUT: the plugin `x-monitor-out`, route /api/x-monitor-out.
//!
//! The far end is mxl-webrtc-monitor (github.com/LeeO86/mxl-webrtc-monitor, MIT): each of its channels is a pair of
//! NMOS (Networked Media Open Specifications) receivers (video, audio) with the MXL (Media eXchange Layer) transport (BCP-007-03); a controller routes a flow to them with IS-05.
//! It has no source picker of its own, so this module is one:
//!
//!   CHANNEL  ring 1 … 4: the channel the SOURCE ring routes to
//!   SOURCE   ring: the MXL flows on this machine (the Tap's scan of every domain); a video flow goes to the
//!            channel's video receiver, an audio flow to its audio receiver (IS-05 PATCH …/staged, activate at once)
//!   lamps    VIDEO and AUDIO: green while media arrives (the leg's state "running")
//!
//! Control only: the monitor shows the picture in its own page; this face shows none.

use crate::commands;
use crate::http::{first, id_text, list};
use crate::state::{self, lock};
use crate::types::{Link, MonitorChannel, MonitorLeg, MonitorPost, MonitorState, Source};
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
        let state = status();
        vec![wbs_plugin::Device {
            id: "x756".into(),
            label: "X756 MONITOR OUT".into(),
            kind: "monitor-router".into(),
            on: state.channels.iter().any(|channel| channel.video.live || channel.audio.live),
            reads: state.channels.iter().flat_map(|channel| [channel.video.flow.clone(), channel.audio.flow.clone()]).filter(|flow| !flow.is_empty()).collect(),
            endpoints: vec!["/api/x-monitor-out".into()],
            ..Default::default()
        }]
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/x-monitor-out").then(|| Ok(json_reply(&serde_json::to_value(status()).unwrap_or(Value::Null))))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/x-monitor-out").then(|| {
            Ok(match loads(body).and_then(|value| post(&value)) {
                Ok(state) => json_reply(&serde_json::to_value(state).unwrap_or(Value::Null)),
                Err(error) => json_error(400, &error),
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
        .flat_map(|map| map.values())
        .flat_map(|domain| domain["flows"].as_array().cloned().unwrap_or_default())
        .filter_map(|entry| {
            let flow = first(&entry, &["/id", "/flow_id"]).and_then(id_text)?;
            let format_name = entry["format"].as_str().unwrap_or("");
            let kind = ["video", "audio", "data"].into_iter().find(|kind_name| format_name.ends_with(kind_name))?;
            Some(Source { label: entry["label"].as_str().filter(|label| !label.is_empty()).unwrap_or(&flow).to_string(), domain: id_text(&entry["domain_id"]).unwrap_or_default(), kind: kind.into(), flow })
        })
        .filter(|source| source.kind != "data")
        .collect();
    out.sort_by(|left, right| (left.kind != "video", &left.label).cmp(&(right.kind != "video", &right.label)));
    out.dedup_by(|left, right| left.flow == right.flow);
    out
}

/// Gives one leg of a monitor channel. Its receiver is the one of that kind at the channel's place in the monitor's
/// receiver list (mxl-webrtc-monitor src/nmos/node.cpp `summary`: each channel adds its video, then its audio).
fn leg(channel: &Value, kind: &str, place: usize, receivers: &[Value]) -> MonitorLeg {
    let route = &channel[kind];
    let receiver = receivers.iter().filter(|receiver| receiver["kind"] == kind).nth(place).and_then(|receiver| id_text(&receiver["id"]));
    let state = route["state"].as_str().unwrap_or("").to_string();
    MonitorLeg {
        receiver: receiver.unwrap_or_default(),
        live: state == "running",
        state,
        flow: id_text(&route["mxl_flow_id"]).unwrap_or_default(),
    }
}

/// Gives GET /api/x-monitor-out.
pub fn status() -> MonitorState {
    let answer = commands::monitor_channels();
    let node_answer = commands::monitor_receivers().unwrap_or(Value::Null);
    let receivers = list(&node_answer, "receivers").to_vec();
    let document = answer.as_ref().ok().cloned().unwrap_or(Value::Null);
    let channels = list(&document, "channels")
        .iter()
        .enumerate()
        .map(|(place, channel)| MonitorChannel {
            number: channel["index"].as_u64().map_or(place as u32 + 1, |number| number as u32),
            label: channel["video_label"].as_str().map_or_else(|| format!("CH {}", place + 1), String::from),
            video: leg(channel, "video", place, &receivers),
            audio: leg(channel, "audio", place, &receivers),
        })
        .collect();
    let state = lock();
    MonitorState { link: Link { online: answer.is_ok(), error: answer.as_ref().err().cloned().unwrap_or_default(), url: state.monitor.clone() }, channel: state.monitor_channel as u32 + 1, channels, sources: sources(&scan()) }
}

/// Applies POST /api/x-monitor-out: the addresses, the CHANNEL ring, a SOURCE (routed at once).
pub fn post(value: &Value) -> Result<MonitorState, String> {
    let body: MonitorPost = serde_json::from_value(value.clone()).map_err(|error| format!("body: {error}"))?;
    if let Some(channel) = body.channel {
        if !(1..=4).contains(&channel) {
            return Err("channel: 1 … 4".into());
        }
    }
    for address in [&body.url, &body.nmos].into_iter().flatten() {
        if !address.starts_with("http") {
            return Err("url: http://host:port".into());
        }
    }
    let source = match body.source.as_deref() {
        Some("") => {
            let leg_name = body.leg.as_deref().ok_or("source \"\" takes a leg: video or audio")?;
            if leg_name != "video" && leg_name != "audio" {
                return Err("leg: video or audio".into());
            }
            Some(None)
        }
        Some(flow_id) => Some(Some(sources(&scan()).into_iter().find(|source| source.flow == flow_id).ok_or_else(|| format!("{flow_id}: not an MXL video or audio flow on this machine"))?)),
        None => None,
    };
    {
        let mut state = lock();
        if let Some(address) = &body.url {
            state.monitor = address.trim_end_matches('/').into();
        }
        if let Some(address) = &body.nmos {
            state.monitor_nmos = address.trim_end_matches('/').into();
        }
        if let Some(channel) = body.channel {
            state.monitor_channel = channel as usize - 1;
        }
    }
    state::stale();
    if let Some(source) = source {
        let current = status();
        let place = lock().monitor_channel;
        let channel = current.channels.get(place).ok_or_else(|| format!("the monitor has no channel {}", place + 1))?;
        let kind = source.as_ref().map_or_else(|| body.leg.clone().unwrap_or_default(), |source| source.kind.clone());
        let receiver_id = if kind == "video" { &channel.video.receiver } else { &channel.audio.receiver };
        if receiver_id.is_empty() {
            return Err(format!("channel {}: no {kind} receiver found", place + 1));
        }
        commands::monitor_route(receiver_id, source.as_ref().map(|source| (source.domain.as_str(), source.flow.as_str())))?;
        wbs_log::information("x-monitor-out", &format!("CH {} {kind}: {}", place + 1, source.as_ref().map_or("OFF", |source| source.label.as_str())));
    }
    state::save();
    Ok(status())
}

/// Gives the parameters of the X756: the CHANNEL ring, each channel's video / audio flow (text: a flow id), the lamps.
pub fn params() -> Vec<wbs_plugin::params::Parameter> {
    use wbs_plugin::params::Parameter;
    let module = "x-monitor-out";
    let route = "/api/x-monitor-out";
    let mut parameters = vec![
        Parameter::boolean(module, "x-monitor-out/online", "X756 MONITOR OUT · LINK").read(route, "/link/online"),
        Parameter::number(module, "x-monitor-out/channel", "X756 MONITOR OUT · CHANNEL", 1.0, 4.0, "", 1.0).read(route, "/channel").write(route, r#"{"channel": $v}"#),
    ];
    for number in 1..=4 {
        for kind in ["video", "audio"] {
            parameters.push(
                Parameter::text(module, format!("x-monitor-out/{number}/{kind}"), format!("X756 MONITOR OUT · CH {number} {}", kind.to_uppercase()))
                    .read(route, format!("/channels/{}/{kind}/flow", number - 1))
                    .write(route, format!(r#"{{"channel": {number}, "source": $v, "leg": "{kind}"}}"#)),
            );
            parameters.push(Parameter::boolean(module, format!("x-monitor-out/{number}/{kind}_live"), format!("X756 MONITOR OUT · CH {number} {} LIVE", kind.to_uppercase())).read(route, format!("/channels/{}/{kind}/live", number - 1)));
        }
    }
    parameters
}
