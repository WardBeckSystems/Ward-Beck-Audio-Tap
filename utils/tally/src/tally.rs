// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The IS-07 tally and its messages: the Tally type, the state message, the payload, the ids and the times.
//!
//! Why it is a separate file: this file holds the IS-07 format of one tally. lib.rs holds the store of all tallies.
//! lib.rs re-exports each item, so that node.rs, wsock.rs, mqtt.rs and rx.rs use them as crate::tai, crate::Tally …

use serde_json::{json, Value};
use std::sync::Arc;

/// TAI (International Atomic Time) = UTC (Coordinated Universal Time) + 37 seconds (the leap seconds since 1972).
/// Why: IS-07 timestamps are TAI.
const TAI_MINUS_UTC: f64 = 37.0;

/// Gives the NMOS (Networked Media Open Specifications) / IS-07 timestamp "<seconds>:<nanoseconds>" (TAI) of a UTC
/// time. Why: each message has timestamps.
pub fn tai(utc_seconds: f64) -> String {
    let tai_seconds = utc_seconds + TAI_MINUS_UTC;
    format!("{}:{}", tai_seconds.trunc() as u64, ((tai_seconds.fract()) * 1e9) as u64)
}

/// Gives an NMOS version "<seconds>:<nanoseconds>". Why: each IS-04 resource has a version.
pub fn version(seconds: f64) -> String {
    format!("{}:{}", seconds.trunc() as u64, ((seconds.fract()) * 1e9) as u64)
}

/// Gives a stable UUID (Universally Unique Identifier) (version 5 layout) from a name.
///
/// Why: the ids of a tally's source, flow and senders must stay the same after the Tap starts again.
pub fn uuid(name: &str) -> String {
    let hash = |seed: u64| name.bytes().fold(seed, |state, byte| (state ^ byte as u64).wrapping_mul(0x0100_0000_01b3));
    let (first_half, second_half) = (hash(0x6c62_272e_07bb_0142), hash(0x8422_2325_cbf2_9ce4 ^ 0x1507_1507));
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&first_half.to_be_bytes());
    bytes[8..].copy_from_slice(&second_half.to_be_bytes());
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let digits: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &digits[0..8], &digits[8..12], &digits[12..16], &digits[16..20], &digits[20..32])
}

/// Gives the host name. Why: the ids and the labels start with it, so that two Taps do not share ids.
pub fn host_name() -> String {
    wbs_sdp::host_name()
}

/// Gives the IS-07 event type of a value: boolean, number or string. Why: a tally without a declared type uses it.
pub fn event_type(value: &Value) -> &'static str {
    match value {
        Value::Bool(_) => "boolean",
        Value::Number(_) => "number",
        _ => "string",
    }
}

/// One tally: an IS-07 event source.
///
/// Why: the store keeps one for each lamp, key, Signal Presence reading and parameter. The node, the WebSocket and MQTT
/// (Message Queuing Telemetry Transport) send them.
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
    /// Why: the node, the messages and the API (Application Programming Interface) use the same ids.
    pub fn ids(&self) -> (String, String, String, String) {
        ids_of(&self.path)
    }
    /// Gives the IS-07 state message. Why: WebSocket and MQTT send it; the Events API's /state is the same.
    pub fn state(&self) -> Value {
        let (source_id, flow, ..) = self.ids();
        json!({
            "identity": {"source_id": source_id, "flow_id": flow},
            "event_type": self.event_type(),
            "timing": {"creation_timestamp": tai(wbs_common::now_f64()), "origin_timestamp": tai(self.at)},
            "payload": payload(&self.value),
            "message_type": "state",
        })
    }
    /// Gives the Events API's /state: the state message without the flow. Why: there, the identity is the source alone.
    pub fn rest_state(&self) -> Value {
        let mut message = self.state();
        message["identity"].as_object_mut().map(|identity| identity.remove("flow_id"));
        message
    }
    /// Gives its IS-07 event type: the registry's, else from the value. Why: the messages and the flow use it.
    pub fn event_type(&self) -> String {
        match &self.typed {
            Some(declared) => declared.0.clone(),
            None => event_type(&self.value).into(),
        }
    }
    /// Gives the Events API's /type: the registry's, else from the value. Why: a controller reads it to show the value.
    pub fn type_json(&self) -> Value {
        if let Some(declared) = &self.typed {
            return declared.1.clone();
        }
        match event_type(&self.value) {
            // A level, a fader, a count: any value, to a hundredth.
            "number" => json!({"type": "number", "min": {"value": -100_000_000, "scale": 100}, "max": {"value": 100_000_000, "scale": 100}, "step": {"value": 1, "scale": 100}}),
            other => json!({"type": other}),
        }
    }
}

/// Gives the state's payload: a number in hundredths ({value, scale: 100}, as its /type says), else the value as it is.
///
/// Why: IS-07 numbers are integers with a scale.
pub fn payload(value: &Value) -> Value {
    match value.as_f64() {
        Some(number) if value.is_number() => json!({"value": (number * 100.0).round() as i64, "scale": 100}),
        _ => json!({"value": value}),
    }
}

/// Gives a payload's value with its scale applied (a number {value, scale} is value / scale).
///
/// Why: TALLY IN and WILD read the payloads of other nodes.
pub fn value_of(payload: &Value) -> Value {
    match (payload["value"].as_f64(), payload["scale"].as_f64()) {
        (Some(value), Some(scale)) if scale != 0.0 => json!(value / scale),
        _ => payload["value"].clone(),
    }
}

/// Gives the four ids of a path. Why: set() finds the source id of a new tally without a Tally.
pub fn ids_of(path: &str) -> (String, String, String, String) {
    let key = format!("{}:{}", host_name(), path);
    (
        uuid(&format!("is07-source:{key}")),
        uuid(&format!("is07-flow:{key}")),
        uuid(&format!("is07-sender:{key}")),
        uuid(&format!("is07-sender-mqtt:{key}")),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn state_message_is_is07() {
        let tally = Tally { path: "x".into(), label: "X".into(), group: "".into(), value: json!(true), at: 1.5, born: 1.0, from: "xtm", rev: 1, typed: None };
        let message = tally.state();
        assert_eq!(message["message_type"], "state");
        assert_eq!(message["event_type"], "boolean");
        assert_eq!(message["payload"]["value"], true);
        assert_eq!(message["timing"]["origin_timestamp"], "38:500000000");
        assert_eq!(message["identity"]["source_id"].as_str().unwrap().len(), 36);
    }

    #[test]
    fn numbers_go_in_hundredths() {
        assert_eq!(payload(&json!(-12.5)), json!({"value": -1250, "scale": 100}));
        assert_eq!(payload(&json!(true)), json!({"value": true}));
        assert_eq!(payload(&json!("CAM 1")), json!({"value": "CAM 1"}));
        assert_eq!(value_of(&payload(&json!(-12.5))), json!(-12.5));
    }
}
