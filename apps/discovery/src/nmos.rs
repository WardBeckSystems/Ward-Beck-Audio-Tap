// Copyright (c) 2026 Ward-Beck Systems (Ward-Beck.com - Ward-Beck.ca). All rights reserved.
//! Wrapped streams on NMOS: a small read-only AMWA IS-04 Node API (v1.3) and the IS-05
//! Connection API's transport files (v1.1), on their own port (WBS_NMOS_PORT, 9012) and on
//! every interface, so controllers on the network can reach it while the Tap's own API stays
//! on loopback. Advertised on Bonjour as _nmos-node._tcp (peer to peer, no registry) while a
//! wrapped stream is on NMOS.
//!
//! Each wrapped stream on NMOS is one source, one flow and one sender (rtp.mcast) of the
//! node's one device; the sender's manifest_href is its SDP (IS-05 transportfile). The ids
//! are stable: derived from the host and the wrap's id. Nothing can be changed through it.

use serde_json::{json, Value};
use std::net::Ipv4Addr;
use std::sync::OnceLock;
use std::time::Duration;

use crate::{sdp, Wrapped};

pub const NODE_TYPE: &str = "_nmos-node._tcp.local.";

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
        "description": "Ward-Beck Audio Tap: streams wrapped by Discovery", "tags": {},
        "href": format!("{}/", base()), "hostname": crate::host_name(),
        "api": {"versions": ["v1.3"], "endpoints": [{"host": host().to_string(), "port": port(), "protocol": "http", "authorization": false}]},
        "caps": {}, "services": [], "clocks": [{"name": "clk0", "ref_type": "internal"}],
        "interfaces": [],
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
        "interface_bindings": [], "subscription": {"receiver_id": null, "active": true},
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
    match p {
        "" => list(&["x-nmos"]),
        "/x-nmos" => list(&["node", "connection"]),
        "/x-nmos/node" => list(&["v1.3"]),
        "/x-nmos/node/v1.3" => list(&["self", "sources", "flows", "devices", "senders", "receivers"]),
        "/x-nmos/node/v1.3/self" => Some(Answer::Json(node(on))),
        "/x-nmos/node/v1.3/devices" => Some(Answer::Json(json!([device(on)]))),
        "/x-nmos/node/v1.3/sources" => Some(Answer::Json(json!(on.iter().map(source).collect::<Vec<_>>()))),
        "/x-nmos/node/v1.3/flows" => Some(Answer::Json(json!(on.iter().map(flow).collect::<Vec<_>>()))),
        "/x-nmos/node/v1.3/senders" => Some(Answer::Json(json!(on.iter().map(sender).collect::<Vec<_>>()))),
        "/x-nmos/node/v1.3/receivers" => Some(Answer::Json(json!([]))),
        "/x-nmos/connection" => list(&["v1.1"]),
        "/x-nmos/connection/v1.1" => list(&["single", "bulk"]),
        "/x-nmos/connection/v1.1/single" => list(&["senders", "receivers"]),
        "/x-nmos/connection/v1.1/single/receivers" => Some(Answer::Json(json!([]))),
        "/x-nmos/connection/v1.1/single/senders" => {
            Some(Answer::Json(json!(on.iter().map(|w| format!("{}/", ids(w).2)).collect::<Vec<_>>())))
        }
        _ => {
            if let Some(rest) = p.strip_prefix("/x-nmos/node/v1.3/") {
                let (kind, id) = rest.split_once('/')?;
                return match kind {
                    "devices" if id == device_id() => Some(Answer::Json(device(on))),
                    "sources" => find(id, &|w| ids(w).0).map(|w| Answer::Json(source(w))),
                    "flows" => find(id, &|w| ids(w).1).map(|w| Answer::Json(flow(w))),
                    "senders" => find(id, &|w| ids(w).2).map(|w| Answer::Json(sender(w))),
                    _ => None,
                };
            }
            let rest = p.strip_prefix("/x-nmos/connection/v1.1/single/senders/")?;
            let (id, what) = rest.split_once('/').unwrap_or((rest, ""));
            let w = find(id, &|w| ids(w).2)?;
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

/// The NMOS server, bound on first use (None: dry run or the port is taken).
pub fn serving() -> Option<u16> {
    static S: OnceLock<Option<u16>> = OnceLock::new();
    *S.get_or_init(|| {
        if crate::announce_off() {
            return None;
        }
        let p = port();
        match tiny_http::Server::http(("0.0.0.0", p)) {
            Ok(srv) => {
                std::thread::Builder::new()
                    .name("discovery-nmos".into())
                    .spawn(move || {
                        for req in srv.incoming_requests() {
                            let on = crate::nmos_on();
                            let reply = if *req.method() != tiny_http::Method::Get {
                                tiny_http::Response::from_string("read only").with_status_code(405)
                            } else {
                                match answer(req.url(), &on) {
                                    Some(Answer::Json(v)) => tiny_http::Response::from_string(v.to_string())
                                        .with_header(tiny_http::Header::from_bytes("Content-Type", "application/json").unwrap()),
                                    Some(Answer::Sdp(s)) => tiny_http::Response::from_string(s)
                                        .with_header(tiny_http::Header::from_bytes("Content-Type", "application/sdp").unwrap()),
                                    None => tiny_http::Response::from_string("not found").with_status_code(404),
                                }
                            };
                            let reply = reply.with_header(tiny_http::Header::from_bytes("Access-Control-Allow-Origin", "*").unwrap());
                            let _ = req.respond(reply);
                        }
                    })
                    .ok();
                wbs_log::info("Discovery", &format!("NMOS node on :{p} (IS-04 v1.3, IS-05 v1.1, read only)"));
                Some(p)
            }
            Err(e) => {
                wbs_log::warn("Discovery", &format!("NMOS off: :{p}: {e}"));
                None
            }
        }
    })
}

/// Bonjour record of the node (registered while any stream is on NMOS).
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
