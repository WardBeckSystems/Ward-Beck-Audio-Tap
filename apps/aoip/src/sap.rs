// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The SAP (RFC 2974) and SDP (RFC 4566) parsers.
//!
//! Why a separate file: to decode an announcement is one job, apart from the socket and the registry.
//! registry.rs calls `parse_sap`; the aoip service gives `parse_sdp` to the receivers and to AES67.

use crate::{big_endian_unsigned_16, inflate, py};
use serde_json::{json, Map, Value};

/// Reads the fields of an SDP (RFC 4566) that the receivers need: session name, origin, group, TTL, port,
/// encoding, rate, channels, ptime, PTP reference and media clock. A missing field is null.
///
/// Why: the receivers and the AES67 tests read a stream's format and address from its SDP.
pub fn parse_sdp(text: &str) -> Value {
    let mut out = Map::new();
    for k in [
        "session_name", "origin", "origin_address", "multicast_ip", "ttl", "port", "encoding", "sample_rate",
        "channels", "ptime", "ptp_version", "ptp_grandmaster", "ptp_domain", "mediaclk",
    ] {
        out.insert(k.into(), Value::Null);
    }
    let text = text.replace("\r\n", "\n");
    for raw in text.split('\n') {
        let line = py::strip(raw);
        let mut chars = line.chars();
        let (k, eq) = (chars.next(), chars.next());
        if line.chars().count() < 2 || eq != Some('=') {
            continue;
        }
        let k = k.unwrap_or(' ');
        let v = py::strip(&line[k.len_utf8() + 1..]);
        match k {
            's' => {
                out.insert("session_name".into(), json!(v));
            }
            'o' => {
                out.insert("origin".into(), json!(v));
                let parts = py::split_whitespace(v);
                if parts.len() >= 6 {
                    out.insert("origin_address".into(), json!(parts[5]));
                }
            }
            'c' => {
                let parts = py::split_whitespace(v);
                if parts.len() >= 3 && out["multicast_ip"].is_null() {
                    let addr: Vec<&str> = parts[2].split('/').collect();
                    out.insert("multicast_ip".into(), json!(addr[0]));
                    if addr.len() > 1 && py::is_digits(addr[1]) {
                        if let Ok(t) = addr[1].parse::<i64>() {
                            out.insert("ttl".into(), json!(t));
                        }
                    }
                }
            }
            'm' => {
                let parts = py::split_whitespace(v);
                if parts.len() >= 2 && parts[0] == "audio" && out["port"].is_null() {
                    if let Some(p) = py::parse_int(parts[1].split('/').next().unwrap_or("")) {
                        out.insert("port".into(), json!(p));
                    }
                }
            }
            'a' => {
                if let Some(rest) = v.strip_prefix("rtpmap:") {
                    if out["encoding"].is_null() {
                        let spec = py::split_whitespace_once(rest);
                        if spec.len() == 2 {
                            let enc: Vec<&str> = spec[1].split('/').collect();
                            out.insert("encoding".into(), json!(enc[0]));
                            if enc.len() > 1 && py::is_digits(enc[1]) {
                                if let Ok(r) = enc[1].parse::<i64>() {
                                    out.insert("sample_rate".into(), json!(r));
                                }
                            }
                            let ch = if enc.len() > 2 && py::is_digits(enc[2]) { enc[2].parse::<i64>().unwrap_or(1) } else { 1 };
                            out.insert("channels".into(), json!(ch));
                        }
                    }
                } else if let Some(rest) = v.strip_prefix("ptime:") {
                    if let Some(f) = py::parse_float(rest) {
                        out.insert("ptime".into(), json!(f));
                    }
                } else if let Some(rest) = v.strip_prefix("mediaclk:") {
                    out.insert("mediaclk".into(), json!(rest));
                } else if let Some(rest) = v.strip_prefix("ts-refclk:ptp=") {
                    // ptp=IEEE1588-2008:00-1D-C1-FF-FE-12-34-56:0 (or ...:traceable).
                    let fields: Vec<&str> = rest.split(':').collect();
                    out.insert("ptp_version".into(), json!(fields[0]));
                    if fields.len() > 1 && fields[1] != "traceable" {
                        out.insert("ptp_grandmaster".into(), json!(fields[1].to_uppercase()));
                    } else if fields.len() > 1 {
                        out.insert("ptp_grandmaster".into(), json!("traceable"));
                    }
                    if fields.len() > 2 {
                        if let Some(d) = py::parse_int(fields[2]) {
                            out.insert("ptp_domain".into(), json!(d));
                        }
                    }
                }
            }
            _ => {}
        }
    }
    Value::Object(out)
}

/// Decodes a SAP packet (RFC 2974): its header and its SDP. Gives Err for a bad packet.
///
/// Why: the SAP listener gives each packet to the registry through this parser. It inflates a compressed payload.
pub fn parse_sap(data: &[u8]) -> Result<Value, String> {
    if data.len() < 8 {
        return Err("SAP packet too short".into());
    }
    let b0 = data[0];
    let version = b0 >> 5;
    let ipv6 = b0 & 0x10 != 0;
    let deletion = b0 & 0x04 != 0;
    let encrypted = b0 & 0x02 != 0;
    let compressed = b0 & 0x01 != 0;
    let auth_len = data[1] as usize * 4;
    let msg_id_hash = big_endian_unsigned_16(data, 2);
    let alen = if ipv6 { 16 } else { 4 };
    let mut pos = 4;
    if data.len() < pos + alen {
        return Err("SAP origin truncated".into());
    }
    let origin_ip = py::ntop(&data[pos..pos + alen]);
    pos += alen + auth_len;
    let mut payload: Vec<u8> = data.get(pos..).map(|s| s.to_vec()).unwrap_or_default();
    if compressed {
        payload = inflate::zlib_decompress(&payload)?;
    }
    let mut payload_type = "application/sdp".to_string();
    if !payload.starts_with(b"v=0") {
        if let Some(nul) = payload.iter().position(|&b| b == 0) {
            payload_type = py::decode_ascii(&payload[..nul]);
            payload = payload[nul + 1..].to_vec();
        }
    }
    let mut res = Map::new();
    res.insert("version".into(), json!(version));
    res.insert("deletion".into(), json!(deletion));
    res.insert("encrypted".into(), json!(encrypted));
    res.insert("compressed".into(), json!(compressed));
    res.insert("msg_id_hash".into(), json!(msg_id_hash));
    res.insert("origin_ip".into(), json!(origin_ip));
    res.insert("payload_type".into(), json!(payload_type));
    res.insert("sdp".into(), Value::Null);
    if !encrypted && payload_type == "application/sdp" {
        res.insert("sdp".into(), parse_sdp(&String::from_utf8_lossy(&payload)));
    }
    Ok(Value::Object(res))
}
