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
    let lines: Vec<&str> = head.split('\n').map(|line| line.trim_end_matches('\r')).collect();
    if lines.is_empty() || !lines[0].contains("SIP/2.0") {
        return Err("not a SIP message".into());
    }
    let first = py::strip(lines[0]);
    let parts: Vec<&str> = first.splitn(3, ' ').collect();
    let (method, is_request) = if parts[0].to_uppercase().starts_with("SIP/") {
        let message = if parts.len() > 2 {
            format!("{} {}", parts[1], parts[2])
        } else if parts.len() > 1 {
            parts[1].to_string()
        } else {
            first.to_string()
        };
        (message, false)
    } else {
        (parts[0].to_uppercase(), true)
    };
    let mut headers: BTreeMap<String, String> = BTreeMap::new();
    for line in &lines[1..] {
        let (key, value) = match line.split_once(':') {
            Some(key_and_value) => key_and_value,
            None => continue,
        };
        let key = py::strip(key).to_lowercase();
        let key = match key.as_str() {
            "f" => "from".to_string(),
            "t" => "to".to_string(),
            "i" => "call-id".to_string(),
            "m" => "contact".to_string(),
            _ => key,
        };
        headers.entry(key).or_insert_with(|| py::strip(value).to_string());
    }
    let header = |key: &str| headers.get(key).map(|value| json!(value)).unwrap_or(Value::Null);
    let user_agent = match headers.get("user-agent") {
        Some(value) if !value.is_empty() => json!(value),
        _ => header("server"),
    };
    let mut message = Map::new();
    message.insert("method".into(), json!(method));
    message.insert("is_request".into(), json!(is_request));
    message.insert("start_line".into(), json!(first));
    message.insert("from".into(), header("from"));
    message.insert("to".into(), header("to"));
    message.insert("call_id".into(), header("call-id"));
    message.insert("contact".into(), header("contact"));
    message.insert("user_agent".into(), user_agent);
    message.insert("cseq".into(), header("cseq"));
    Ok(Value::Object(message))
}
