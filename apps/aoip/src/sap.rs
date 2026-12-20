// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The SAP (Session Announcement Protocol, RFC 2974) and SDP (Session Description Protocol, RFC 4566) parsers.
//!
//! Why a separate file: to decode an announcement is one job, apart from the socket and the registry.
//! registry.rs calls `parse_sap`; the aoip service gives `parse_sdp` to the receivers and to AES67.

use crate::{big_endian_unsigned_16, inflate, py};
use serde_json::{json, Map, Value};

/// Reads the fields of an SDP (RFC 4566) that the receivers need: session name, origin, group, TTL (Time To Live), port,
/// encoding, rate, channels, ptime, PTP (Precision Time Protocol) reference and media clock. A missing field is null.
///
/// Why: the receivers and the AES67 tests read a stream's format and address from its SDP.
pub fn parse_sdp(text: &str) -> Value {
    let mut out = Map::new();
    for key in [
        "session_name", "origin", "origin_address", "multicast_ip", "ttl", "port", "encoding", "sample_rate",
        "channels", "ptime", "ptp_version", "ptp_grandmaster", "ptp_domain", "mediaclk",
    ] {
        out.insert(key.into(), Value::Null);
    }
    let text = text.replace("\r\n", "\n");
    for raw in text.split('\n') {
        let line = py::strip(raw);
        let mut chars = line.chars();
        let (key_letter, equals_sign) = (chars.next(), chars.next());
        if line.chars().count() < 2 || equals_sign != Some('=') {
            continue;
        }
        let key_letter = key_letter.unwrap_or(' ');
        let value = py::strip(&line[key_letter.len_utf8() + 1..]);
        match key_letter {
            's' => {
                out.insert("session_name".into(), json!(value));
            }
            'o' => {
                out.insert("origin".into(), json!(value));
                let parts = py::split_whitespace(value);
                if parts.len() >= 6 {
                    out.insert("origin_address".into(), json!(parts[5]));
                }
            }
            'c' => {
                let parts = py::split_whitespace(value);
                if parts.len() >= 3 && out["multicast_ip"].is_null() {
                    let address_parts: Vec<&str> = parts[2].split('/').collect();
                    out.insert("multicast_ip".into(), json!(address_parts[0]));
                    if address_parts.len() > 1 && py::is_digits(address_parts[1]) {
                        if let Ok(time_to_live) = address_parts[1].parse::<i64>() {
                            out.insert("ttl".into(), json!(time_to_live));
                        }
                    }
                }
            }
            'm' => {
                let parts = py::split_whitespace(value);
                if parts.len() >= 2 && parts[0] == "audio" && out["port"].is_null() {
                    if let Some(port) = py::parse_int(parts[1].split('/').next().unwrap_or("")) {
                        out.insert("port".into(), json!(port));
                    }
                }
            }
            'a' => {
                if let Some(rest) = value.strip_prefix("rtpmap:") {
                    if out["encoding"].is_null() {
                        let payload_and_format = py::split_whitespace_once(rest);
                        if payload_and_format.len() == 2 {
                            let format_parts: Vec<&str> = payload_and_format[1].split('/').collect();
                            out.insert("encoding".into(), json!(format_parts[0]));
                            if format_parts.len() > 1 && py::is_digits(format_parts[1]) {
                                if let Ok(rate) = format_parts[1].parse::<i64>() {
                                    out.insert("sample_rate".into(), json!(rate));
                                }
                            }
                            let channels = if format_parts.len() > 2 && py::is_digits(format_parts[2]) { format_parts[2].parse::<i64>().unwrap_or(1) } else { 1 };
                            out.insert("channels".into(), json!(channels));
                        }
                    }
                } else if let Some(rest) = value.strip_prefix("ptime:") {
                    if let Some(packet_time) = py::parse_float(rest) {
                        out.insert("ptime".into(), json!(packet_time));
                    }
                } else if let Some(rest) = value.strip_prefix("mediaclk:") {
                    out.insert("mediaclk".into(), json!(rest));
                } else if let Some(rest) = value.strip_prefix("ts-refclk:ptp=") {
                    // ptp=IEEE1588-2008:00-1D-C1-FF-FE-12-34-56:0 (or ...:traceable).
                    let fields: Vec<&str> = rest.split(':').collect();
                    out.insert("ptp_version".into(), json!(fields[0]));
                    if fields.len() > 1 && fields[1] != "traceable" {
                        out.insert("ptp_grandmaster".into(), json!(fields[1].to_uppercase()));
                    } else if fields.len() > 1 {
                        out.insert("ptp_grandmaster".into(), json!("traceable"));
                    }
                    if fields.len() > 2 {
                        if let Some(domain) = py::parse_int(fields[2]) {
                            out.insert("ptp_domain".into(), json!(domain));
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
    let first_byte = data[0];
    let version = first_byte >> 5;
    let is_ip_version_6 = first_byte & 0x10 != 0;
    let deletion = first_byte & 0x04 != 0;
    let encrypted = first_byte & 0x02 != 0;
    let compressed = first_byte & 0x01 != 0;
    let authentication_length = data[1] as usize * 4;
    let message_identifier_hash = big_endian_unsigned_16(data, 2);
    let address_length = if is_ip_version_6 { 16 } else { 4 };
    let mut position = 4;
    if data.len() < position + address_length {
        return Err("SAP origin truncated".into());
    }
    let origin_ip = py::ntop(&data[position..position + address_length]);
    position += address_length + authentication_length;
    let mut payload: Vec<u8> = data.get(position..).map(|rest| rest.to_vec()).unwrap_or_default();
    if compressed {
        payload = inflate::zlib_decompress(&payload)?;
    }
    let mut payload_type = "application/sdp".to_string();
    if !payload.starts_with(b"v=0") {
        if let Some(null_byte_position) = payload.iter().position(|&byte| byte == 0) {
            payload_type = py::decode_ascii(&payload[..null_byte_position]);
            payload = payload[null_byte_position + 1..].to_vec();
        }
    }
    let mut result = Map::new();
    result.insert("version".into(), json!(version));
    result.insert("deletion".into(), json!(deletion));
    result.insert("encrypted".into(), json!(encrypted));
    result.insert("compressed".into(), json!(compressed));
    result.insert("msg_id_hash".into(), json!(message_identifier_hash));
    result.insert("origin_ip".into(), json!(origin_ip));
    result.insert("payload_type".into(), json!(payload_type));
    result.insert("sdp".into(), Value::Null);
    if !encrypted && payload_type == "application/sdp" {
        result.insert("sdp".into(), parse_sdp(&String::from_utf8_lossy(&payload)));
    }
    Ok(Value::Object(result))
}
