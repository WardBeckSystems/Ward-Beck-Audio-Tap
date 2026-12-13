// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The IS-07 tally and its messages: the Tally type, the state message, the payload, the ids and the times.
//!
//! Why it is a separate file: this file holds the IS-07 format of one tally. lib.rs holds the store of all tallies.
//! lib.rs re-exports each item, so that node.rs, wsock.rs, mqtt.rs and rx.rs use them as crate::tai, crate::Tally …

use serde_json::{json, Value};
use std::sync::Arc;

/// TAI = UTC + 37 s (the leap seconds since 1972). Why: IS-07 timestamps are TAI.
const TAI_UTC: f64 = 37.0;

/// Gives the NMOS / IS-07 timestamp "<seconds>:<nanoseconds>" (TAI) of a UTC time. Why: each message has timestamps.
pub fn tai(t: f64) -> String {
    let t = t + TAI_UTC;
    format!("{}:{}", t.trunc() as u64, ((t.fract()) * 1e9) as u64)
}

/// Gives an NMOS version "<seconds>:<nanoseconds>". Why: each IS-04 resource has a version.
pub fn version(t: f64) -> String {
    format!("{}:{}", t.trunc() as u64, ((t.fract()) * 1e9) as u64)
}

/// Gives a stable UUID (version 5 layout) from a name.
///
/// Why: the ids of a tally's source, flow and senders must stay the same after the Tap starts again.
pub fn uuid(name: &str) -> String {
    let h = |seed: u64| name.bytes().fold(seed, |h, b| (h ^ b as u64).wrapping_mul(0x0100_0000_01b3));
    let (a, b) = (h(0x6c62_272e_07bb_0142), h(0x8422_2325_cbf2_9ce4 ^ 0x1507_1507));
    let mut x = [0u8; 16];
    x[..8].copy_from_slice(&a.to_be_bytes());
    x[8..].copy_from_slice(&b.to_be_bytes());
    x[6] = (x[6] & 0x0f) | 0x50;
    x[8] = (x[8] & 0x3f) | 0x80;
    let s: String = x.iter().map(|b| format!("{b:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &s[0..8], &s[8..12], &s[12..16], &s[16..20], &s[20..32])
}

/// Gives the host name. Why: the ids and the labels start with it, so that two Taps do not share ids.
pub fn host_name() -> String {
    wbs_sdp::host_name()
}

/// Gives the IS-07 event type of a value: boolean, number or string. Why: a tally without a declared type uses it.
pub fn event_type(v: &Value) -> &'static str {
    match v {
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        _ => "string",
    }
}

/// One tally: an IS-07 event source.
///
/// Why: the store keeps one for each lamp, key, SIG and parameter. The node, the WebSocket and MQTT send them.
#[derive(Clone, Debug)]
pub struct Tally {
    pub path: String,
    pub label: String,
    /// The view or the rack that it is on ("FADERS", "SIG").
    pub group: String,
    pub value: Value,
    /// The time when the value last changed (UTC).
    pub at: f64,
    /// The time when the tally first came (the version of its IS-04 resources).
    pub born: f64,
    /// "xtm" (a lamp or a key on the face) or "tap" (what the Tap knows).
    pub from: &'static str,
    /// The revision that last changed it.
    pub rev: u64,
    /// Its IS-07 event type and /type, when the registry declares one (a number's range and unit, an enum's values).
    /// None: the type comes from the value.
    pub typed: Option<Arc<(String, Value)>>,
}

impl Tally {
    /// Gives the (source, flow, WebSocket sender, MQTT sender) ids, stable: from the host and the path.
    /// Why: the node, the messages and the API use the same ids.
    pub fn ids(&self) -> (String, String, String, String) {
        ids_of(&self.path)
    }
    /// Gives the IS-07 state message. Why: WebSocket and MQTT send it; the Events API's /state is the same.
    pub fn state(&self) -> Value {
        let (src, flow, ..) = self.ids();
        json!({
            "identity": {"source_id": src, "flow_id": flow},
            "event_type": self.event_type(),
            "timing": {"creation_timestamp": tai(wbs_common::now_f64()), "origin_timestamp": tai(self.at)},
            "payload": payload(&self.value),
            "message_type": "state",
        })
    }
    /// Gives the Events API's /state: the state message without the flow. Why: there, the identity is the source alone.
    pub fn rest_state(&self) -> Value {
        let mut m = self.state();
        m["identity"].as_object_mut().map(|o| o.remove("flow_id"));
        m
    }
    /// Gives its IS-07 event type: the registry's, else from the value. Why: the messages and the flow use it.
    pub fn event_type(&self) -> String {
        match &self.typed {
            Some(t) => t.0.clone(),
            None => event_type(&self.value).into(),
        }
    }
    /// Gives the Events API's /type: the registry's, else from the value. Why: a controller reads it to show the value.
    pub fn type_json(&self) -> Value {
        if let Some(t) = &self.typed {
            return t.1.clone();
        }
        match event_type(&self.value) {
            // A level, a fader, a count: any value, to a hundredth.
            "number" => json!({"type": "number", "min": {"value": -100_000_000, "scale": 100}, "max": {"value": 100_000_000, "scale": 100}, "step": {"value": 1, "scale": 100}}),
            t => json!({"type": t}),
        }
    }
}

/// Gives the state's payload: a number in hundredths ({value, scale: 100}, as its /type says), else the value as it is.
///
/// Why: IS-07 numbers are integers with a scale.
pub fn payload(v: &Value) -> Value {
    match v.as_f64() {
        Some(n) if v.is_number() => json!({"value": (n * 100.0).round() as i64, "scale": 100}),
        _ => json!({"value": v}),
    }
}

/// Gives a payload's value with its scale applied (a number {value, scale} is value / scale).
///
/// Why: TALLY IN and WILD read the payloads of other nodes.
pub fn value_of(p: &Value) -> Value {
    match (p["value"].as_f64(), p["scale"].as_f64()) {
        (Some(v), Some(sc)) if sc != 0.0 => json!(v / sc),
        _ => p["value"].clone(),
    }
}

/// Gives the four ids of a path. Why: set() finds the source id of a new tally without a Tally.
pub fn ids_of(path: &str) -> (String, String, String, String) {
    let k = format!("{}:{}", host_name(), path);
    (uuid(&format!("is07-source:{k}")), uuid(&format!("is07-flow:{k}")), uuid(&format!("is07-sender:{k}")), uuid(&format!("is07-sender-mqtt:{k}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_message_is_is07() {
        let t = Tally { path: "x".into(), label: "X".into(), group: "".into(), value: json!(true), at: 1.5, born: 1.0, from: "xtm", rev: 1, typed: None };
        let m = t.state();
        assert_eq!(m["message_type"], "state");
        assert_eq!(m["event_type"], "boolean");
        assert_eq!(m["payload"]["value"], true);
        assert_eq!(m["timing"]["origin_timestamp"], "38:500000000");
        assert_eq!(m["identity"]["source_id"].as_str().unwrap().len(), 36);
    }

    #[test]
    fn numbers_go_in_hundredths() {
        assert_eq!(payload(&json!(-12.5)), json!({"value": -1250, "scale": 100}));
        assert_eq!(payload(&json!(true)), json!({"value": true}));
        assert_eq!(payload(&json!("CAM 1")), json!({"value": "CAM 1"}));
        assert_eq!(value_of(&payload(&json!(-12.5))), json!(-12.5));
    }
}
