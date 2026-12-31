// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The NMOS (Networked Media Open Specifications) node: a small AMWA (Advanced Media Workflow Association) IS-04 Node API (Application Programming Interface) (v1.3) and the IS-05 Connection API (v1.1): the transport files of
//! the senders, and a writable `staged` for the network receivers 1 to 16 (`RX 1` to `RX 16` on the face) (Tap #12). It is on its own port (WBS_NMOS_PORT, 9012) on each interface, so that controllers on the network can
//! reach it while the Tap's own API stays on loopback.
//!
//! Why a separate file: the NMOS node is one job, apart from SAP (Session Announcement Protocol) and Bonjour. lib.rs, wrap.rs and plugin.rs start
//! it (`serving`) and read its state (`live`, `mode`, `ids`).
//!
//! Each wrapped stream on NMOS is one source, one flow and one sender (rtp.mcast) of the node's one device
//! ("Discovery"). The sender's manifest_href is its SDP (Session Description Protocol) (IS-05 transportfile). The ids are stable: they come from the
//! host and the wrap's id.
//!
//! The network receivers 1 to 16 (`RX 1` to `RX 16` on the face) are a third device, "Receivers" (nmos/receiver_device.rs). Only they take a write: IS-05 PATCH of
//! their `staged`, in the `full` and `lab` profiles only, each PATCH logged with the peer's address. All else is read
//! only (405).
//!
//! The console (user, 2026-12-10: "each module is a receiver and each is a transmitter") is a second device
//! (nmos/console.rs). The node is up from the start, so the console is on NMOS without a wrap.
//!
//! The registrar (nmos/registrar.rs) registers the node with a registry, or advertises it peer to peer.
//!
//! Other files:
//! - nmos/console.rs: the console device (each MXL (Media eXchange Layer) flow a sender, each ROUTER destination a receiver).
//! - nmos/registrar.rs: the registries, the registrar and the node's Bonjour record.
//! - nmos/receiver_device.rs: the receivers device and the IS-05 PATCH that connects a receiver.

mod console;
mod registrar;
mod receiver_device;

use serde_json::{json, Value};
use std::net::Ipv4Addr;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use crate::{sdp, Wrapped};
use console::{console, console_recent, Console, MXL_TRANSPORT};
pub use registrar::advertise;
use registrar::{browse_registries, registrar};
use receiver_device::{receivers, ReceiverDevice};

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
    std::env::var("WBS_NMOS_PORT").ok().and_then(|value| value.trim().parse().ok()).unwrap_or(9012)
}

/// Gives a stable UUID (Universally Unique Identifier) (in the version 5 layout) from a name.
///
/// Why: the NMOS ids must stay the same after a restart, so that a controller keeps its routes.
pub fn uuid(name: &str) -> String {
    let hash_with_seed = |seed: u64| name.bytes().fold(seed, |hash, byte| (hash ^ byte as u64).wrapping_mul(0x0100_0000_01b3));
    let (first_hash, second_hash) = (hash_with_seed(0xcbf2_9ce4_8422_2325), hash_with_seed(0x8422_2325_cbf2_9ce4 ^ 0x5bd1_e995));
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&first_hash.to_be_bytes());
    bytes[8..].copy_from_slice(&second_hash.to_be_bytes());
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let hexadecimal: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &hexadecimal[0..8], &hexadecimal[8..12], &hexadecimal[12..16], &hexadecimal[16..20], &hexadecimal[20..32])
}

/// Gives an NMOS version from a time in s: "<seconds>:<nanoseconds>".
///
/// Why: each NMOS resource has a version. A new version tells a controller that the resource changed.
fn version(seconds: f64) -> String {
    format!("{}:{}", seconds.trunc() as u64, ((seconds.fract()) * 1e9) as u64)
}

/// Gives the host address. Why: the node's API endpoints and its href give it.
fn host() -> Ipv4Addr {
    wbs_net::host_ip_version_4()
}

/// Gives the base URL (Uniform Resource Locator) of the node ("http://<host>:<port>"). Why: the hrefs of the resources start with it.
fn base() -> String {
    format!("http://{}:{}", host(), port())
}

/// Gives the interface of the host address and its MAC ("aa-bb-cc-dd-ee-ff"). Linux only.
///
/// Why: the node's interfaces and the senders' interface_bindings give them.
fn interface_and_mac() -> Option<(String, Option<String>)> {
    let address_listing = wbs_common::run_command(&["ip", "-o", "-4", "addr", "show"], Duration::from_secs(3))?;
    let want = host().to_string();
    let name = address_listing.lines().find_map(|line| {
        let words: Vec<&str> = line.split_whitespace().collect();
        let inet_position = words.iter().position(|word| *word == "inet")?;
        (words.get(inet_position + 1)?.split('/').next()? == want).then(|| words.get(1).map(|name| name.trim_end_matches(':').to_string()))?
    })?;
    let mac = std::fs::read_to_string(format!("/sys/class/net/{name}/address")).ok().map(|mac_text| mac_text.trim().replace(':', "-").to_lowercase());
    Some((name, mac))
}

/// Gives the interface and MAC, read one time. Why: `ip` is a slow command, and the answer does not change.
fn interface_and_mac_cached() -> Option<(String, Option<String>)> {
    static INTERFACE_AND_MAC: OnceLock<Option<(String, Option<String>)>> = OnceLock::new();
    INTERFACE_AND_MAC.get_or_init(interface_and_mac).clone()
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
pub fn ids(wrapped: &Wrapped) -> (String, String, String) {
    let key = format!("{}:{}", crate::host_name(), wrapped.id);
    (uuid(&format!("source:{key}")), uuid(&format!("flow:{key}")), uuid(&format!("sender:{key}")))
}

/// Gives the time of the first call. Why: the node's version is never older than the start of the Tap.
fn started() -> f64 {
    static STARTED: OnceLock<f64> = OnceLock::new();
    *STARTED.get_or_init(wbs_common::now_seconds)
}

/// Gives the IS-04 clock of the node from its clock status: internal until a PTP (Precision Time Protocol)
/// grandmaster is heard, then a PTP clock with the grandmaster and the lock.
///
/// Why: a controller and the other nodes read the reference and the lock of this node here (XTM.WBSps.ca#280).
/// `traceable` is false: the Tap does not read that flag from the grandmaster.
fn clock_resource(status: &Value) -> Value {
    match status["grandmaster"].as_str() {
        Some(grandmaster) => json!({"name": "clk0", "ref_type": "ptp", "traceable": false, "version": "IEEE1588-2008", "gmid": grandmaster, "locked": status["locked"] == true}),
        None => json!({"name": "clk0", "ref_type": "internal"}),
    }
}

/// Gives the node's tags: the clock state and the offset from the grandmaster, to 10 microseconds.
///
/// Why: IS-04 has no field for the offset, and the other Taps list it.
fn clock_tags(status: &Value) -> Value {
    let mut tags = serde_json::Map::new();
    if let Some(state) = status["state"].as_str().filter(|_| status["grandmaster"].is_string()) {
        tags.insert("urn:x-wbs:tag:clock-state".into(), json!([state]));
        if let Some(offset) = status["offset_nanoseconds"].as_i64() {
            tags.insert("urn:x-wbs:tag:clock-offset-nanoseconds".into(), json!([(offset / 10_000 * 10_000).to_string()]));
        }
    }
    Value::Object(tags)
}

/// Gives the node resource. Its version is the newest change of a stream on NMOS.
///
/// Why: GET /x-nmos/node/v1.3/self and the registration give it.
fn node(on: &[Wrapped]) -> Value {
    let clock = wbs_plugin::services::aoip().clock_status();
    let version_time = on.iter().map(|wrapped| wrapped.nmos_at).fold(started(), f64::max).max(clock["changed"].as_f64().unwrap_or(0.0));
    json!({
        "id": node_id(), "version": version(version_time), "label": format!("Ward-Beck Tap {}", crate::host_name()),
        "description": "Ward-Beck Audio Tap: its console's flows and routes, and the streams wrapped by Discovery", "tags": clock_tags(&clock),
        "href": format!("{}/", base()), "hostname": crate::host_name(),
        "api": {"versions": ["v1.3"], "endpoints": [{"host": host().to_string(), "port": port(), "protocol": "http", "authorization": false}]},
        "caps": {}, "services": [], "clocks": [clock_resource(&clock)],
        "interfaces": interface_and_mac_cached().map(|(name, mac)| vec![json!({"chassis_id": null, "port_id": mac.unwrap_or_else(|| "00-00-00-00-00-00".into()), "name": name})]).unwrap_or_default(),
    })
}

/// Gives the "Discovery" device, with a sender for each wrapped stream on NMOS.
///
/// Why: IS-04 needs a device for each sender.
fn device(on: &[Wrapped]) -> Value {
    let version_time = on.iter().map(|wrapped_entry| wrapped_entry.nmos_at).fold(started(), f64::max);
    json!({
        "id": device_id(), "version": version(version_time), "label": "Discovery", "description": "Wrapped streams (pseudo devices)",
        "tags": {}, "type": "urn:x-nmos:device:generic", "node_id": node_id(),
        "senders": on.iter().map(|wrapped_entry| ids(wrapped_entry).2).collect::<Vec<_>>(), "receivers": [],
        "controls": [{"type": "urn:x-nmos:control:sr-ctrl/v1.1", "href": format!("{}/x-nmos/connection/v1.1/", base()), "authorization": false}],
    })
}

/// The most channels of a source that the node lists. Why: an AES67 stream has 64 at the most.
const MOST_CHANNELS: u32 = 64;

/// Gives the source resource of a wrapped stream (audio, one channel entry for each channel).
///
/// Why: IS-04 needs a source for each flow.
fn source(wrapped: &Wrapped) -> Value {
    let facts = sdp::facts(&wrapped.sdp);
    // The count comes from a sender on the network, and the list has one entry for each channel.
    let channel_count = facts.channels.unwrap_or(2).min(MOST_CHANNELS);
    json!({
        "id": ids(wrapped).0, "version": version(wrapped.nmos_at), "label": wrapped.name, "description": format!("wrapped from {}", wrapped.from),
        "tags": {}, "caps": {}, "device_id": device_id(), "parents": [], "clock_name": "clk0",
        "format": "urn:x-nmos:format:audio", "channels": (1..=channel_count).map(|channel| json!({"label": format!("CH {channel}")})).collect::<Vec<_>>(),
    })
}

/// Gives the flow resource of a wrapped stream (encoding, rate and bit depth from its SDP).
///
/// Why: IS-04 needs a flow for each sender.
fn flow(wrapped: &Wrapped) -> Value {
    let facts = sdp::facts(&wrapped.sdp);
    let encoding = facts.encoding.unwrap_or_else(|| "L24".into());
    json!({
        "id": ids(wrapped).1, "version": version(wrapped.nmos_at), "label": wrapped.name, "description": format!("wrapped from {}", wrapped.from),
        "tags": {}, "source_id": ids(wrapped).0, "device_id": device_id(), "parents": [],
        "format": "urn:x-nmos:format:audio", "media_type": format!("audio/{encoding}"),
        "sample_rate": {"numerator": facts.sample_rate.unwrap_or(48000)},
        "bit_depth": if encoding.eq_ignore_ascii_case("L16") { 16 } else { 24 },
    })
}

/// Gives the sender resource of a wrapped stream (rtp.mcast, its SDP as the manifest).
///
/// Why: a controller routes a receiver to the stream through this sender.
fn sender(wrapped: &Wrapped) -> Value {
    let (_, flow_id, sender_id) = ids(wrapped);
    json!({
        "id": sender_id, "version": version(wrapped.nmos_at), "label": wrapped.name, "description": format!("wrapped from {}", wrapped.from),
        "tags": {}, "flow_id": flow_id, "transport": "urn:x-nmos:transport:rtp.mcast", "device_id": device_id(),
        "manifest_href": format!("{}/x-nmos/connection/v1.1/single/senders/{sender_id}/transportfile", base()),
        "interface_bindings": interface_and_mac_cached().map(|(name, _)| vec![name]).unwrap_or_default(), "subscription": {"receiver_id": null, "active": true},
    })
}

/// Gives the IS-05 transport parameters of a wrapped stream (source address, group, port).
///
/// Why: the IS-05 staged and active answers give them.
fn transport_parameters(wrapped: &Wrapped) -> Value {
    let facts = sdp::facts(&wrapped.sdp);
    json!([{"source_ip": sdp::field(&wrapped.sdp, "o").and_then(|origin| origin.split_whitespace().nth(5)).unwrap_or(""),
            "destination_ip": facts.group, "destination_port": facts.port, "source_port": facts.port, "rtp_enabled": true}])
}

/// What a GET path gives: JSON (JavaScript Object Notation), or an SDP text. (`answer` gives None for a 404.)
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

/// Gives the answer of `answer` with the receivers `device_receivers`. Why: a test gives its own receivers.
fn answer_with(path: &str, on: &[Wrapped], device_receivers: &ReceiverDevice) -> Option<Answer> {
    let path_only = path.split('?').next().unwrap_or("").trim_end_matches('/');
    let list = |value: &[&str]| Some(Answer::Json(json!(value.iter().map(|name| format!("{name}/")).collect::<Vec<_>>())));
    let find = |id: &str, id_of: &dyn Fn(&Wrapped) -> String| on.iter().find(|wrapped| id_of(wrapped) == id);
    let all = || resources(on, &console_recent(), device_receivers);
    match path_only {
        "" => list(&["x-nmos"]),
        "/x-nmos" => list(&["node", "connection"]),
        "/x-nmos/node" => list(&["v1.3"]),
        "/x-nmos/node/v1.3" => list(&["self", "sources", "flows", "devices", "senders", "receivers"]),
        "/x-nmos/node/v1.3/self" => Some(Answer::Json(node(on))),
        "/x-nmos/node/v1.3/devices" | "/x-nmos/node/v1.3/sources" | "/x-nmos/node/v1.3/flows" | "/x-nmos/node/v1.3/senders"
        | "/x-nmos/node/v1.3/receivers" => {
            let resource_type = path_only.rsplit('/').next()?.trim_end_matches('s');
            Some(Answer::Json(json!(all().iter().filter(|resource| resource.0 == resource_type).map(|resource| resource.3.clone()).collect::<Vec<_>>())))
        }
        "/x-nmos/connection" => list(&["v1.1"]),
        "/x-nmos/connection/v1.1" => list(&["single", "bulk"]),
        "/x-nmos/connection/v1.1/single" => list(&["senders", "receivers"]),
        "/x-nmos/connection/v1.1/single/receivers" | "/x-nmos/connection/v1.1/single/senders" => {
            let resource_type = path_only.rsplit('/').next()?.trim_end_matches('s');
            Some(Answer::Json(json!(all().iter().filter(|resource| resource.0 == resource_type).map(|resource| format!("{}/", resource.1)).collect::<Vec<_>>())))
        }
        _ => {
            if let Some(rest) = path_only.strip_prefix("/x-nmos/node/v1.3/") {
                let (kind, id) = rest.split_once('/')?;
                let resource_type = kind.trim_end_matches('s');
                return all().into_iter().find(|resource| resource.0 == resource_type && resource.1 == id && resource_type != "node").map(|resource| Answer::Json(resource.3));
            }
            if let Some(rest) = path_only.strip_prefix("/x-nmos/connection/v1.1/single/receivers/") {
                let (id, what) = rest.split_once('/').unwrap_or((rest, ""));
                if let Some(value) = device_receivers.answer(id, what) {
                    return Some(Answer::Json(value));
                }
                let resource = all().into_iter().find(|resource| resource.0 == "receiver" && resource.1 == id)?.3;
                return match what {
                    "" => list(&["constraints", "staged", "active", "transporttype"]),
                    "transporttype" => Some(Answer::Json(json!(MXL_TRANSPORT))),
                    "constraints" => Some(Answer::Json(json!([{}]))),
                    "staged" | "active" => Some(Answer::Json(json!({
                        "sender_id": resource["subscription"]["sender_id"], "master_enable": resource["subscription"]["active"],
                        "activation": {"mode": null, "requested_time": null, "activation_time": null},
                        "transport_file": {"data": null, "type": null}, "transport_params": [{}],
                    }))),
                    _ => None,
                };
            }
            let rest = path_only.strip_prefix("/x-nmos/connection/v1.1/single/senders/")?;
            let (id, what) = rest.split_once('/').unwrap_or((rest, ""));
            let Some(wrapped) = find(id, &|wrapped| ids(wrapped).2) else {
                // A console sender has no transport file (MXL is shared memory).
                all().into_iter().find(|resource| resource.0 == "sender" && resource.1 == id)?;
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
                "transportfile" => Some(Answer::Sdp(wrapped.sdp.clone())),
                "transporttype" => Some(Answer::Json(json!("urn:x-nmos:transport:rtp.mcast"))),
                "constraints" => Some(Answer::Json(json!([{}]))),
                "staged" | "active" => Some(Answer::Json(json!({
                    "receiver_id": null, "master_enable": true,
                    "activation": {"mode": null, "requested_time": null, "activation_time": null},
                    "transport_params": transport_parameters(wrapped),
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
    static SERVING: OnceLock<Option<u16>> = OnceLock::new();
    if crate::announce_off() && SERVING.get().is_none() {
        return None;
    }
    *SERVING.get_or_init(|| {
        let node_port = port();
        // every interface only where the profile's firewall opens :9012 (linux/tap-ports.tsv, Tap #83)
        match tiny_http::Server::http((wbs_common::profile::bind_ip("nmos-node", Some("WBS_DISCOVERY_LIVE")), node_port)) {
            Ok(server) => {
                std::thread::Builder::new()
                    .name("discovery-nmos".into())
                    .spawn(move || serve(server))
                    .ok();
                wbs_log::information("Discovery", &format!("NMOS node on :{node_port} (IS-04 v1.3, IS-05 v1.1; RX 1-16 writable in full and lab)"));
                std::thread::Builder::new().name("disc-nmos-reg".into()).spawn(registrar).ok();
                for service_type in REGISTRY_TYPES {
                    std::thread::Builder::new().name("disc-nmos-regs".into()).spawn(move || browse_registries(service_type)).ok();
                }
                Some(node_port)
            }
            Err(error) => {
                wbs_log::warn("Discovery", &format!("NMOS off: :{node_port}: {error}"));
                None
            }
        }
    })
}

/// Answers the requests of the node port until the server ends.
///
/// Why: a request with a body gets a thread of its own. Reading a body waits for the sender, and so does the end of a
/// request whose body was not read; one sender that never sent it stopped the node for everyone. The HTTP (HyperText
/// Transfer Protocol) library keeps a thread for each connection already, so this is at most one more for each.
fn serve(server: tiny_http::Server) {
    for request in server.incoming_requests() {
        if has_body(&request) {
            wbs_common::spawn_named("disc-nmos-body", move || respond(request));
        } else {
            respond(request);
        }
    }
}

/// Tells if the head of a request says that a body follows. Why: only such a request can make its reader wait.
fn has_body(request: &tiny_http::Request) -> bool {
    request.headers().iter().any(|header| header.field.equiv("Transfer-Encoding") || header.field.equiv("Content-Length") && header.value.as_str().trim() != "0")
}

/// Answers one request of the node port. Why: `serve` calls it on its own thread or on a new one.
fn respond(mut request: tiny_http::Request) {
    let on = crate::nmos_on();
    let error_reply = |code: u16, message: &str| {
        tiny_http::Response::from_string(json!({"code": code, "error": message, "debug": null}).to_string())
            .with_status_code(code)
            .with_header(tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap())
    };
    let reply = if *request.method() == tiny_http::Method::Options {
        tiny_http::Response::from_string("").with_status_code(200)
            .with_header(tiny_http::Header::from_bytes("Access-Control-Allow-Methods", "GET, PATCH, OPTIONS").unwrap())
            .with_header(tiny_http::Header::from_bytes("Access-Control-Allow-Headers", "Content-Type, Authorization").unwrap())
    } else if *request.method() == tiny_http::Method::Patch {
        let body = body_of(request.as_reader());
        let peer = request.remote_addr().copied();
        let header = |name: &'static str| request.headers().iter().find(|header_entry| header_entry.field.equiv(name)).map(|header_entry| header_entry.value.as_str());
        match body.and_then(|body| write(request.url(), &body, peer, header("Authorization"), header("Origin"), header("Host"))) {
            Ok(value) => tiny_http::Response::from_string(value.to_string())
                .with_header(tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap()),
            Err((code, message)) => error_reply(code, &message),
        }
    } else if *request.method() != tiny_http::Method::Get && *request.method() != tiny_http::Method::Head {
        error_reply(405, "read only")
    } else {
        match answer(request.url(), &on) {
            Some(Answer::Json(value)) => tiny_http::Response::from_string(value.to_string())
                .with_header(tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap()),
            Some(Answer::Sdp(sdp_text)) => tiny_http::Response::from_string(sdp_text)
                .with_header(tiny_http::Header::from_bytes("Content-Type", "application/sdp").unwrap()),
            None => error_reply(404, "not found"),
        }
    };
    let reply = reply.with_header(tiny_http::Header::from_bytes("Access-Control-Allow-Origin", "*").unwrap());
    let _ = request.respond(reply);
}

/// The longest body of a PATCH, in bytes. A `staged` document is some kilobytes (its SDP is the largest part).
const LONGEST_BODY: u64 = 1 << 20;

/// Reads the body of a PATCH, or gives 413 for one that is longer than LONGEST_BODY.
///
/// Why: every machine on the network can send a PATCH, also one with a body that never ends.
fn body_of(reader: &mut dyn std::io::Read) -> Result<String, (u16, String)> {
    let mut body = Vec::new();
    let _ = std::io::Read::read_to_end(&mut std::io::Read::take(reader, LONGEST_BODY + 1), &mut body);
    if body.len() as u64 > LONGEST_BODY {
        return Err((413, format!("the body is longer than {LONGEST_BODY} bytes")));
    }
    String::from_utf8(body).map_err(|_| (400, "the body is not UTF-8 text".into()))
}

/// Serves a PATCH from the peer `peer`: only a receiver's `staged`, and only in the `full` and `lab` profiles. Each
/// PATCH is logged with the peer and the result.
///
/// Why: a writable IS-05 is a control path from the network; the profile keeps it shut on a listening Tap. A web page
/// that is not known may read the node, as IS-04 and IS-05 require, and not write (wbs_common::guard, "The node ports").
/// The peer is this machine, one that `WBS_CONTROL_PEERS` lists, or a token holder (guard::control_write_allowed).
fn write(path: &str, body: &str, peer: Option<std::net::SocketAddr>, authorization: Option<&str>, origin: Option<&str>, host: Option<&str>) -> Result<Value, (u16, String)> {
    use wbs_common::guard;
    let profile = wbs_common::profile::current();
    let result = if !guard::control_write_allowed(peer.map(|address| address.ip()), authorization) {
        Err((403, guard::CONTROL_PEER_REFUSAL.to_string()))
    } else if !guard::node_may_write(origin, host, guard::policy()) {
        Err((403, format!("the web page {} may not write (WBS_ALLOW_ORIGINS)", origin.unwrap_or("?"))))
    } else if receiver_device::writable(profile) {
        let receivers_service = wbs_plugin::services::receivers();
        receiver_device::patch(&receivers(receivers_service), path, body, receivers_service)
    } else {
        Err((403, format!("profile {}: the receivers are read only from the network (full or lab only)", profile.name())))
    };
    let what = match &result {
        Ok(value) => format!("ok, sender {}, {}", value["sender_id"], value["activation"]["mode"]),
        Err((code, message)) => format!("{code} {message}"),
    };
    let peer = peer.map_or_else(|| "?".into(), |address| address.to_string());
    wbs_log::information("Discovery", &format!("NMOS PATCH {path} from {peer}: {what}"));
    result
}

/// The node's Bonjour record (peer-to-peer mode only). Why: `stop_all` and the registrar remove it.
pub(crate) static NODE_MDNS: Mutex<Option<String>> = Mutex::new(None);
/// The registry that the node is registered with ("http://ip:port"), if any. Why: `live` and `mode` read it.
static REGISTERED: Mutex<Option<String>> = Mutex::new(None);

/// Tells if the node is on NMOS now: registered with a registry, or advertised peer to peer.
///
/// Why: the DISCOVERY tab and the devices show if the streams are on NMOS.
pub fn live() -> bool {
    REGISTERED.lock().map(|registered| registered.is_some()).unwrap_or(false) || NODE_MDNS.lock().map(|node_mdns| node_mdns.is_some()).unwrap_or(false)
}

/// Gives {"mode": "registered" | "peer-to-peer" | null, "registry": url}.
///
/// Why: the DISCOVERY tab shows how the node is on NMOS.
pub fn mode() -> Value {
    let registry = REGISTERED.lock().ok().and_then(|registered| registered.clone());
    let peer = NODE_MDNS.lock().map(|node_mdns| node_mdns.is_some()).unwrap_or(false);
    json!({"mode": if registry.is_some() { Some("registered") } else if peer { Some("peer-to-peer") } else { None }, "registry": registry})
}

/// Gives each resource of the node in the registration order: (type, id, version, data).
///
/// Why: the registrar registers them in this order (parents first). `answer` lists them by type.
fn resources(on: &[Wrapped], console: &Console, device_receivers: &ReceiverDevice) -> Vec<(&'static str, String, String, Value)> {
    let mut resources_list = Vec::new();
    let mut push = |resource_type: &'static str, data: Value| resources_list.push((resource_type, data["id"].as_str().unwrap_or("").to_string(), data["version"].as_str().unwrap_or("").to_string(), data));
    push("node", node(on));
    if !on.is_empty() {
        push("device", device(on));
    }
    for wrapped in on {
        push("source", source(wrapped));
        push("flow", flow(wrapped));
        push("sender", sender(wrapped));
    }
    if !console.is_empty() {
        push("device", console.device());
        for flow in &console.flows {
            push("source", console.source(flow));
            push("flow", console.flow(flow));
            push("sender", console.sender(flow));
        }
        for destination in &console.destinations {
            push("receiver", console.receiver(destination));
        }
    }
    if !device_receivers.is_empty() {
        push("device", device_receivers.device());
        for slot in &device_receivers.slots {
            push("receiver", device_receivers.receiver(slot));
        }
    }
    resources_list
}

#[cfg(test)]
mod tests {
    use super::*;

    /// With WBS_CONTROL_PEERS set, a PATCH from an address that is not listed (and with no token) is refused (Tap #115:
    /// the `control` row nmos-node).
    #[test]
    fn an_unlisted_address_does_not_write() {
        wbs_common::guard::set_control_peers(Some("192.0.2.10"));
        let peer = "192.0.2.99:5000".parse().ok();
        let refused = write("/x-nmos/connection/v1.1/single/receivers/none/staged", "{}", peer, None, None, None);
        wbs_common::guard::set_control_peers(None);
        assert_eq!(refused.unwrap_err(), (403, wbs_common::guard::CONTROL_PEER_REFUSAL.to_string()));
    }

    /// A sender that announces a body and never sends it does not keep the others from the node.
    #[test]
    fn a_body_that_never_comes_stops_nobody() {
        use std::io::{Read, Write};
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let address = server.server_addr().to_ip().unwrap();
        std::thread::spawn(move || serve(server));
        let mut waiting = Vec::new();
        for method in ["PATCH", "GET"] {
            let mut stream = std::net::TcpStream::connect(address).unwrap();
            stream.write_all(format!("{method} /x-nmos/ HTTP/1.1\r\nHost: node\r\nContent-Length: 10\r\n\r\n").as_bytes()).unwrap();
            waiting.push(stream);
        }
        std::thread::sleep(Duration::from_millis(100));
        let mut other = std::net::TcpStream::connect(address).unwrap();
        other.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
        other.write_all(b"DELETE /x-nmos/ HTTP/1.1\r\nHost: node\r\n\r\n").unwrap();
        let mut head = [0u8; 12];
        other.read_exact(&mut head).expect("an answer while the others wait");
        assert_eq!(&head, b"HTTP/1.1 405");
    }

    /// A body that never ends, or a stream that says it has thousands of millions of channels, takes no more than the limit.
    #[test]
    fn what_the_network_sends_has_a_limit() {
        assert_eq!(body_of(&mut std::io::repeat(b'a')).unwrap_err().0, 413);
        assert_eq!(body_of(&mut &b"{}"[..]).unwrap(), "{}");
        let mut wrapped = test_wrapped();
        assert_eq!(source(&wrapped)["channels"].as_array().unwrap().len(), 8);
        wrapped.sdp = wrapped.sdp.replace("L24/48000/8", "L24/48000/4000000000");
        assert_eq!(source(&wrapped)["channels"].as_array().unwrap().len(), 64);
    }

    fn test_wrapped() -> Wrapped {
        Wrapped {
            id: "w1".into(), name: "Truck".into(), from: "sdp".into(), rtsp_source: None,
            sdp: "v=0\r\no=- 1 1 IN IP4 10.0.0.9\r\ns=Truck\r\nt=0 0\r\nm=audio 5004 RTP/AVP 97\r\nc=IN IP4 239.1.2.3/32\r\na=rtpmap:97 L24/48000/8\r\n".into(),
            sap: false, ravenna: false, nmos: true, nmos_at: 1.5, auto: false, version: 0, mdns: None, sap_sent: false, double: None, error: None,
            distribution_owner: None,
        }
    }

    #[test]
    fn uuids_are_stable_and_valid() {
        let identifier = uuid("x");
        assert_eq!(identifier, uuid("x"));
        assert_ne!(identifier, uuid("y"));
        assert_eq!(identifier.len(), 36);
        assert_eq!(&identifier[14..15], "5");
        assert!(matches!(&identifier[19..20], "8" | "9" | "a" | "b"));
    }

    /// The PATCH of a foreign page stops before the receivers; the one of a program goes on to them (no such path: 404).
    #[test]
    fn a_foreign_page_does_not_write() {
        let host = Some("192.168.1.5:9012");
        let write_with_origin = |origin| write("/x-nmos/connection/v1.1/single/receivers/none/staged", "{}", Some("127.0.0.1:9012".parse().unwrap()), None, origin, host).unwrap_err();
        assert!(write_with_origin(Some("https://evil.example")).1.contains("may not write"));
        for origin in [None, Some("https://xtm.wbsps.ca")] {
            assert!(!write_with_origin(origin).1.contains("may not write"), "{origin:?}");
        }
    }

    #[test]
    fn the_node_tells_its_clock() {
        assert_eq!(clock_resource(&Value::Null), json!({"name": "clk0", "ref_type": "internal"}));
        assert_eq!(clock_tags(&Value::Null), json!({}));
        let status = json!({"state": "lost", "locked": false, "grandmaster": "08-00-11-ff-fe-21-e1-b0", "offset_nanoseconds": 123_456});
        let clock = clock_resource(&status);
        assert_eq!((clock["ref_type"].as_str(), clock["gmid"].as_str(), clock["locked"].as_bool()), (Some("ptp"), Some("08-00-11-ff-fe-21-e1-b0"), Some(false)));
        assert_eq!(clock_tags(&status), json!({"urn:x-wbs:tag:clock-state": ["lost"], "urn:x-wbs:tag:clock-offset-nanoseconds": ["120000"]}));
    }

    #[test]
    fn node_api_lists_the_wrapped_stream() {
        let on = vec![test_wrapped()];
        let (source_id, flow_id, sender_id) = ids(&on[0]);
        let Some(Answer::Json(senders)) = answer("/x-nmos/node/v1.3/senders/", &on) else { panic!() };
        assert_eq!(senders[0]["id"], sender_id.as_str());
        assert_eq!(senders[0]["flow_id"], flow_id.as_str());
        assert_eq!(senders[0]["transport"], "urn:x-nmos:transport:rtp.mcast");
        assert!(senders[0]["manifest_href"].as_str().unwrap().ends_with(&format!("/single/senders/{sender_id}/transportfile")));
        let Some(Answer::Json(flow_resource)) = answer(&format!("/x-nmos/node/v1.3/flows/{flow_id}"), &on) else { panic!() };
        assert_eq!((flow_resource["media_type"].as_str(), flow_resource["sample_rate"]["numerator"].as_u64(), flow_resource["source_id"].as_str()), (Some("audio/L24"), Some(48000), Some(source_id.as_str())));
        let Some(Answer::Json(source_resource)) = answer(&format!("/x-nmos/node/v1.3/sources/{source_id}"), &on) else { panic!() };
        assert_eq!(source_resource["channels"].as_array().unwrap().len(), 8);
        let Some(Answer::Sdp(transport_file)) = answer(&format!("/x-nmos/connection/v1.1/single/senders/{sender_id}/transportfile"), &on) else { panic!() };
        assert!(transport_file.contains("s=Truck"));
        let Some(Answer::Json(active)) = answer(&format!("/x-nmos/connection/v1.1/single/senders/{sender_id}/active"), &on) else { panic!() };
        assert_eq!(active["transport_params"][0]["destination_ip"], "239.1.2.3");
        assert_eq!(active["transport_params"][0]["source_ip"], "10.0.0.9");
        assert!(answer("/x-nmos/node/v1.3/senders/nope", &on).is_none());
        let Some(Answer::Json(devices)) = answer("/x-nmos/node/v1.3/devices", &on) else { panic!() };
        assert_eq!(devices[0]["senders"][0], sender_id.as_str());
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
            let status_of = |name: &str| {
                let last = calls.iter().rev().find(|call| call.0 == name);
                match last.and_then(|call| call.1.clone()) {
                    Some(reference) => json!({"active": true, "point": {"ref": reference}}),
                    None => json!({"active": false, "point": null}),
                }
            };
            json!({"network": status_of("network"), "rx2": status_of("rx2"), "rx1": status_of("rx1")})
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
        let mock = Mock::default();
        let device_receivers = receivers(&mock);
        assert_eq!(device_receivers.slots.iter().map(|slot| slot.name.as_str()).collect::<Vec<_>>(), ["rx1", "rx2"]);
        let id = receiver_device::receiver_id("rx1");
        let Some(Answer::Json(list)) = answer_with("/x-nmos/node/v1.3/receivers", &[], &device_receivers) else { panic!() };
        let first_receiver = list.as_array().unwrap().iter().find(|resource| resource["id"] == id.as_str()).expect("rx1 on IS-04");
        assert_eq!((first_receiver["transport"].as_str(), first_receiver["label"].as_str()), (Some(receiver_device::RTP), Some("RX 1")));
        assert_eq!(first_receiver["subscription"]["active"], false);

        let staged = format!("/x-nmos/connection/v1.1/single/receivers/{id}/staged");
        let sdp = test_wrapped().sdp;
        let sender = "6c1f0c34-0000-5000-8000-000000000001";
        // Stage only: nothing is connected.
        let value = receiver_device::patch(&device_receivers, &staged, &json!({"sender_id": sender, "master_enable": true, "transport_file": {"data": sdp, "type": "application/sdp"}}).to_string(), &mock).unwrap();
        assert_eq!(value["sender_id"], sender);
        assert!(mock.calls.lock().unwrap().is_empty());
        let error = receiver_device::patch(&device_receivers, &staged, r#"{"activation": {"mode": "activate_scheduled_relative", "requested_time": "1:0"}}"#, &mock).unwrap_err();
        assert_eq!(error.0, 501);
        // Activate now: the receivers service gets the SDP.
        let value = receiver_device::patch(&device_receivers, &staged, r#"{"activation": {"mode": "activate_immediate"}}"#, &mock).unwrap();
        assert_eq!(value["activation"]["mode"], "activate_immediate");
        assert!(value["activation"]["activation_time"].is_string());
        assert_eq!(mock.calls.lock().unwrap().as_slice(), [("rx1".to_string(), Some(sdp.clone()), "NMOS Truck".to_string())]);
        // The receiver now takes the stream: active, staged and the IS-04 subscription follow.
        let device_receivers = receivers(&mock);
        let Some(Answer::Json(active)) = answer_with(&format!("/x-nmos/connection/v1.1/single/receivers/{id}/active"), &[], &device_receivers) else { panic!() };
        assert_eq!((active["sender_id"].as_str(), active["master_enable"].as_bool()), (Some(sender), Some(true)));
        assert_eq!(active["transport_file"]["data"], sdp.as_str());
        assert!(active.get("urn:x-wbs:reference").is_none());
        let Some(Answer::Json(staged_answer)) = answer_with(&staged, &[], &device_receivers) else { panic!() };
        assert_eq!(staged_answer["activation"]["mode"], Value::Null);
        let Some(Answer::Json(resource)) = answer_with(&format!("/x-nmos/node/v1.3/receivers/{id}"), &[], &device_receivers) else { panic!() };
        assert_eq!((resource["subscription"]["sender_id"].as_str(), resource["subscription"]["active"].as_bool()), (Some(sender), Some(true)));
        // master_enable false stops it.
        receiver_device::patch(&device_receivers, &staged, r#"{"master_enable": false, "activation": {"mode": "activate_immediate"}}"#, &mock).unwrap();
        assert_eq!(mock.calls.lock().unwrap().last().unwrap().1, None);
        // Refused: another path, an unknown receiver, a bad body.
        assert_eq!(receiver_device::patch(&device_receivers, &format!("/x-nmos/connection/v1.1/single/receivers/{id}/active"), "{}", &mock).unwrap_err().0, 405);
        assert_eq!(receiver_device::patch(&device_receivers, "/x-nmos/connection/v1.1/single/receivers/nope/staged", "{}", &mock).unwrap_err().0, 404);
        assert_eq!(receiver_device::patch(&device_receivers, &staged, "[]", &mock).unwrap_err().0, 400);
    }

    /// Only full and lab take a PATCH from the network.
    #[test]
    fn only_full_and_lab_write() {
        use wbs_common::profile::Profile;
        assert_eq!(Profile::ALL.iter().filter(|profile| receiver_device::writable(**profile)).collect::<Vec<_>>(), [&Profile::Full, &Profile::Lab]);
    }
}
