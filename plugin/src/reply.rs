// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The answer of a route, and the request helpers that the routes of each plugin use (query strings, path segments,
//! JSON (JavaScript Object Notation) bodies), with the semantics of the Python daemon.
//!
//! Why a separate file: the answer types and the parse helpers are one job. Each plugin and the host use them.

use serde_json::{json, Map, Value};
use wbs_pyshim as py;

/// The answer of a route. Why: the host writes each form with the correct headers.
pub enum Reply {
    /// send_response(status); end_headers() (no body)
    Empty(u16),
    /// application/json body
    Json(u16, Vec<u8>),
    /// text/html; charset=utf-8 body
    Html(&'static str),
    /// Any other body with its own headers (before the CORS (Cross-Origin Resource Sharing) headers)
    Raw(u16, Vec<(String, String)>, Vec<u8>),
}

/// The answer of a route, or the error that makes the host answer 500 (and log it).
/// Why: a route uses `?` on any error, as the Python routes raised.
pub type RouteResult = Result<Reply, String>;

/// Gives 200 with the JSON in the format of Python json.dumps. Why: the pages expect the same text as the Python Tap.
pub fn json_reply(value: &Value) -> Reply {
    Reply::Json(200, py::dumps(value).into_bytes())
}

/// Gives `status` with {"error": message}. Why: the pages show the error text.
pub fn json_error(status: u16, message: &str) -> Reply {
    Reply::Json(status, py::dumps(&json!({"error": message})).into_bytes())
}

/// Gives 409 {"refused": message}: the profile does not allow the action. Why: the XTM (Ward-Beck XTM console) shows
/// the yellow dot alarm for it.
pub fn refused(message: &str) -> Reply {
    Reply::Json(409, py::dumps(&json!({"refused": message})).into_bytes())
}

/// Decodes a query value as Python urllib.parse.unquote_plus does ('+' is a space, %XX is a byte).
/// Why: the query helpers and the flow id use it.
pub fn unquote_plus(text: &str) -> String {
    let bytes = text.replace('+', " ").into_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut position = 0;
    while position < bytes.len() {
        if bytes[position] == b'%' && position + 2 < bytes.len() {
            if let Ok(decoded) = u8::from_str_radix(std::str::from_utf8(&bytes[position + 1..position + 3]).unwrap_or("zz"), 16) {
                out.push(decoded);
                position += 3;
                continue;
            }
        }
        out.push(bytes[position]);
        position += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Gives the first value of `key`, as urllib.parse.parse_qs(query) (keep_blank_values=False).
/// Why: the routes read their query with the Python semantics.
pub fn qs_first(query: &str, key: &str) -> Option<String> {
    for part in query.split('&') {
        let Some((part_key, part_value)) = part.split_once('=') else { continue };
        if part_value.is_empty() {
            continue;
        }
        if unquote_plus(part_key) == key {
            return Some(unquote_plus(part_value));
        }
    }
    None
}

/// Gives the comma list of `key` (`?fields=a,b`): each name trimmed, the empty ones left out. None: no such key.
///
/// Why: a reader asks a big answer for only the parts that it reads (XTM #42: /api/status, /api/aes67).
pub fn query_list(query: &str, key: &str) -> Option<Vec<String>> {
    qs_first(query, key).map(|value| value.split(',').map(|name| name.trim().to_string()).filter(|name| !name.is_empty()).collect())
}

/// Gives the value of `key` read as an integer the way Python does, or `default`. Err for a value that is not an
/// integer (the Python raised).
/// Why: the routes read numbers from the query with the Python semantics.
pub fn qs_int(query: &str, key: &str, default: i64) -> Result<i64, String> {
    match qs_first(query, key) {
        Some(value) => py::parse_int(&value),
        None => Ok(default),
    }
}

/// Gives the Python path.split("/")[index] (None after the end). Why: the routes read ids from the path.
pub fn path_segment(path: &str, index: usize) -> Option<&str> {
    path.split('/').nth(index)
}

/// Parses the body as Python json.loads(body) ("" is {}). Why: each POST route reads its body.
pub fn loads(body: &str) -> Result<Value, String> {
    if body.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_str(body).map_err(|parse_error| parse_error.to_string())
}

/// Parses the body, which must be a dict (the Python calls data.get on it). Else it gives the Python error text.
/// Why: most POST routes need an object.
pub fn loads_obj(body: &str) -> Result<Map<String, Value>, String> {
    match loads(body)? {
        Value::Object(object) => Ok(object),
        other => Err(format!("'{}' object has no attribute 'get'", py::type_name(&other))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn query_parsing() {
        assert_eq!(qs_first("bins=60&bins=70", "bins").as_deref(), Some("60"));
        assert_eq!(qs_first("bins=&x=1", "bins"), None);
        assert_eq!(qs_first("a=b%20c+d", "a").as_deref(), Some("b c d"));
        assert_eq!(qs_first("flag", "flag"), None);
        assert_eq!(qs_int("since=-5", "since", -1).unwrap(), -5);
        assert!(qs_int("since=x", "since", -1).is_err());
    }

    #[test]
    fn segments() {
        assert_eq!(path_segment("/api/mxl/waveform", 4), None);
        assert_eq!(path_segment("/api/mxl/flow/abc/pcm", 4), Some("abc"));
    }
}
