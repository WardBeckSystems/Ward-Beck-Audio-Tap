// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The NMOS node: a small AMWA IS-04 Node API (v1.3) and the IS-05 Connection API (v1.1): the transport files of
//! the senders, and a writable `staged` for the network receivers RX 1-16 (Tap #12). It is on its own port (WBS_NMOS_PORT, 9012) on each interface, so that controllers on the network can
//! reach it while the Tap's own API stays on loopback.
//!
//! Why a separate file: the NMOS node is one job, apart from SAP and Bonjour. lib.rs, wrap.rs and plugin.rs start
//! it (`serving`) and read its state (`live`, `mode`, `ids`).
//!
//! Each wrapped stream on NMOS is one source, one flow and one sender (rtp.mcast) of the node's one device
//! ("Discovery"). The sender's manifest_href is its SDP (IS-05 transportfile). The ids are stable: they come from the
//! host and the wrap's id.
//!
//! The network receivers RX 1-16 are a third device, "Receivers" (nmos/rx.rs). Only they take a write: IS-05 PATCH of
//! their `staged`, in the `full` and `lab` profiles only, each PATCH logged with the peer's address. All else is read
//! only (405).
//!
//! The console (user, 2026-12-10: "each module is a receiver and each is a transmitter") is a second device
//! (nmos/console.rs). The node is up from the start, so the console is on NMOS without a wrap.
//!
//! The registrar (nmos/registrar.rs) registers the node with a registry, or advertises it peer to peer.
//!
//! Other files:
//! - nmos/console.rs: the console device (each MXL flow a sender, each ROUTER destination a receiver).
//! - nmos/registrar.rs: the registries, the registrar and the node's Bonjour record.
//! - nmos/rx.rs: the receivers device and the IS-05 PATCH that connects a receiver.

mod console;
mod registrar;
mod rx;

use serde_json::{json, Value};
use std::net::Ipv4Addr;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use crate::{sdp, Wrapped};
use console::{console, console_recent, Console, MXL_TRANSPORT};
pub use registrar::advertise;
use registrar::{browse_registries, registrar};
use rx::{receivers, Rx};

/// The Bonjour type of an NMOS node. Why: the node advertises itself with it in peer-to-peer mode.
pub const NODE_TYPE: &str = "_nmos-node._tcp.local.";
/// The Bonjour types of an NMOS registry (the current one and the old one). Why: the registrar browses both.
const REGISTRY_TYPES: [&str; 2] = ["_nmos-register._tcp.local.", "_nmos-registration._tcp.local."];
/// The time between two heartbeats to the registry. Why: IS-04 gives 5 s; a registry forgets a silent node.
const HEARTBEAT: Duration = Duration::from_secs(5);

/// Gives the port of the NMOS node: WBS_NMOS_PORT, default 9012.
///
/// Why: the server binds it, and the node's API and its Bonjour record give it.
pub fn port() -> u16 {
    std::env::var("WBS_NMOS_PORT").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(9012)
}

/// Gives a stable UUID (in the version 5 layout) from a name.
///
/// Why: the NMOS ids must stay the same after a restart, so that a controller keeps its routes.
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

/// Gives an NMOS version from a time in s: "<seconds>:<nanoseconds>".
///
/// Why: each NMOS resource has a version. A new version tells a controller that the resource changed.
fn version(t: f64) -> String {
    format!("{}:{}", t.trunc() as u64, ((t.fract()) * 1e9) as u64)
}

/// Gives the host address. Why: the node's API endpoints and its href give it.
fn host() -> Ipv4Addr {
    wbs_net::host_v4()
}

/// Gives the base URL of the node ("http://<host>:<port>"). Why: the hrefs of the resources start with it.
fn base() -> String {
    format!("http://{}:{}", host(), port())
}

/// Gives the interface of the host address and its MAC ("aa-bb-cc-dd-ee-ff"). Linux only.
///
/// Why: the node's interfaces and the senders' interface_bindings give them.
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

/// Gives the interface and MAC, read one time. Why: `ip` is a slow command, and the answer does not change.
fn iface_cached() -> Option<(String, Option<String>)> {
    static I: OnceLock<Option<(String, Option<String>)>> = OnceLock::new();
    I.get_or_init(iface).clone()
}

/// Gives the node's id. Why: each resource of the node points at it.
fn node_id() -> String {
    uuid(&format!("wbs-tap-node:{}", crate::host_name()))
}

/// Gives the id of the "Discovery" device. Why: the wrapped streams' resources point at it.
fn device_id() -> String {
    uuid(&format!("wbs-tap-device:{}", crate::host_name()))
}

/// Gives the (source, flow, sender) ids of a wrapped stream.
///
/// Why: the node's resources and the DISCOVERY tab (`nmos_sender`) use the same ids.
pub fn ids(w: &Wrapped) -> (String, String, String) {
    let k = format!("{}:{}", crate::host_name(), w.id);
    (uuid(&format!("source:{k}")), uuid(&format!("flow:{k}")), uuid(&format!("sender:{k}")))
}

/// Gives the time of the first call. Why: the node's version is never older than the start of the Tap.
fn started() -> f64 {
    static T: OnceLock<f64> = OnceLock::new();
    *T.get_or_init(wbs_common::now_f64)
}

/// Gives the node resource. Its version is the newest change of a stream on NMOS.
///
/// Why: GET /x-nmos/node/v1.3/self and the registration give it.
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

/// Gives the "Discovery" device, with a sender for each wrapped stream on NMOS.
///
/// Why: IS-04 needs a device for each sender.
fn device(on: &[Wrapped]) -> Value {
    let v = on.iter().map(|w| w.nmos_at).fold(started(), f64::max);
    json!({
        "id": device_id(), "version": version(v), "label": "Discovery", "description": "Wrapped streams (pseudo devices)",
        "tags": {}, "type": "urn:x-nmos:device:generic", "node_id": node_id(),
        "senders": on.iter().map(|w| ids(w).2).collect::<Vec<_>>(), "receivers": [],
        "controls": [{"type": "urn:x-nmos:control:sr-ctrl/v1.1", "href": format!("{}/x-nmos/connection/v1.1/", base()), "authorization": false}],
    })
}

/// Gives the source resource of a wrapped stream (audio, one channel entry for each channel).
///
/// Why: IS-04 needs a source for each flow.
fn source(w: &Wrapped) -> Value {
    let f = sdp::facts(&w.sdp);
    let n = f.channels.unwrap_or(2);
    json!({
        "id": ids(w).0, "version": version(w.nmos_at), "label": w.name, "description": format!("wrapped from {}", w.from),
        "tags": {}, "caps": {}, "device_id": device_id(), "parents": [], "clock_name": "clk0",
        "format": "urn:x-nmos:format:audio", "channels": (1..=n).map(|c| json!({"label": format!("CH {c}")})).collect::<Vec<_>>(),
    })
}

/// Gives the flow resource of a wrapped stream (encoding, rate and bit depth from its SDP).
///
/// Why: IS-04 needs a flow for each sender.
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

/// Gives the sender resource of a wrapped stream (rtp.mcast, its SDP as the manifest).
///
/// Why: a controller routes a receiver to the stream through this sender.
fn sender(w: &Wrapped) -> Value {
    let (_, fl, s) = ids(w);
    json!({
        "id": s, "version": version(w.nmos_at), "label": w.name, "description": format!("wrapped from {}", w.from),
        "tags": {}, "flow_id": fl, "transport": "urn:x-nmos:transport:rtp.mcast", "device_id": device_id(),
        "manifest_href": format!("{}/x-nmos/connection/v1.1/single/senders/{s}/transportfile", base()),
        "interface_bindings": iface_cached().map(|(n, _)| vec![n]).unwrap_or_default(), "subscription": {"receiver_id": null, "active": true},
    })
}

/// Gives the IS-05 transport parameters of a wrapped stream (source address, group, port).
///
/// Why: the IS-05 staged and active answers give them.
fn transport_params(w: &Wrapped) -> Value {
    let f = sdp::facts(&w.sdp);
    json!([{"source_ip": sdp::field(&w.sdp, "o").and_then(|o| o.split_whitespace().nth(5)).unwrap_or(""),
            "destination_ip": f.group, "destination_port": f.port, "source_port": f.port, "rtp_enabled": true}])
}

/// What a GET path gives: JSON, or an SDP text. (`answer` gives None for a 404.)
///
/// Why: the server sends each kind with its own Content-Type.
pub enum Answer {
    Json(Value),
    Sdp(String),
}

/// Gives the answer of the node for a GET `path`: the IS-04 and IS-05 resources of the wrapped streams on NMOS, of
/// the console and of the receivers. None: 404.
///
/// Why: the server answers each request with it.
pub fn answer(path: &str, on: &[Wrapped]) -> Option<Answer> {
    answer_with(path, on, &receivers(wbs_plugin::services::receivers()))
}

/// Gives the answer of `answer` with the receivers `rx`. Why: a test gives its own receivers.
fn answer_with(path: &str, on: &[Wrapped], rx: &Rx) -> Option<Answer> {
    let p = path.split('?').next().unwrap_or("").trim_end_matches('/');
    let list = |v: &[&str]| Some(Answer::Json(json!(v.iter().map(|s| format!("{s}/")).collect::<Vec<_>>())));
    let find = |id: &str, f: &dyn Fn(&Wrapped) -> String| on.iter().find(|w| f(w) == id);
    let all = || resources(on, &console_recent(), rx);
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
                if let Some(v) = rx.answer(id, what) {
                    return Some(Answer::Json(v));
                }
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
                // A console sender has no transport file (MXL is shared memory).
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

/// Starts the NMOS server, its registrar and its registry browsers on the first call while announcing is allowed.
/// It gives the port. None: quiet (the install profile or a dry run), or the port is taken.
///
/// Why: the node must not open a port on a Tap that announces nothing. The server is read only (405 for a write),
/// except the PATCH of a receiver's `staged` (`write`).
pub fn serving() -> Option<u16> {
    static S: OnceLock<Option<u16>> = OnceLock::new();
    if crate::announce_off() && S.get().is_none() {
        return None;
    }
    *S.get_or_init(|| {
        let p = port();
        // every interface only where the profile's firewall opens :9012 (linux/tap-ports.tsv, Tap #83)
        match tiny_http::Server::http((wbs_common::profile::bind_ip("nmos-node", Some("WBS_DISCOVERY_LIVE")), p)) {
            Ok(srv) => {
                std::thread::Builder::new()
                    .name("discovery-nmos".into())
                    .spawn(move || {
                        for mut req in srv.incoming_requests() {
                            let on = crate::nmos_on();
                            let err = |code: u16, msg: &str| {
                                tiny_http::Response::from_string(json!({"code": code, "error": msg, "debug": null}).to_string())
                                    .with_status_code(code)
                                    .with_header(tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap())
                            };
                            let reply = if *req.method() == tiny_http::Method::Options {
                                tiny_http::Response::from_string("").with_status_code(200)
                                    .with_header(tiny_http::Header::from_bytes("Access-Control-Allow-Methods", "GET, PATCH, OPTIONS").unwrap())
                                    .with_header(tiny_http::Header::from_bytes("Access-Control-Allow-Headers", "Content-Type").unwrap())
                            } else if *req.method() == tiny_http::Method::Patch {
                                let mut body = String::new();
                                let _ = std::io::Read::read_to_string(req.as_reader(), &mut body);
                                let peer = req.remote_addr().map(|a| a.to_string()).unwrap_or_else(|| "?".into());
                                let hdr = |name: &'static str| req.headers().iter().find(|h| h.field.equiv(name)).map(|h| h.value.as_str());
                                match write(req.url(), &body, &peer, hdr("Origin"), hdr("Host")) {
                                    Ok(v) => tiny_http::Response::from_string(v.to_string())
                                        .with_header(tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap()),
                                    Err((code, msg)) => err(code, &msg),
                                }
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
                wbs_log::info("Discovery", &format!("NMOS node on :{p} (IS-04 v1.3, IS-05 v1.1; RX 1-16 writable in full and lab)"));
                std::thread::Builder::new().name("disc-nmos-reg".into()).spawn(registrar).ok();
                for ty in REGISTRY_TYPES {
                    std::thread::Builder::new().name("disc-nmos-regs".into()).spawn(move || browse_registries(ty)).ok();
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

/// Serves a PATCH from the peer `peer`: only a receiver's `staged`, and only in the `full` and `lab` profiles. Each
/// PATCH is logged with the peer and the result.
///
/// Why: a writable IS-05 is a control path from the network; the profile keeps it shut on a listening Tap. A web page
/// that is not known may read the node, as IS-04 and IS-05 require, and not write (wbs_common::guard, "The node ports").
fn write(path: &str, body: &str, peer: &str, origin: Option<&str>, host: Option<&str>) -> Result<Value, (u16, String)> {
    use wbs_common::guard;
    let prof = wbs_common::profile::current();
    let r = if !guard::node_may_write(origin, host, guard::policy()) {
        Err((403, format!("the web page {} may not write (WBS_ALLOW_ORIGINS)", origin.unwrap_or("?"))))
    } else if rx::writable(prof) {
        let svc = wbs_plugin::services::receivers();
        rx::patch(&receivers(svc), path, body, svc)
    } else {
        Err((403, format!("profile {}: the receivers are read only from the network (full or lab only)", prof.name())))
    };
    let what = match &r {
        Ok(v) => format!("ok, sender {}, {}", v["sender_id"], v["activation"]["mode"]),
        Err((c, m)) => format!("{c} {m}"),
    };
    wbs_log::info("Discovery", &format!("NMOS PATCH {path} from {peer}: {what}"));
    r
}

/// The node's Bonjour record (peer-to-peer mode only). Why: `stop_all` and the registrar remove it.
pub(crate) static NODE_MDNS: Mutex<Option<String>> = Mutex::new(None);
/// The registry that the node is registered with ("http://ip:port"), if any. Why: `live` and `mode` read it.
static REGISTERED: Mutex<Option<String>> = Mutex::new(None);

/// Tells if the node is on NMOS now: registered with a registry, or advertised peer to peer.
///
/// Why: the DISCOVERY tab and the devices show if the streams are on NMOS.
pub fn live() -> bool {
    REGISTERED.lock().map(|r| r.is_some()).unwrap_or(false) || NODE_MDNS.lock().map(|m| m.is_some()).unwrap_or(false)
}

/// Gives {"mode": "registered" | "peer-to-peer" | null, "registry": url}.
///
/// Why: the DISCOVERY tab shows how the node is on NMOS.
pub fn mode() -> Value {
    let reg = REGISTERED.lock().ok().and_then(|r| r.clone());
    let peer = NODE_MDNS.lock().map(|m| m.is_some()).unwrap_or(false);
    json!({"mode": if reg.is_some() { Some("registered") } else if peer { Some("peer-to-peer") } else { None }, "registry": reg})
}

/// Gives each resource of the node in the registration order: (type, id, version, data).
///
/// Why: the registrar registers them in this order (parents first). `answer` lists them by type.
fn resources(on: &[Wrapped], c: &Console, rx: &Rx) -> Vec<(&'static str, String, String, Value)> {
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
    if !rx.is_empty() {
        push("device", rx.device());
        for s in &rx.slots {
            push("receiver", rx.receiver(s));
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn w() -> Wrapped {
        Wrapped {
            id: "w1".into(), name: "Truck".into(), from: "sdp".into(), rtsp_source: None,
            sdp: "v=0\r\no=- 1 1 IN IP4 10.0.0.9\r\ns=Truck\r\nt=0 0\r\nm=audio 5004 RTP/AVP 97\r\nc=IN IP4 239.1.2.3/32\r\na=rtpmap:97 L24/48000/8\r\n".into(),
            sap: false, ravenna: false, nmos: true, nmos_at: 1.5, auto: false, version: 0, mdns: None, sap_sent: false, double: None, error: None,
            distribution_owner: None,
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

    /// The PATCH of a foreign page stops before the receivers; the one of a program goes on to them (no such path: 404).
    #[test]
    fn a_foreign_page_does_not_write() {
        let host = Some("192.168.1.5:9012");
        let w = |o| write("/x-nmos/connection/v1.1/single/receivers/none/staged", "{}", "test", o, host).unwrap_err();
        assert!(w(Some("https://evil.example")).1.contains("may not write"));
        for o in [None, Some("https://xtm.wbsps.ca")] {
            assert!(!w(o).1.contains("may not write"), "{o:?}");
        }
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

    /// A receivers service that keeps each connect, for the tests. Why: the PATCH must reach the service.
    #[derive(Default)]
    struct Mock {
        calls: Mutex<Vec<(String, Option<String>, String)>>,
    }

    impl wbs_plugin::services::Receivers for Mock {
        /// Gives rx1 and rx2 as the last connect left them. Why: the node reads the receivers from the status.
        fn receivers_status(&self) -> Value {
            let calls = self.calls.lock().unwrap();
            let st = |n: &str| {
                let last = calls.iter().rev().find(|c| c.0 == n);
                match last.and_then(|c| c.1.clone()) {
                    Some(r) => json!({"active": true, "point": {"ref": r}}),
                    None => json!({"active": false, "point": null}),
                }
            };
            json!({"network": st("network"), "rx2": st("rx2"), "rx1": st("rx1")})
        }
        fn connect(&self, slot: &str, reference: Option<&str>, label: &str) -> Result<(), String> {
            self.calls.lock().unwrap().push((slot.into(), reference.map(str::to_string), label.into()));
            Ok(())
        }
    }

    /// The IS-05 PATCH of rx1's staged with activate_immediate passes the SDP to the receivers service, and active,
    /// the IS-04 receiver and its subscription follow. Scheduled activations give 501; other paths are refused.
    #[test]
    fn patch_connects_a_receiver() {
        let m = Mock::default();
        let rx = receivers(&m);
        assert_eq!(rx.slots.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(), ["rx1", "rx2"]);
        let id = rx::receiver_id("rx1");
        let Some(Answer::Json(list)) = answer_with("/x-nmos/node/v1.3/receivers", &[], &rx) else { panic!() };
        let r1 = list.as_array().unwrap().iter().find(|r| r["id"] == id.as_str()).expect("rx1 on IS-04");
        assert_eq!((r1["transport"].as_str(), r1["label"].as_str()), (Some(rx::RTP), Some("RX 1")));
        assert_eq!(r1["subscription"]["active"], false);

        let staged = format!("/x-nmos/connection/v1.1/single/receivers/{id}/staged");
        let sdp = w().sdp;
        let sender = "6c1f0c34-0000-5000-8000-000000000001";
        // Stage only: nothing is connected.
        let v = rx::patch(&rx, &staged, &json!({"sender_id": sender, "master_enable": true, "transport_file": {"data": sdp, "type": "application/sdp"}}).to_string(), &m).unwrap();
        assert_eq!(v["sender_id"], sender);
        assert!(m.calls.lock().unwrap().is_empty());
        let e = rx::patch(&rx, &staged, r#"{"activation": {"mode": "activate_scheduled_relative", "requested_time": "1:0"}}"#, &m).unwrap_err();
        assert_eq!(e.0, 501);
        // Activate now: the receivers service gets the SDP.
        let v = rx::patch(&rx, &staged, r#"{"activation": {"mode": "activate_immediate"}}"#, &m).unwrap();
        assert_eq!(v["activation"]["mode"], "activate_immediate");
        assert!(v["activation"]["activation_time"].is_string());
        assert_eq!(m.calls.lock().unwrap().as_slice(), [("rx1".to_string(), Some(sdp.clone()), "NMOS Truck".to_string())]);
        // The receiver now takes the stream: active, staged and the IS-04 subscription follow.
        let rx = receivers(&m);
        let Some(Answer::Json(a)) = answer_with(&format!("/x-nmos/connection/v1.1/single/receivers/{id}/active"), &[], &rx) else { panic!() };
        assert_eq!((a["sender_id"].as_str(), a["master_enable"].as_bool()), (Some(sender), Some(true)));
        assert_eq!(a["transport_file"]["data"], sdp.as_str());
        assert!(a.get("urn:x-wbs:reference").is_none());
        let Some(Answer::Json(st)) = answer_with(&staged, &[], &rx) else { panic!() };
        assert_eq!(st["activation"]["mode"], Value::Null);
        let Some(Answer::Json(r)) = answer_with(&format!("/x-nmos/node/v1.3/receivers/{id}"), &[], &rx) else { panic!() };
        assert_eq!((r["subscription"]["sender_id"].as_str(), r["subscription"]["active"].as_bool()), (Some(sender), Some(true)));
        // master_enable false stops it.
        rx::patch(&rx, &staged, r#"{"master_enable": false, "activation": {"mode": "activate_immediate"}}"#, &m).unwrap();
        assert_eq!(m.calls.lock().unwrap().last().unwrap().1, None);
        // Refused: another path, an unknown receiver, a bad body.
        assert_eq!(rx::patch(&rx, &format!("/x-nmos/connection/v1.1/single/receivers/{id}/active"), "{}", &m).unwrap_err().0, 405);
        assert_eq!(rx::patch(&rx, "/x-nmos/connection/v1.1/single/receivers/nope/staged", "{}", &m).unwrap_err().0, 404);
        assert_eq!(rx::patch(&rx, &staged, "[]", &m).unwrap_err().0, 400);
    }

    /// Only full and lab take a PATCH from the network.
    #[test]
    fn only_full_and_lab_write() {
        use wbs_common::profile::Profile;
        assert_eq!(Profile::ALL.iter().filter(|p| rx::writable(**p)).collect::<Vec<_>>(), [&Profile::Full, &Profile::Lab]);
    }
}
