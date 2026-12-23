// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The NMOS (Networked Media Open Specifications) IS-04 video senders as a camera list, beside the VISCA (Video System Control Architecture) scan and the manual add (#187: "Camera list from
//! NMOS IS-04 senders + the PTZ (Pan-Tilt-Zoom) driver's devices").
//!
//! Why: a camera on the network announces its picture as an IS-04 sender (through a gateway or by itself). Its node's
//! address is most often the head's control address too, and its flow is the one the POOL MANAGER needs. So each video
//! sender is offered as a camera: the ones a PTZ camera already drives (same flow, else same host) say which; the rest
//! can be added with one POST. Nothing is added by itself: not every video sender is a robotic head.
//!
//! The list comes from the IS-04 rack (GET /api/is04: the Tap's own registry or the facility's), asked through the
//! plugin API (Application Programming Interface), never its crate. This file takes that answer as a function, so the tests feed it JSON (JavaScript Object Notation); plugin.rs gives
//! it the rack. Control only: a sender's flow is a name here, never a picture.
//!
//! ```text
//! GET  /api/ptz/nmos                                  {senders: [{sender_id, label, flow_id, host, node, camera}],
//!                                                      cameras: n} (camera: the PTZ camera that drives it, or null)
//! POST /api/ptz {add_sender: id, address?, protocol?} adds the sender as a camera (address: its node's host), or
//!                                                      names the flow of the camera already on that host
//! ```

use crate::engine::{configuration_of, Configuration, Engine, PRESETS};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

/// The most senders read one by one (each a GET of its document). Why: a big facility must not stall the reply.
pub const READ_MAXIMUM: usize = 96;
/// The most pages of one kind (200 rows a page). Why: the same.
const PAGES_MAXIMUM: usize = 10;

/// One video sender as the list shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct Sender {
    pub sender_id: String,
    pub label: String,
    pub flow_id: String,
    /// its node's host ("" when the node gives none)
    pub host: String,
    pub node: String,
    /// the PTZ camera that drives it
    pub camera: Option<u32>,
}

impl Sender {
    /// The row of GET /api/ptz/nmos.
    pub fn json(&self) -> Value {
        json!({"sender_id": self.sender_id, "label": self.label, "flow_id": self.flow_id, "host": self.host, "node": self.node, "camera": self.camera})
    }
}

/// Gives every row of one IS-04 kind through `get` (the query of GET /api/is04), page by page.
fn rows(get: &dyn Fn(&str) -> Value, kind: &str) -> Vec<Value> {
    let mut found = Vec::new();
    for page in 0..PAGES_MAXIMUM {
        let document = get(&format!("kind={kind}&rows=200&{kind}={page}"));
        let listing = &document["kinds"][kind];
        found.extend(listing["rows"].as_array().cloned().unwrap_or_default());
        if page + 1 >= listing["pages"].as_u64().unwrap_or(1) as usize {
            break;
        }
    }
    found
}

/// Gives the host of a URL (Uniform Resource Locator) ("http://10.0.0.20:3212/x-nmos" → "10.0.0.20", "http://[fe80::1]:80/" → "fe80::1").
/// Why: a node's href is its address; the head's control address is the same host.
pub fn host_of(href: &str) -> String {
    let rest = href.split_once("://").map_or(href, |(_, remainder)| remainder);
    let authority = rest.split('/').next().unwrap_or("");
    let authority = authority.rsplit_once('@').map_or(authority, |(_, after_user)| after_user);
    if let Some(bracketed) = authority.strip_prefix('[') {
        return bracketed.split(']').next().unwrap_or("").to_string();
    }
    authority.split(':').next().unwrap_or("").to_string()
}

/// Gives a node document's host: its `href`, else its first `api.endpoints[].host`. Why: IS-04 v1.0 nodes have only href.
fn node_host(document: &Value) -> String {
    let host = document["href"].as_str().map(host_of).unwrap_or_default();
    if !host.is_empty() {
        return host;
    }
    document["api"]["endpoints"].as_array().into_iter().flatten().find_map(|endpoint| endpoint["host"].as_str().filter(|text| !text.is_empty()).map(str::to_string)).unwrap_or_default()
}

/// Gives the host part of a camera's address ("10.0.0.20:52381" → "10.0.0.20"; a serial port stays as it is).
fn address_host(address: &str) -> &str {
    if address.starts_with('/') || address.matches(':').count() > 1 {
        return address.trim_start_matches('[').split(']').next().unwrap_or(address);
    }
    address.split(':').next().unwrap_or(address)
}

/// Gives the PTZ camera that drives a sender: the one with its flow, else the one on its node's host.
fn camera_of(cameras: &[Configuration], flow: &str, host: &str) -> Option<u32> {
    cameras.iter().find(|camera| camera.flow_id.as_deref() == Some(flow)).or_else(|| cameras.iter().find(|camera| !host.is_empty() && address_host(&camera.address) == host)).map(|camera| camera.number)
}

/// Gives the video senders that the IS-04 rack knows, each with its flow, its node's host and the PTZ camera that
/// drives it, sorted by label. `get` answers a query of GET /api/is04 (Null when no rack answers).
///
/// A sender is a video sender when its flow's line in the flows list starts with "video" (its media type, or its
/// format). Why: an audio or data sender is no camera.
pub fn senders(get: &dyn Fn(&str) -> Value, cameras: &[Configuration]) -> Vec<Sender> {
    let video: HashSet<String> = rows(get, "flows")
        .iter()
        .filter(|flow| flow["sub"].as_str().is_some_and(|text| text.trim_start().to_lowercase().starts_with("video")))
        .filter_map(|flow| flow["id"].as_str().map(str::to_string))
        .collect();
    if video.is_empty() {
        return Vec::new();
    }
    let mut hosts: HashMap<String, String> = HashMap::new();
    let mut found = Vec::new();
    for row in rows(get, "senders").iter().take(READ_MAXIMUM) {
        let Some(id) = row["id"].as_str().filter(|text| !text.is_empty()) else { continue };
        let document = get(&format!("kind=senders&rows=1&open=senders/{id}"));
        let Some(flow) = document["open"]["json"]["flow_id"].as_str().filter(|flow| video.contains(*flow)) else { continue };
        let node = row["node"].as_str().unwrap_or("").to_string();
        let host = if node.is_empty() {
            String::new()
        } else {
            hosts.entry(node.clone()).or_insert_with(|| node_host(&get(&format!("kind=nodes&rows=1&open=nodes/{node}"))["open"]["json"])).clone()
        };
        found.push(Sender {
            sender_id: id.to_string(),
            label: row["label"].as_str().filter(|text| !text.is_empty()).unwrap_or(id).to_string(),
            camera: camera_of(cameras, flow, &host),
            flow_id: flow.to_string(),
            host,
            node,
        });
    }
    found.sort_by(|left, right| (left.label.to_lowercase(), &left.sender_id).cmp(&(right.label.to_lowercase(), &right.sender_id)));
    found
}

/// GET /api/ptz/nmos.
pub fn list(engine: &Engine, get: &dyn Fn(&str) -> Value) -> Value {
    let cameras: Vec<Configuration> = engine.cameras().iter().map(|camera| camera.configuration()).collect();
    let found = senders(get, &cameras);
    json!({"senders": found.iter().map(Sender::json).collect::<Vec<_>>(), "cameras": cameras.len()})
}

/// POST /api/ptz {add_sender: id, address?, protocol?}: the sender becomes a camera (its label the name, its flow the
/// camera's flow, its node's host the address unless one is given), or, when a camera already drives that host, that
/// camera takes the sender's flow. Gives {added: n} or {linked: n}.
///
/// Why: the IS-04 list's one key. A sender whose node gives no host needs an `address`.
pub fn add_sender(engine: &Engine, body: &Map<String, Value>, get: &dyn Fn(&str) -> Value) -> Result<Value, String> {
    let id = body.get("add_sender").and_then(Value::as_str).filter(|sender| !sender.is_empty()).ok_or("add_sender: a sender id")?;
    let cameras: Vec<Configuration> = engine.cameras().iter().map(|camera| camera.configuration()).collect();
    let sender = senders(get, &cameras).into_iter().find(|sender| sender.sender_id == id).ok_or(format!("no video sender {id} in IS-04"))?;
    if let Some(number) = sender.camera {
        let flow = sender.flow_id.clone();
        engine.configure(number, |camera| camera.flow_id = Some(flow))?;
        engine.event(format!("CAM {number} FLOW FROM {}", sender.label.to_uppercase()));
        return Ok(json!({"linked": number, "sender": sender.json()}));
    }
    let address = body.get("address").and_then(Value::as_str).map(str::trim).filter(|address| !address.is_empty()).map(str::to_string).unwrap_or(sender.host.clone());
    if address.is_empty() {
        return Err(format!("sender {} gives no host: add an address", sender.label));
    }
    let protocol = body.get("protocol").and_then(Value::as_str).unwrap_or("visca");
    if crate::engine::Protocol::parse(protocol).is_none() {
        return Err(format!("protocol is visca or pelco-d, not {protocol}"));
    }
    let camera = configuration_of(&json!({"name": sender.label, "address": address, "protocol": protocol, "flow_id": sender.flow_id})).ok_or("bad address")?;
    let number = engine.add(camera, [None; PRESETS], 1.0);
    engine.save();
    engine.event(format!("CAM {number} ADDED FROM NMOS"));
    Ok(json!({"added": number, "sender": sender.json()}))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake IS-04 rack: two nodes, three flows (two video), three senders. Why: the list is made from its answers.
    fn rack(query: &str) -> Value {
        let page = |kind: &str, rows: Value| json!({"kinds": {kind: {"total": rows.as_array().unwrap().len(), "pages": 1, "rows": rows}}});
        if query.starts_with("kind=flows") {
            return page("flows", json!([
                {"id": "f-wide", "label": "WIDE", "sub": "video/raw 50 fps"},
                {"id": "f-jib", "label": "JIB", "sub": "video"},
                {"id": "f-mic", "label": "MIC", "sub": "audio/L24 48 kHz"},
            ]));
        }
        if let Some(id) = query.strip_prefix("kind=senders&rows=1&open=senders/") {
            let flow = match id { "s-wide" => "f-wide", "s-jib" => "f-jib", _ => "f-mic" };
            return json!({"open": {"json": {"id": id, "flow_id": flow}}});
        }
        if query.starts_with("kind=senders") {
            return page("senders", json!([
                {"id": "s-wide", "label": "Cam Wide", "node": "n1"},
                {"id": "s-jib", "label": "Jib", "node": "n2"},
                {"id": "s-mic", "label": "Mic 1", "node": "n1"},
            ]));
        }
        match query {
            "kind=nodes&rows=1&open=nodes/n1" => json!({"open": {"json": {"href": "http://10.0.0.20:3212/"}}}),
            "kind=nodes&rows=1&open=nodes/n2" => json!({"open": {"json": {"href": "", "api": {"endpoints": [{"host": "10.0.0.30", "port": 80}]}}}}),
            _ => Value::Null,
        }
    }

    fn configuration(number: u32, address: &str, flow: Option<&str>) -> Configuration {
        let mut camera = configuration_of(&json!({"address": address, "flow_id": flow})).unwrap();
        camera.number = number;
        camera
    }

    /// Only video senders, sorted by label, each with its flow and its node's host (href, else api.endpoints).
    #[test]
    fn video_senders_with_their_hosts() {
        let found = senders(&rack, &[]);
        assert_eq!(found.iter().map(|sender| sender.sender_id.as_str()).collect::<Vec<_>>(), ["s-wide", "s-jib"]);
        assert_eq!(found[0].flow_id, "f-wide");
        assert_eq!(found[0].host, "10.0.0.20");
        assert_eq!(found[1].host, "10.0.0.30");
        assert!(found.iter().all(|sender| sender.camera.is_none()));
        assert!(senders(&|_| Value::Null, &[]).is_empty(), "no rack: no senders");
    }

    /// A camera drives a sender by its flow first, else by its host (with or without the VISCA port).
    #[test]
    fn cameras_match_by_flow_then_host() {
        let cameras = [configuration(1, "10.0.0.99", Some("f-jib")), configuration(2, "10.0.0.20:52381", None)];
        let found = senders(&rack, &cameras);
        assert_eq!(found.iter().find(|sender| sender.sender_id == "s-jib").unwrap().camera, Some(1));
        assert_eq!(found.iter().find(|sender| sender.sender_id == "s-wide").unwrap().camera, Some(2));
    }

    #[test]
    fn hosts_of_urls() {
        assert_eq!(host_of("http://10.0.0.20:3212/x-nmos/node/v1.3/"), "10.0.0.20");
        assert_eq!(host_of("https://cam.local/"), "cam.local");
        assert_eq!(host_of("http://[fe80::1]:80/"), "fe80::1");
        assert_eq!(address_host("10.0.0.20:52381"), "10.0.0.20");
        assert_eq!(address_host("/dev/ttyUSB0"), "/dev/ttyUSB0");
    }

    /// add_sender adds an unknown sender as a VISCA camera on its node's host with its flow; a sender on a known
    /// camera's host gives that camera its flow; an audio sender is refused.
    #[test]
    fn add_and_link() {
        let engine = Engine::new(None);
        let body = |value: Value| value.as_object().cloned().unwrap();
        let reply = add_sender(&engine, &body(json!({"add_sender": "s-jib"})), &rack).unwrap();
        assert_eq!(reply["added"], 1);
        let camera = engine.camera(1).unwrap().configuration();
        assert_eq!((camera.name.as_str(), camera.address.as_str(), camera.flow_id.as_deref()), ("JIB", "10.0.0.30", Some("f-jib")));
        engine.add(configuration(0, "10.0.0.20", None), [None; PRESETS], 1.0);
        let reply = add_sender(&engine, &body(json!({"add_sender": "s-wide"})), &rack).unwrap();
        assert_eq!(reply["linked"], 2);
        assert_eq!(engine.camera(2).unwrap().configuration().flow_id.as_deref(), Some("f-wide"));
        assert!(add_sender(&engine, &body(json!({"add_sender": "s-mic"})), &rack).is_err());
        assert_eq!(list(&engine, &rack)["senders"][0]["camera"], 2);
    }
}
