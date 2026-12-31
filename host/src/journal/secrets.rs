// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What the command journal does not write: the secrets of a request, found by the name of their field, and those inside
//! a web or stream address, which can stand in any field.

use super::secret;
use serde_json::{json, Value};

/// What stands in the place of a secret.
const HIDDEN: &str = "[redacted]";

/// Replaces every secret in `value`: a field named like one, and the `value` beside a `path` or `key` that names one
/// (the form of POST /api/params).
///
/// Why: a take's journal goes with its audio, and the log line of a POST (http.rs) is open to every caller of the Tap.
pub fn redact(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            let names_a_secret = ["path", "key"].iter().any(|field| fields.get(*field).and_then(Value::as_str).is_some_and(secret));
            for (name, field) in fields.iter_mut() {
                if secret(name) || (names_a_secret && name == "value") {
                    *field = json!("[redacted]");
                } else {
                    redact(field);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(redact),
        Value::String(text) => hide_in_address(text),
        _ => {}
    }
}

/// Hides the user name and password of an address (`rtsp://user:password@camera/…`), and each value of its query whose
/// name is one of a secret or ends in "key". A text that is not an address stays as it is.
fn hide_in_address(text: &mut String) {
    let Some(scheme_end) = text.find("://") else { return };
    let start = scheme_end + 3;
    let authority_end = text[start..].find(['/', '?', '#']).map_or(text.len(), |length| start + length);
    if let Some(user_length) = text[start..authority_end].rfind('@') {
        text.replace_range(start..start + user_length, HIDDEN);
    }
    let Some(query_start) = text.find('?').map(|mark| mark + 1) else { return };
    let query: Vec<String> = text[query_start..].split('&').map(hide_in_pair).collect();
    text.replace_range(query_start.., &query.join("&"));
}

/// Gives `name=value` of a query, with the value hidden when the name is one of a secret.
fn hide_in_pair(pair: &str) -> String {
    match pair.split_once('=') {
        Some((name, _)) if secret(name) || name.to_ascii_lowercase().ends_with("key") => format!("{name}={HIDDEN}"),
        _ => pair.to_string(),
    }
}

#[cfg(test)]
mod tests {
    use super::super::COMMAND_ROUTES;
    use super::redact;
    use serde_json::json;

    #[test]
    fn an_address_loses_its_secrets_only() {
        let mut body = json!({
            "source": "rtsp://operator:hunter1@192.0.2.9:554/live?channel=1",
            "list": ["https://example.test/whip?stream_key=hunter2&layer=2&access_token=hunter3", "rtmp://hunter4@example.test"],
            "label": "VOX? token=no address", "mail": "someone@example.test", "community": "hunter5", "stream_key": "hunter6",
        });
        redact(&mut body);
        assert_eq!(body, json!({
            "source": "rtsp://[redacted]@192.0.2.9:554/live?channel=1",
            "list": ["https://example.test/whip?stream_key=[redacted]&layer=2&access_token=[redacted]", "rtmp://[redacted]@example.test"],
            "label": "VOX? token=no address", "mail": "someone@example.test", "community": "[redacted]", "stream_key": "[redacted]",
        }));
    }

    /// The take of the programme, the hardware crosspoints and the picture recorder are commands too.
    #[test]
    fn the_routes_that_switch_the_programme_are_journalled() {
        for route in ["/api/changeover", "/api/hw", "/api/x-record"] {
            assert!(COMMAND_ROUTES.contains(&route), "{route}");
        }
    }
}
