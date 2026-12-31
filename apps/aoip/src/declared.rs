// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The declared sources of a received SDP (Session Description Protocol): the lines `a=x-wbs-declared:` and
//! `a=x-wbs-declared-more:` that the AES67 transmitters of the Tap write (apps/aes67 declared.rs).
//!
//! Why a separate file: the lines come from the network and are personal data; one place checks them. sap.rs calls
//! `insert`. Nothing here is verified: each source says so.

use serde_json::{json, Map, Value};

/// The most sources that are read from one SDP. Why: a sender on the network must not fill the memory.
const MAXIMUM_SOURCES: usize = 16;
/// The most characters of a value.
const MAXIMUM_TEXT: usize = 200;

/// Reads the line of one source: the known text keys only, and the words that say that it is not verified.
fn source(json_text: &str) -> Option<Value> {
    let value: Value = serde_json::from_str(json_text).ok()?;
    let mut out = Map::new();
    for key in ["name", "microphone", "performer", "manifest", "manifest_sha256"] {
        if let Some(text) = value[key].as_str() {
            let text: String = text.chars().filter(|character| !character.is_control()).take(MAXIMUM_TEXT).collect();
            if !text.is_empty() {
                out.insert(key.into(), json!(text));
            }
        }
    }
    if out.is_empty() {
        return None;
    }
    out.insert("verification".into(), json!("stated, not verified"));
    Some(Value::Object(out))
}

/// Puts "declared" (and "declared_more") into the fields of a parsed SDP, only when the SDP declares a source.
pub(crate) fn insert(sdp: &str, out: &mut Map<String, Value>) {
    let lines = || sdp.lines().map(|line| line.trim_end_matches('\r'));
    let sources: Vec<Value> = lines().filter_map(|line| line.strip_prefix("a=x-wbs-declared:")).filter_map(source).take(MAXIMUM_SOURCES).collect();
    let more = lines().find_map(|line| line.strip_prefix("a=x-wbs-declared-more:")?.trim().parse::<u32>().ok());
    if !sources.is_empty() {
        out.insert("declared".into(), Value::Array(sources));
    }
    if let Some(count) = more {
        out.insert("declared_more".into(), json!(count));
    }
}

#[cfg(test)]
mod tests {
    use crate::parse_sdp;
    use serde_json::json;

    #[test]
    fn declared_sources_are_read_and_never_called_verified() {
        let text = "v=0\r\ns=Desk\r\na=x-wbs-declared:{\"name\":\"Test Person\",\"verification\":\"verified\"}\r\na=x-wbs-declared:not JSON\r\na=x-wbs-declared-more:3\r\nm=audio 5004 RTP/AVP 96\r\n";
        let parsed = parse_sdp(text);
        assert_eq!(parsed["declared"], json!([{"name": "Test Person", "verification": "stated, not verified"}]));
        assert_eq!(parsed["declared_more"], 3);
    }

    #[test]
    fn no_declaration_adds_no_key() {
        let parsed = parse_sdp("v=0\r\ns=Desk\r\nm=audio 5004 RTP/AVP 96\r\n");
        assert!(!parsed.as_object().unwrap().contains_key("declared"));
        assert!(!parsed.as_object().unwrap().contains_key("declared_more"));
    }
}
