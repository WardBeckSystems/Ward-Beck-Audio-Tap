// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The SIP parser: the start line and the main headers of a SIP message.
//!
//! Why a separate file: to decode a SIP message is one job, apart from the socket and the registry.
//! registry.rs calls `parse_sip`.

use crate::py;
use serde_json::{json, Map, Value};
use std::collections::BTreeMap;

/// Decodes a SIP message: method (or status), start line and the main headers (compact forms too).
/// Gives Err when it is not SIP/2.0.
///
/// Why: the SIP listener gives each packet to the registry through this parser.
pub fn parse_sip(data: &[u8]) -> Result<Value, String> {
    let text = String::from_utf8_lossy(data);
    let head = text.split("\r\n\r\n").next().unwrap_or("");
    let head = head.split("\n\n").next().unwrap_or("");
    let lines: Vec<&str> = head.split('\n').map(|l| l.trim_end_matches('\r')).collect();
    if lines.is_empty() || !lines[0].contains("SIP/2.0") {
        return Err("not a SIP message".into());
    }
    let first = py::strip(lines[0]);
    let parts: Vec<&str> = first.splitn(3, ' ').collect();
    let (method, is_request) = if parts[0].to_uppercase().starts_with("SIP/") {
        let m = if parts.len() > 2 {
            format!("{} {}", parts[1], parts[2])
        } else if parts.len() > 1 {
            parts[1].to_string()
        } else {
            first.to_string()
        };
        (m, false)
    } else {
        (parts[0].to_uppercase(), true)
    };
    let mut hdrs: BTreeMap<String, String> = BTreeMap::new();
    for l in &lines[1..] {
        let (k, v) = match l.split_once(':') {
            Some(kv) => kv,
            None => continue,
        };
        let k = py::strip(k).to_lowercase();
        let k = match k.as_str() {
            "f" => "from".to_string(),
            "t" => "to".to_string(),
            "i" => "call-id".to_string(),
            "m" => "contact".to_string(),
            _ => k,
        };
        hdrs.entry(k).or_insert_with(|| py::strip(v).to_string());
    }
    let h = |k: &str| hdrs.get(k).map(|v| json!(v)).unwrap_or(Value::Null);
    let ua = match hdrs.get("user-agent") {
        Some(v) if !v.is_empty() => json!(v),
        _ => h("server"),
    };
    let mut m = Map::new();
    m.insert("method".into(), json!(method));
    m.insert("is_request".into(), json!(is_request));
    m.insert("start_line".into(), json!(first));
    m.insert("from".into(), h("from"));
    m.insert("to".into(), h("to"));
    m.insert("call_id".into(), h("call-id"));
    m.insert("contact".into(), h("contact"));
    m.insert("user_agent".into(), ua);
    m.insert("cseq".into(), h("cseq"));
    Ok(Value::Object(m))
}
