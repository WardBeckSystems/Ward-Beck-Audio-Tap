// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Wrapped streams on NMOS: a small read-only AMWA IS-04 Node API (v1.3) and the IS-05
//! Connection API's transport files (v1.1), on their own port (WBS_NMOS_PORT, 9012) and on
//! every interface, so controllers on the network can reach it while the Tap's own API stays
//! on loopback.
//!
//! Registered mode: when a registry announces itself (_nmos-register._tcp, api_ver v1.3,
//! http), the node registers there (node, device, sources, flows, senders, in that order),
//! heartbeats every 5 s (a 404 re-registers everything), re-posts what changed, deletes what
//! went, and does not advertise itself. Peer-to-peer mode: no registry, so the node is
//! advertised as _nmos-node._tcp instead. Checked with AMWA nmos-testing (IS-04-01).
//!
//! Each wrapped stream on NMOS is one source, one flow and one sender (rtp.mcast) of the
//! node's one device; the sender's manifest_href is its SDP (IS-05 transportfile). The ids
//! are stable: derived from the host and the wrap's id. Nothing can be changed through it.
//!
//! The console (user, 2026-12-10: "each module is a receiver and each is a transmitter"): a second device,
//! "Console", where every MXL flow of the Tap is a sender (transport urn:x-nmos:transport:mxl, so a source and a
//! flow each too) and every ROUTER destination (OUT 1 … 12, the insert returns) is a receiver. A route made in
//! the console is the receiver's subscription: sender_id = the first input routed to it (the sum's others in the
//! tag urn:x-wbs:sums), active while anything is routed. A route changed re-posts that receiver (its version is
//! the time its JSON last changed). The node is up from start-up, so the console is on NMOS without a wrap.

use serde_json::{json, Value};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::net::Ipv4Addr;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::{sdp, Wrapped};
use wbs_plugin::services;

pub const NODE_TYPE: &str = "_nmos-node._tcp.local.";
const REGISTRY_TYPES: [&str; 2] = ["_nmos-register._tcp.local.", "_nmos-registration._tcp.local."];
const HEARTBEAT: Duration = Duration::from_secs(5);

pub fn port() -> u16 {
    std::env::var("WBS_NMOS_PORT").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(9012)
}

/// A stable UUID (version 5 layout) from a name.
pub fn uuid(name: &str) -> String {
    let h = |seed: u64| name.bytes().fold(seed, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3));
    let (a, b) = (h(0xcbf2_9ce4_8422_2325), h(0x8422_2325_cbf2_9ce4 ^ 0x5bd1_e995));
    let mut x = [0u8; 16];
    x[..8].copy_from_slice(&a.to_be_bytes());
    x[8..].copy_from_slice(&b.to_be_bytes());
    x[6] = (x[6] & 0x0f) | 0x50;
    x[8] = (x[8] & 0x3f) | 0x80;
    let s: String = x.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &s[0..8], &s[8..12], &s[12..16], &s[16..20], &s[20..32])
}

/// NMOS version: "<seconds>:<nanoseconds>".
fn version(t: f64) -> String {
    format!("{}:{}", t.trunc() as u64, ((t.fract()) * 1e9) as u64)
}

fn host() -> Ipv4Addr {
    wbs_net::host_v4()
}

fn base() -> String {
    format!("http://{}:{}", host(), port())
}

/// The interface carrying the host address and its MAC ("aa-bb-cc-dd-ee-ff"), Linux only.
fn iface() -> Option<(String, Option<String>)> {
    let out = wbs_common::run_cmd(&["ip", "-o", "-4", "addr", "show"], Duration::from_secs(3))?;
    let want = host().to_string();
    let name = out.lines().find_map(|l| {
        let w: Vec<&str> = l.split_whitespace().collect();
        let i = w.iter().position(|x| *x == "inet")?;
        (w.get(i + 1)?.split('/').next()? == want).then(|| w.get(1).map(|n| n.trim_end_matches(':').to_string()))?
    })?;
    let mac = std::fs::read_to_string(format!("/sys/class/net/{name}/address")).ok().map(|m| m.trim().replace(':', "-").to_lowercase());
    Some((name, mac))
}

fn iface_cached() -> Option<(String, Option<String>)> {
    static I: OnceLock<Option<(String, Option<String>)>> = OnceLock::new();
    I.get_or_init(iface).clone()
}

fn node_id() -> String {
    uuid(&format!("wbs-tap-node:{}", crate::host_name()))
}

fn device_id() -> String {
    uuid(&format!("wbs-tap-device:{}", crate::host_name()))
}

/// (source, flow, sender) ids of a wrapped stream.
pub fn ids(w: &Wrapped) -> (String, String, String) {
    let k = format!("{}:{}", crate::host_name(), w.id);
    (uuid(&format!("source:{k}")), uuid(&format!("flow:{k}")), uuid(&format!("sender:{k}")))
}

fn started() -> f64 {
    static T: OnceLock<f64> = OnceLock::new();
    *T.get_or_init(wbs_common::now_f64)
}

fn node(on: &[Wrapped]) -> Value {
    let v = on.iter().map(|w| w.nmos_at).fold(started(), f64::max);
    json!({
        "id": node_id(), "version": version(v), "label": format!("Ward-Beck Tap {}", crate::host_name()),
        "description": "Ward-Beck Audio Tap: its console's flows and routes, and the streams wrapped by Discovery", "tags": {},
        "href": format!("{}/", base()), "hostname": crate::host_name(),
        "api": {"versions": ["v1.3"], "endpoints": [{"host": host().to_string(), "port": port(), "protocol": "http", "authorization": false}]},
        "caps": {}, "services": [], "clocks": [{"name": "clk0", "ref_type": "internal"}],
        "interfaces": iface_cached().map(|(n, m)| vec![json!({"chassis_id": null, "port_id": m.unwrap_or_else(|| "00-00-00-00-00-00".into()), "name": n})]).unwrap_or_default(),
    })
}

fn device(on: &[Wrapped]) -> Value {
    let v = on.iter().map(|w| w.nmos_at).fold(started(), f64::max);
    json!({
        "id": device_id(), "version": version(v), "label": "Discovery", "description": "Wrapped streams (pseudo devices)",
        "tags": {}, "type": "urn:x-nmos:device:generic", "node_id": node_id(),
        "senders": on.iter().map(|w| ids(w).2).collect::<Vec<_>>(), "receivers": [],
        "controls": [{"type": "urn:x-nmos:control:sr-ctrl/v1.1", "href": format!("{}/x-nmos/connection/v1.1/", base()), "authorization": false}],
    })
}

fn source(w: &Wrapped) -> Value {
    let f = sdp::facts(&w.sdp);
    let n = f.channels.unwrap_or(2);
    json!({
        "id": ids(w).0, "version": version(w.nmos_at), "label": w.name, "description": format!("wrapped from {}", w.from),
        "tags": {}, "caps": {}, "device_id": device_id(), "parents": [], "clock_name": "clk0",
        "format": "urn:x-nmos:format:audio", "channels": (1..=n).map(|c| json!({"label": format!("CH {c}")})).collect::<Vec<_>>(),
    })
}

fn flow(w: &Wrapped) -> Value {
    let f = sdp::facts(&w.sdp);
    let enc = f.encoding.unwrap_or_else(|| "L24".into());
    json!({
        "id": ids(w).1, "version": version(w.nmos_at), "label": w.name, "description": format!("wrapped from {}", w.from),
        "tags": {}, "source_id": ids(w).0, "device_id": device_id(), "parents": [],
        "format": "urn:x-nmos:format:audio", "media_type": format!("audio/{enc}"),
        "sample_rate": {"numerator": f.sample_rate.unwrap_or(48000)},
        "bit_depth": if enc.eq_ignore_ascii_case("L16") { 16 } else { 24 },
    })
}

fn sender(w: &Wrapped) -> Value {
    let (_, fl, s) = ids(w);
    json!({
        "id": s, "version": version(w.nmos_at), "label": w.name, "description": format!("wrapped from {}", w.from),
        "tags": {}, "flow_id": fl, "transport": "urn:x-nmos:transport:rtp.mcast", "device_id": device_id(),
        "manifest_href": format!("{}/x-nmos/connection/v1.1/single/senders/{s}/transportfile", base()),
        "interface_bindings": iface_cached().map(|(n, _)| vec![n]).unwrap_or_default(), "subscription": {"receiver_id": null, "active": true},
    })
}

fn transport_params(w: &Wrapped) -> Value {
    let f = sdp::facts(&w.sdp);
    json!([{"source_ip": sdp::field(&w.sdp, "o").and_then(|o| o.split_whitespace().nth(5)).unwrap_or(""),
            "destination_ip": f.group, "destination_port": f.port, "source_port": f.port, "rtp_enabled": true}])
}

/// What a GET path answers: Ok(json), Ok(sdp text as Err-less Sdp), or None (404).
pub enum Answer {
    Json(Value),
    Sdp(String),
}

/// The NMOS resources for `path`, from the wrapped streams on NMOS.
pub fn answer(path: &str, on: &[Wrapped]) -> Option<Answer> {
    let p = path.split('?').next().unwrap_or("").trim_end_matches('/');
    let list = |v: &[&str]| Some(Answer::Json(json!(v.iter().map(|s| format!("{s}/")).collect::<Vec<_>>())));
    let find = |id: &str, f: &dyn Fn(&Wrapped) -> String| on.iter().find(|w| f(w) == id);
    let all = || resources(on, &console());
    match p {
        "" => list(&["x-nmos"]),
        "/x-nmos" => list(&["node", "connection"]),
        "/x-nmos/node" => list(&["v1.3"]),
        "/x-nmos/node/v1.3" => list(&["self", "sources", "flows", "devices", "senders", "receivers"]),
        "/x-nmos/node/v1.3/self" => Some(Answer::Json(node(on))),
        "/x-nmos/node/v1.3/devices" | "/x-nmos/node/v1.3/sources" | "/x-nmos/node/v1.3/flows" | "/x-nmos/node/v1.3/senders"
        | "/x-nmos/node/v1.3/receivers" => {
            let t = p.rsplit('/').next()?.trim_end_matches('s');
            Some(Answer::Json(json!(all().iter().filter(|r| r.0 == t).map(|r| r.3.clone()).collect::<Vec<_>>())))
        }
        "/x-nmos/connection" => list(&["v1.1"]),
        "/x-nmos/connection/v1.1" => list(&["single", "bulk"]),
        "/x-nmos/connection/v1.1/single" => list(&["senders", "receivers"]),
        "/x-nmos/connection/v1.1/single/receivers" | "/x-nmos/connection/v1.1/single/senders" => {
            let t = p.rsplit('/').next()?.trim_end_matches('s');
            Some(Answer::Json(json!(all().iter().filter(|r| r.0 == t).map(|r| format!("{}/", r.1)).collect::<Vec<_>>())))
        }
        _ => {
            if let Some(rest) = p.strip_prefix("/x-nmos/node/v1.3/") {
                let (kind, id) = rest.split_once('/')?;
                let t = kind.trim_end_matches('s');
                return all().into_iter().find(|r| r.0 == t && r.1 == id && t != "node").map(|r| Answer::Json(r.3));
            }
            if let Some(rest) = p.strip_prefix("/x-nmos/connection/v1.1/single/receivers/") {
                let (id, what) = rest.split_once('/').unwrap_or((rest, ""));
                let r = all().into_iter().find(|r| r.0 == "receiver" && r.1 == id)?.3;
                return match what {
                    "" => list(&["constraints", "staged", "active", "transporttype"]),
                    "transporttype" => Some(Answer::Json(json!(MXL_TRANSPORT))),
                    "constraints" => Some(Answer::Json(json!([{}]))),
                    "staged" | "active" => Some(Answer::Json(json!({
                        "sender_id": r["subscription"]["sender_id"], "master_enable": r["subscription"]["active"],
                        "activation": {"mode": null, "requested_time": null, "activation_time": null},
                        "transport_file": {"data": null, "type": null}, "transport_params": [{}],
                    }))),
                    _ => None,
                };
            }
            let rest = p.strip_prefix("/x-nmos/connection/v1.1/single/senders/")?;
            let (id, what) = rest.split_once('/').unwrap_or((rest, ""));
            let Some(w) = find(id, &|w| ids(w).2) else {
                // a console sender: no transport file (MXL is shared memory)
                all().into_iter().find(|r| r.0 == "sender" && r.1 == id)?;
                return match what {
                    "" => list(&["constraints", "staged", "active", "transporttype"]),
                    "transporttype" => Some(Answer::Json(json!(MXL_TRANSPORT))),
                    "constraints" => Some(Answer::Json(json!([{}]))),
                    "staged" | "active" => Some(Answer::Json(json!({
                        "receiver_id": null, "master_enable": true,
                        "activation": {"mode": null, "requested_time": null, "activation_time": null}, "transport_params": [{}],
                    }))),
                    _ => None,
                };
            };
            match what {
                "" => list(&["constraints", "staged", "active", "transportfile", "transporttype"]),
                "transportfile" => Some(Answer::Sdp(w.sdp.clone())),
                "transporttype" => Some(Answer::Json(json!("urn:x-nmos:transport:rtp.mcast"))),
                "constraints" => Some(Answer::Json(json!([{}]))),
                "staged" | "active" => Some(Answer::Json(json!({
                    "receiver_id": null, "master_enable": true,
                    "activation": {"mode": null, "requested_time": null, "activation_time": null},
                    "transport_params": transport_params(w),
                }))),
                _ => None,
            }
        }
    }
}

/// The NMOS server, bound on first use while announcing is allowed (None: quiet, by the install profile or a dry
/// run, or the port is taken).
pub fn serving() -> Option<u16> {
    static S: OnceLock<Option<u16>> = OnceLock::new();
    if crate::announce_off() && S.get().is_none() {
        return None;
    }
    *S.get_or_init(|| {
        let p = port();
        match tiny_http::Server::http(("0.0.0.0", p)) {
            Ok(srv) => {
                std::thread::Builder::new()
                    .name("discovery-nmos".into())
                    .spawn(move || {
                        for req in srv.incoming_requests() {
                            let on = crate::nmos_on();
                            let err = |code: u16, msg: &str| {
                                tiny_http::Response::from_string(json!({"code": code, "error": msg, "debug": null}).to_string())
                                    .with_status_code(code)
                                    .with_header(tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap())
                            };
                            let reply = if *req.method() == tiny_http::Method::Options {
                                tiny_http::Response::from_string("").with_status_code(200)
                                    .with_header(tiny_http::Header::from_bytes("Access-Control-Allow-Methods", "GET, OPTIONS").unwrap())
                            } else if *req.method() != tiny_http::Method::Get && *req.method() != tiny_http::Method::Head {
                                err(405, "read only")
                            } else {
                                match answer(req.url(), &on) {
                                    Some(Answer::Json(v)) => tiny_http::Response::from_string(v.to_string())
                                        .with_header(tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap()),
                                    Some(Answer::Sdp(s)) => tiny_http::Response::from_string(s)
                                        .with_header(tiny_http::Header::from_bytes("Content-Type", "application/sdp").unwrap()),
                                    None => err(404, "not found"),
                                }
                            };
                            let reply = reply.with_header(tiny_http::Header::from_bytes("Access-Control-Allow-Origin", "*").unwrap());
                            let _ = req.respond(reply);
                        }
                    })
                    .ok();
                wbs_log::info("Discovery", &format!("NMOS node on :{p} (IS-04 v1.3, IS-05 v1.1, read only)"));
                std::thread::Builder::new().name("discovery-nmos-registrar".into()).spawn(registrar).ok();
                for ty in REGISTRY_TYPES {
                    std::thread::Builder::new().name("discovery-nmos-registries".into()).spawn(move || browse_registries(ty)).ok();
                }
                Some(p)
            }
            Err(e) => {
                wbs_log::warn("Discovery", &format!("NMOS off: :{p}: {e}"));
                None
            }
        }
    })
}

/// A registry heard on Bonjour.
#[derive(Clone, Debug)]
struct Registry {
    url: String,
    pri: i64,
}

fn registries() -> &'static Mutex<HashMap<String, Registry>> {
    static R: OnceLock<Mutex<HashMap<String, Registry>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The node's Bonjour record (peer-to-peer mode only).
pub(crate) static NODE_MDNS: Mutex<Option<String>> = Mutex::new(None);
/// The registry the node is registered with ("http://ip:port"), if any.
static REGISTERED: Mutex<Option<String>> = Mutex::new(None);

/// On NMOS now: registered with a registry or advertised peer to peer.
pub fn live() -> bool {
    REGISTERED.lock().map(|r| r.is_some()).unwrap_or(false) || NODE_MDNS.lock().map(|m| m.is_some()).unwrap_or(false)
}

/// {"mode": "registered" | "peer-to-peer" | null, "registry": url}
pub fn mode() -> Value {
    let reg = REGISTERED.lock().ok().and_then(|r| r.clone());
    let peer = NODE_MDNS.lock().map(|m| m.is_some()).unwrap_or(false);
    json!({"mode": if reg.is_some() { Some("registered") } else if peer { Some("peer-to-peer") } else { None }, "registry": reg})
}

fn browse_registries(ty: &'static str) {
    let Some(d) = crate::mdns() else { return };
    let Ok(rx) = d.browse(ty) else { return };
    while let Ok(ev) = rx.recv() {
        match ev {
            mdns_sd::ServiceEvent::ServiceResolved(info) => {
                let get = |k: &str| info.get_property_val_str(k).map(|v| v.to_string());
                let v13 = get("api_ver").map(|v| v.split(',').any(|x| x.trim() == "v1.3")).unwrap_or(false);
                let http = get("api_proto").map(|v| v == "http").unwrap_or(true);
                let Some(ip) = info.get_addresses_v4().into_iter().find(|a| !a.is_loopback()).or_else(|| info.get_addresses_v4().into_iter().next()) else { continue };
                if !(v13 && http) {
                    continue;
                }
                let pri = get("pri").and_then(|p| p.parse().ok()).unwrap_or(100);
                let url = format!("http://{ip}:{}", info.get_port());
                wbs_log::info("Discovery", &format!("NMOS registry found: {url} (pri {pri})"));
                registries().lock().unwrap().insert(info.get_fullname().to_string(), Registry { url, pri });
            }
            mdns_sd::ServiceEvent::ServiceRemoved(_, full) => {
                registries().lock().unwrap().remove(&full);
            }
            _ => {}
        }
    }
}

/// Every resource of the node in registration order: (type, id, version, data).
fn resources(on: &[Wrapped], c: &Console) -> Vec<(&'static str, String, String, Value)> {
    let mut v = Vec::new();
    let mut push = |t: &'static str, d: Value| v.push((t, d["id"].as_str().unwrap_or("").to_string(), d["version"].as_str().unwrap_or("").to_string(), d));
    push("node", node(on));
    if !on.is_empty() {
        push("device", device(on));
    }
    for w in on {
        push("source", source(w));
        push("flow", flow(w));
        push("sender", sender(w));
    }
    if !c.is_empty() {
        push("device", c.device());
        for f in &c.flows {
            push("source", c.source(f));
            push("flow", c.flow(f));
            push("sender", c.sender(f));
        }
        for d in &c.dests {
            push("receiver", c.receiver(d));
        }
    }
    v
}

// ---- the console: every flow a transmitter, every router destination a receiver ----

const MXL_TRANSPORT: &str = "urn:x-nmos:transport:mxl";

/// One MXL flow of the console (a sender).
pub(crate) struct ConsoleFlow {
    id: String,
    label: String,
    channels: usize,
}

/// One router destination (a receiver) and the flows routed to it.
pub(crate) struct ConsoleDest {
    flow: String,
    label: String,
    inputs: Vec<String>,
}

/// The console as NMOS sees it: its flows and the router's destinations, read from their services.
pub(crate) struct Console {
    flows: Vec<ConsoleFlow>,
    dests: Vec<ConsoleDest>,
}

/// The console now.
pub(crate) fn console() -> Console {
    let mx = services::mxl();
    let mut flows: Vec<ConsoleFlow> = Vec::new();
    fn add(flows: &mut Vec<ConsoleFlow>, id: &str, label: &str, channels: usize) {
        if !id.is_empty() && !flows.iter().any(|f| f.id == id) {
            flows.push(ConsoleFlow { id: id.into(), label: if label.is_empty() { id.into() } else { label.into() }, channels: channels.max(1) });
        }
    }
    let known = |id: &str| mx.flow_info(id).map(|i| (i.label, i.channel_count)).unwrap_or_default();
    for id in mx.flow_ids() {
        let (l, n) = known(&id);
        add(&mut flows, &id, &l, n);
    }
    let mut dests = Vec::new();
    let st = services::router().status();
    for o in st["outputs"].as_array().into_iter().flatten() {
        let flow = o["flow"].as_str().unwrap_or("").to_string();
        let label = o["label"].as_str().unwrap_or(&flow).to_string();
        let inputs: Vec<String> = o["inputs"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect();
        // an output is a transmitter of its own; an insert return is a flow only while something is routed to it
        if o["kind"].as_str().unwrap_or("out") == "out" || !inputs.is_empty() {
            add(&mut flows, &flow, &label, o["channels"].as_u64().unwrap_or(2) as usize);
        }
        for i in &inputs {
            let (l, n) = known(i);
            add(&mut flows, i, &l, if n == 0 { 2 } else { n });
        }
        if !flow.is_empty() {
            dests.push(ConsoleDest { flow, label, inputs });
        }
    }
    Console { flows, dests }
}

/// The resource's version: the time its JSON last changed (so a route changed re-posts only its receiver).
fn stamped(mut d: Value) -> Value {
    static SEEN: OnceLock<Mutex<HashMap<String, (u64, String)>>> = OnceLock::new();
    let mut h = DefaultHasher::new();
    d.to_string().hash(&mut h);
    let h = h.finish();
    let id = d["id"].as_str().unwrap_or("").to_string();
    let mut m = SEEN.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    let e = m.entry(id).or_insert_with(|| (h, version(wbs_common::now_f64())));
    if e.0 != h {
        *e = (h, version(wbs_common::now_f64()));
    }
    d["version"] = json!(e.1);
    d
}

fn console_id(what: &str, flow: &str) -> String {
    uuid(&format!("wbs-console-{what}:{}:{flow}", crate::host_name()))
}

impl Console {
    fn is_empty(&self) -> bool {
        self.flows.is_empty() && self.dests.is_empty()
    }

    fn device_id() -> String {
        uuid(&format!("wbs-tap-console:{}", crate::host_name()))
    }

    fn device(&self) -> Value {
        stamped(json!({
            "id": Self::device_id(), "label": "Console", "description": "The console: every flow a sender, every router destination a receiver",
            "tags": {}, "type": "urn:x-nmos:device:generic", "node_id": node_id(),
            "senders": self.flows.iter().map(|f| console_id("sender", &f.id)).collect::<Vec<_>>(),
            "receivers": self.dests.iter().map(|d| console_id("receiver", &d.flow)).collect::<Vec<_>>(),
            "controls": [{"type": "urn:x-nmos:control:sr-ctrl/v1.1", "href": format!("{}/x-nmos/connection/v1.1/", base()), "authorization": false}],
        }))
    }

    fn source(&self, f: &ConsoleFlow) -> Value {
        stamped(json!({
            "id": console_id("source", &f.id), "label": f.label, "description": format!("MXL flow {}", f.id),
            "tags": {"urn:x-wbs:mxl-flow": [f.id]}, "caps": {}, "device_id": Self::device_id(), "parents": [], "clock_name": "clk0",
            "format": "urn:x-nmos:format:audio", "channels": (1..=f.channels).map(|c| json!({"label": format!("CH {c}")})).collect::<Vec<_>>(),
        }))
    }

    fn flow(&self, f: &ConsoleFlow) -> Value {
        stamped(json!({
            "id": console_id("flow", &f.id), "label": f.label, "description": format!("MXL flow {}", f.id),
            "tags": {"urn:x-wbs:mxl-flow": [f.id]}, "source_id": console_id("source", &f.id), "device_id": Self::device_id(), "parents": [],
            "format": "urn:x-nmos:format:audio", "media_type": "audio/L24", "sample_rate": {"numerator": 48000}, "bit_depth": 24,
        }))
    }

    fn sender(&self, f: &ConsoleFlow) -> Value {
        stamped(json!({
            "id": console_id("sender", &f.id), "label": f.label, "description": format!("MXL flow {}", f.id),
            "tags": {"urn:x-wbs:mxl-flow": [f.id]}, "flow_id": console_id("flow", &f.id), "transport": MXL_TRANSPORT,
            "device_id": Self::device_id(), "manifest_href": null,
            "interface_bindings": iface_cached().map(|(n, _)| vec![n]).unwrap_or_default(), "subscription": {"receiver_id": null, "active": true},
        }))
    }

    fn receiver(&self, d: &ConsoleDest) -> Value {
        stamped(json!({
            "id": console_id("receiver", &d.flow), "label": d.label, "description": format!("router destination {}", d.flow),
            "tags": {"urn:x-wbs:mxl-flow": [d.flow], "urn:x-wbs:sums": d.inputs},
            "format": "urn:x-nmos:format:audio", "caps": {"media_types": ["audio/L24"]}, "device_id": Self::device_id(), "transport": MXL_TRANSPORT,
            "interface_bindings": iface_cached().map(|(n, _)| vec![n]).unwrap_or_default(),
            "subscription": {"sender_id": d.inputs.first().map(|i| console_id("sender", i)), "active": !d.inputs.is_empty()},
        }))
    }
}

/// Registers the node with the best registry heard, keeps it in step and heartbeats; with no
/// registry the node is advertised peer to peer instead.
fn registrar() {
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(3)).build();
    // id -> (type, version) as registered
    let mut sent: HashMap<String, (&'static str, String)> = HashMap::new();
    let mut current: Option<String> = None;
    let mut failed: HashMap<String, Instant> = HashMap::new();
    let mut last_hb = Instant::now() - HEARTBEAT;
    // Peer to peer only after a while with no registry (none may have answered yet)
    let mut no_registry_since: Option<Instant> = None;
    let order = |t: &str| ["receiver", "sender", "flow", "source", "device", "node"].iter().position(|x| *x == t).unwrap_or(9);
    let mut retry_now = false;
    loop {
        if !std::mem::take(&mut retry_now) {
            std::thread::sleep(Duration::from_millis(500));
        }
        let on = crate::nmos_on();
        let con = console();
        let quitting = wbs_common::is_shutting_down();
        // Nothing on NMOS, quitting, or quiet (the install profile): leave the registry, stop advertising
        if (on.is_empty() && con.is_empty()) || quitting || crate::announce_off() {
            if let Some(url) = current.take() {
                let _ = agent.delete(&format!("{url}/x-nmos/registration/v1.3/resource/nodes/{}", node_id())).call();
                wbs_log::info("Discovery", &format!("NMOS node left {url}"));
            }
            sent.clear();
            *REGISTERED.lock().unwrap() = None;
            if let Ok(mut m) = NODE_MDNS.lock() {
                advertise(false, &mut m);
            }
            if quitting {
                return;
            }
            continue;
        }
        if current.is_none() {
            let mut regs: Vec<Registry> = registries().lock().unwrap().values().cloned().collect();
            // Down the list by priority: a failed registry waits until every one has been tried
            if !regs.is_empty() && regs.iter().all(|r| failed.contains_key(&r.url)) {
                failed.clear();
            }
            regs.retain(|r| !failed.contains_key(&r.url));
            regs.sort_by_key(|r| r.pri);
            if let Some(r) = regs.first() {
                // Failing over keeps what was registered: registries share their state, so the
                // new one gets a heartbeat first, and everything again only if it answers 404
                current = Some(r.url.clone());
                last_hb = Instant::now() - HEARTBEAT;
            }
        }
        let Some(url) = current.clone() else {
            // Peer to peer, once no registry has been heard for 5 s
            *REGISTERED.lock().unwrap() = None;
            let since = *no_registry_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= Duration::from_secs(5) {
                if let Ok(mut m) = NODE_MDNS.lock() {
                    advertise(true, &mut m);
                }
            }
            continue;
        };
        no_registry_since = None;
        // A registry: v1.3 nodes do not advertise themselves
        if let Ok(mut m) = NODE_MDNS.lock() {
            advertise(false, &mut m);
        }
        let base = format!("{url}/x-nmos/registration/v1.3");
        let mut ok = true;
        // After a fail-over, heartbeat first: 404 means this registry does not know the node
        if !sent.is_empty() && last_hb.elapsed() >= HEARTBEAT {
            last_hb = Instant::now();
            match agent.post(&format!("{base}/health/nodes/{}", node_id())).send_bytes(&[]) {
                Ok(_) => {}
                Err(ureq::Error::Status(404, _)) => sent.clear(),
                Err(e) => {
                    wbs_log::warn("Discovery", &format!("NMOS heartbeat to {url}: {e}"));
                    ok = false;
                }
            }
        }
        let want = resources(&on, &con);
        for (t, id, ver, data) in want.iter().filter(|_| ok) {
            if sent.get(id).map(|(_, v)| v == ver).unwrap_or(false) {
                continue;
            }
            let fresh = *t == "node" && sent.is_empty();
            #[allow(clippy::result_large_err)] // ureq's own Error
            let post = || agent.post(&format!("{base}/resource")).set("Content-Type", "application/json").send_string(&json!({"type": t, "data": data}).to_string());
            let mut r = post();
            // 200 (not 201) on a first registration: the registry still holds an old copy of
            // this node. Delete it and register again.
            if fresh && matches!(&r, Ok(resp) if resp.status() == 200) {
                let _ = agent.delete(&format!("{base}/resource/nodes/{id}")).call();
                r = post();
            }
            match r {
                Ok(_) => {
                    sent.insert(id.clone(), (*t, ver.clone()));
                }
                Err(e) => {
                    wbs_log::warn("Discovery", &format!("NMOS register {t} at {url}: {e}"));
                    ok = false;
                    break;
                }
            }
        }
        // What went: deleted, children first
        if ok {
            let mut gone: Vec<(String, &'static str)> =
                sent.iter().filter(|(id, _)| !want.iter().any(|w| &w.1 == *id)).map(|(id, (t, _))| (id.clone(), *t)).collect();
            gone.sort_by_key(|(_, t)| order(t));
            for (id, t) in gone {
                let _ = agent.delete(&format!("{base}/resource/{t}s/{id}")).call();
                sent.remove(&id);
            }
        }
        if ok && last_hb.elapsed() >= HEARTBEAT {
            last_hb = Instant::now();
            // Content-Length: 0 and no Content-Type, as the Registration API wants
            match agent.post(&format!("{base}/health/nodes/{}", node_id())).send_bytes(&[]) {
                Ok(_) => {}
                Err(ureq::Error::Status(404, _)) => sent.clear(), // forgotten: register again
                Err(e) => {
                    wbs_log::warn("Discovery", &format!("NMOS heartbeat to {url}: {e}"));
                    ok = false;
                }
            }
        }
        if ok {
            // Registered and heard: the list starts from the top again next time
            failed.clear();
            if REGISTERED.lock().unwrap().as_deref() != Some(url.as_str()) {
                wbs_log::info("Discovery", &format!("NMOS node registered with {url}"));
            }
            *REGISTERED.lock().unwrap() = Some(url.clone());
            // Registered: v1.3 nodes do not advertise themselves
            if let Ok(mut m) = NODE_MDNS.lock() {
                advertise(false, &mut m);
            }
        } else {
            failed.insert(url.clone(), Instant::now());
            current = None;
            *REGISTERED.lock().unwrap() = None;
            retry_now = true; // the next registry at once
        }
    }
}

/// Bonjour record of the node (peer-to-peer mode).
pub fn advertise(on: bool, mdns: &mut Option<String>) {
    let Some(d) = crate::mdns() else { return };
    if on && mdns.is_none() {
        let Some(p) = serving() else { return };
        let props = [("api_proto", "http"), ("api_ver", "v1.3"), ("api_auth", "false"), ("pri", "100")];
        let name = format!("Ward-Beck Tap {}", crate::host_name());
        if let Ok(info) = mdns_sd::ServiceInfo::new(NODE_TYPE, &name, &crate::mdns_host(), host().to_string(), p, &props[..]) {
            let full = info.get_fullname().to_string();
            if d.register(info).is_ok() {
                *mdns = Some(full);
            }
        }
    } else if !on {
        if let Some(full) = mdns.take() {
            if let Ok(rx) = d.unregister(&full) {
                let _ = rx.recv_timeout(Duration::from_millis(500));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w() -> Wrapped {
        Wrapped {
            id: "w1".into(), name: "Truck".into(), from: "sdp".into(), rtsp_source: None,
            sdp: "v=0\r\no=- 1 1 IN IP4 10.0.0.9\r\ns=Truck\r\nt=0 0\r\nm=audio 5004 RTP/AVP 97\r\nc=IN IP4 239.1.2.3/32\r\na=rtpmap:97 L24/48000/8\r\n".into(),
            sap: false, ravenna: false, nmos: true, nmos_at: 1.5, auto: false, version: 0, mdns: None, sap_sent: false, dup: None, error: None,
            dist: None,
        }
    }

    #[test]
    fn uuids_are_stable_and_valid() {
        let a = uuid("x");
        assert_eq!(a, uuid("x"));
        assert_ne!(a, uuid("y"));
        assert_eq!(a.len(), 36);
        assert_eq!(&a[14..15], "5");
        assert!(matches!(&a[19..20], "8" | "9" | "a" | "b"));
    }

    #[test]
    fn node_api_lists_the_wrapped_stream() {
        let on = vec![w()];
        let (src, fl, snd) = ids(&on[0]);
        let Some(Answer::Json(s)) = answer("/x-nmos/node/v1.3/senders/", &on) else { panic!() };
        assert_eq!(s[0]["id"], snd.as_str());
        assert_eq!(s[0]["flow_id"], fl.as_str());
        assert_eq!(s[0]["transport"], "urn:x-nmos:transport:rtp.mcast");
        assert!(s[0]["manifest_href"].as_str().unwrap().ends_with(&format!("/single/senders/{snd}/transportfile")));
        let Some(Answer::Json(f)) = answer(&format!("/x-nmos/node/v1.3/flows/{fl}"), &on) else { panic!() };
        assert_eq!((f["media_type"].as_str(), f["sample_rate"]["numerator"].as_u64(), f["source_id"].as_str()), (Some("audio/L24"), Some(48000), Some(src.as_str())));
        let Some(Answer::Json(so)) = answer(&format!("/x-nmos/node/v1.3/sources/{src}"), &on) else { panic!() };
        assert_eq!(so["channels"].as_array().unwrap().len(), 8);
        let Some(Answer::Sdp(t)) = answer(&format!("/x-nmos/connection/v1.1/single/senders/{snd}/transportfile"), &on) else { panic!() };
        assert!(t.contains("s=Truck"));
        let Some(Answer::Json(a)) = answer(&format!("/x-nmos/connection/v1.1/single/senders/{snd}/active"), &on) else { panic!() };
        assert_eq!(a["transport_params"][0]["destination_ip"], "239.1.2.3");
        assert_eq!(a["transport_params"][0]["source_ip"], "10.0.0.9");
        assert!(answer("/x-nmos/node/v1.3/senders/nope", &on).is_none());
        let Some(Answer::Json(d)) = answer("/x-nmos/node/v1.3/devices", &on) else { panic!() };
        assert_eq!(d[0]["senders"][0], snd.as_str());
    }
}
