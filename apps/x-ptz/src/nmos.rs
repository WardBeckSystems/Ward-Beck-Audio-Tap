// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The NMOS IS-04 video senders as a camera list, beside the VISCA scan and the manual add (#187: "Camera list from
//! NMOS IS-04 senders + the PTZ driver's devices").
//!
//! Why: a camera on the network announces its picture as an IS-04 sender (through a gateway or by itself). Its node's
//! address is most often the head's control address too, and its flow is the one the POOL MANAGER needs. So each video
//! sender is offered as a camera: the ones a PTZ camera already drives (same flow, else same host) say which; the rest
//! can be added with one POST. Nothing is added by itself: not every video sender is a robotic head.
//!
//! The list comes from the IS-04 rack (GET /api/is04: the Tap's own registry or the facility's), asked through the
//! plugin API, never its crate. This file takes that answer as a function, so the tests feed it JSON; plugin.rs gives
//! it the rack. Control only: a sender's flow is a name here, never a picture.
//!
//! ```text
//! GET  /api/ptz/nmos                                  {senders: [{sender_id, label, flow_id, host, node, camera}],
//!                                                      cameras: n} (camera: the PTZ camera that drives it, or null)
//! POST /api/ptz {add_sender: id, address?, protocol?} adds the sender as a camera (address: its node's host), or
//!                                                      names the flow of the camera already on that host
//! ```

use crate::engine::{conf_of, Conf, Engine, PRESETS};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

/// The most senders read one by one (each a GET of its document). Why: a big facility must not stall the reply.
pub const READ_MAX: usize = 96;
/// The most pages of one kind (200 rows a page). Why: the same.
const PAGES_MAX: usize = 10;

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
    let mut out = Vec::new();
    for page in 0..PAGES_MAX {
        let d = get(&format!("kind={kind}&rows=200&{kind}={page}"));
        let k = &d["kinds"][kind];
        out.extend(k["rows"].as_array().cloned().unwrap_or_default());
        if page + 1 >= k["pages"].as_u64().unwrap_or(1) as usize {
            break;
        }
    }
    out
}

/// Gives the host of a URL ("http://10.0.0.20:3212/x-nmos" → "10.0.0.20", "http://[fe80::1]:80/" → "fe80::1").
/// Why: a node's href is its address; the head's control address is the same host.
pub fn host_of(href: &str) -> String {
    let rest = href.split_once("://").map_or(href, |(_, r)| r);
    let auth = rest.split('/').next().unwrap_or("");
    let auth = auth.rsplit_once('@').map_or(auth, |(_, a)| a);
    if let Some(v6) = auth.strip_prefix('[') {
        return v6.split(']').next().unwrap_or("").to_string();
    }
    auth.split(':').next().unwrap_or("").to_string()
}

/// Gives a node document's host: its `href`, else its first `api.endpoints[].host`. Why: IS-04 v1.0 nodes have only href.
fn node_host(doc: &Value) -> String {
    let h = doc["href"].as_str().map(host_of).unwrap_or_default();
    if !h.is_empty() {
        return h;
    }
    doc["api"]["endpoints"].as_array().into_iter().flatten().find_map(|e| e["host"].as_str().filter(|s| !s.is_empty()).map(str::to_string)).unwrap_or_default()
}

/// Gives the host part of a camera's address ("10.0.0.20:52381" → "10.0.0.20"; a serial port stays as it is).
fn address_host(a: &str) -> &str {
    if a.starts_with('/') || a.matches(':').count() > 1 {
        return a.trim_start_matches('[').split(']').next().unwrap_or(a);
    }
    a.split(':').next().unwrap_or(a)
}

/// Gives the PTZ camera that drives a sender: the one with its flow, else the one on its node's host.
fn camera_of(cams: &[Conf], flow: &str, host: &str) -> Option<u32> {
    cams.iter().find(|c| c.flow_id.as_deref() == Some(flow)).or_else(|| cams.iter().find(|c| !host.is_empty() && address_host(&c.address) == host)).map(|c| c.number)
}

/// Gives the video senders that the IS-04 rack knows, each with its flow, its node's host and the PTZ camera that
/// drives it, sorted by label. `get` answers a query of GET /api/is04 (Null when no rack answers).
///
/// A sender is a video sender when its flow's line in the flows list starts with "video" (its media type, or its
/// format). Why: an audio or data sender is no camera.
pub fn senders(get: &dyn Fn(&str) -> Value, cams: &[Conf]) -> Vec<Sender> {
    let video: HashSet<String> = rows(get, "flows")
        .iter()
        .filter(|f| f["sub"].as_str().is_some_and(|s| s.trim_start().to_lowercase().starts_with("video")))
        .filter_map(|f| f["id"].as_str().map(str::to_string))
        .collect();
    if video.is_empty() {
        return Vec::new();
    }
    let mut hosts: HashMap<String, String> = HashMap::new();
    let mut out = Vec::new();
    for r in rows(get, "senders").iter().take(READ_MAX) {
        let Some(id) = r["id"].as_str().filter(|s| !s.is_empty()) else { continue };
        let doc = get(&format!("kind=senders&rows=1&open=senders/{id}"));
        let Some(flow) = doc["open"]["json"]["flow_id"].as_str().filter(|f| video.contains(*f)) else { continue };
        let node = r["node"].as_str().unwrap_or("").to_string();
        let host = if node.is_empty() {
            String::new()
        } else {
            hosts.entry(node.clone()).or_insert_with(|| node_host(&get(&format!("kind=nodes&rows=1&open=nodes/{node}"))["open"]["json"])).clone()
        };
        out.push(Sender {
            sender_id: id.to_string(),
            label: r["label"].as_str().filter(|s| !s.is_empty()).unwrap_or(id).to_string(),
            camera: camera_of(cams, flow, &host),
            flow_id: flow.to_string(),
            host,
            node,
        });
    }
    out.sort_by(|a, b| (a.label.to_lowercase(), &a.sender_id).cmp(&(b.label.to_lowercase(), &b.sender_id)));
    out
}

/// GET /api/ptz/nmos.
pub fn list(e: &Engine, get: &dyn Fn(&str) -> Value) -> Value {
    let cams: Vec<Conf> = e.cameras().iter().map(|c| c.conf()).collect();
    let s = senders(get, &cams);
    json!({"senders": s.iter().map(Sender::json).collect::<Vec<_>>(), "cameras": cams.len()})
}

/// POST /api/ptz {add_sender: id, address?, protocol?}: the sender becomes a camera (its label the name, its flow the
/// camera's flow, its node's host the address unless one is given), or, when a camera already drives that host, that
/// camera takes the sender's flow. Gives {added: n} or {linked: n}.
///
/// Why: the IS-04 list's one key. A sender whose node gives no host needs an `address`.
pub fn add_sender(e: &Engine, d: &Map<String, Value>, get: &dyn Fn(&str) -> Value) -> Result<Value, String> {
    let id = d.get("add_sender").and_then(Value::as_str).filter(|s| !s.is_empty()).ok_or("add_sender: a sender id")?;
    let cams: Vec<Conf> = e.cameras().iter().map(|c| c.conf()).collect();
    let s = senders(get, &cams).into_iter().find(|s| s.sender_id == id).ok_or(format!("no video sender {id} in IS-04"))?;
    if let Some(n) = s.camera {
        let flow = s.flow_id.clone();
        e.configure(n, |c| c.flow_id = Some(flow))?;
        e.event(format!("CAM {n} FLOW FROM {}", s.label.to_uppercase()));
        return Ok(json!({"linked": n, "sender": s.json()}));
    }
    let address = d.get("address").and_then(Value::as_str).map(str::trim).filter(|a| !a.is_empty()).map(str::to_string).unwrap_or(s.host.clone());
    if address.is_empty() {
        return Err(format!("sender {} gives no host: add an address", s.label));
    }
    let proto = d.get("protocol").and_then(Value::as_str).unwrap_or("visca");
    if crate::engine::Proto::parse(proto).is_none() {
        return Err(format!("protocol is visca or pelco-d, not {proto}"));
    }
    let c = conf_of(&json!({"name": s.label, "address": address, "protocol": proto, "flow_id": s.flow_id})).ok_or("bad address")?;
    let n = e.add(c, [None; PRESETS], 1.0);
    e.save();
    e.event(format!("CAM {n} ADDED FROM NMOS"));
    Ok(json!({"added": n, "sender": s.json()}))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fake IS-04 rack: two nodes, three flows (two video), three senders. Why: the list is made from its answers.
    fn rack(q: &str) -> Value {
        let page = |kind: &str, rows: Value| json!({"kinds": {kind: {"total": rows.as_array().unwrap().len(), "pages": 1, "rows": rows}}});
        if q.starts_with("kind=flows") {
            return page("flows", json!([
                {"id": "f-wide", "label": "WIDE", "sub": "video/raw 50 fps"},
                {"id": "f-jib", "label": "JIB", "sub": "video"},
                {"id": "f-mic", "label": "MIC", "sub": "audio/L24 48 kHz"},
            ]));
        }
        if let Some(id) = q.strip_prefix("kind=senders&rows=1&open=senders/") {
            let flow = match id { "s-wide" => "f-wide", "s-jib" => "f-jib", _ => "f-mic" };
            return json!({"open": {"json": {"id": id, "flow_id": flow}}});
        }
        if q.starts_with("kind=senders") {
            return page("senders", json!([
                {"id": "s-wide", "label": "Cam Wide", "node": "n1"},
                {"id": "s-jib", "label": "Jib", "node": "n2"},
                {"id": "s-mic", "label": "Mic 1", "node": "n1"},
            ]));
        }
        match q {
            "kind=nodes&rows=1&open=nodes/n1" => json!({"open": {"json": {"href": "http://10.0.0.20:3212/"}}}),
            "kind=nodes&rows=1&open=nodes/n2" => json!({"open": {"json": {"href": "", "api": {"endpoints": [{"host": "10.0.0.30", "port": 80}]}}}}),
            _ => Value::Null,
        }
    }

    fn conf(n: u32, address: &str, flow: Option<&str>) -> Conf {
        let mut c = conf_of(&json!({"address": address, "flow_id": flow})).unwrap();
        c.number = n;
        c
    }

    /// Only video senders, sorted by label, each with its flow and its node's host (href, else api.endpoints).
    #[test]
    fn video_senders_with_their_hosts() {
        let s = senders(&rack, &[]);
        assert_eq!(s.iter().map(|x| x.sender_id.as_str()).collect::<Vec<_>>(), ["s-wide", "s-jib"]);
        assert_eq!(s[0].flow_id, "f-wide");
        assert_eq!(s[0].host, "10.0.0.20");
        assert_eq!(s[1].host, "10.0.0.30");
        assert!(s.iter().all(|x| x.camera.is_none()));
        assert!(senders(&|_| Value::Null, &[]).is_empty(), "no rack: no senders");
    }

    /// A camera drives a sender by its flow first, else by its host (with or without the VISCA port).
    #[test]
    fn cameras_match_by_flow_then_host() {
        let cams = [conf(1, "10.0.0.99", Some("f-jib")), conf(2, "10.0.0.20:52381", None)];
        let s = senders(&rack, &cams);
        assert_eq!(s.iter().find(|x| x.sender_id == "s-jib").unwrap().camera, Some(1));
        assert_eq!(s.iter().find(|x| x.sender_id == "s-wide").unwrap().camera, Some(2));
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
        let e = Engine::new(None);
        let b = |v: Value| v.as_object().cloned().unwrap();
        let r = add_sender(&e, &b(json!({"add_sender": "s-jib"})), &rack).unwrap();
        assert_eq!(r["added"], 1);
        let c = e.camera(1).unwrap().conf();
        assert_eq!((c.name.as_str(), c.address.as_str(), c.flow_id.as_deref()), ("JIB", "10.0.0.30", Some("f-jib")));
        e.add(conf(0, "10.0.0.20", None), [None; PRESETS], 1.0);
        let r = add_sender(&e, &b(json!({"add_sender": "s-wide"})), &rack).unwrap();
        assert_eq!(r["linked"], 2);
        assert_eq!(e.camera(2).unwrap().conf().flow_id.as_deref(), Some("f-wide"));
        assert!(add_sender(&e, &b(json!({"add_sender": "s-mic"})), &rack).is_err());
        assert_eq!(list(&e, &rack)["senders"][0]["camera"], 2);
    }
}
