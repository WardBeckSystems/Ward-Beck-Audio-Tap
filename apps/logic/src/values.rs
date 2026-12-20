// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The value helpers: truth and number of a JSON (JavaScript Object Notation) value, the fields and inputs of a Blockly block, the tally
//! patterns, the JSON pointers and the IS-07 / IS-12 values.
//!
//! Why a separate file: these helpers read values and do not run blocks. The interpreter (blocks.rs) and the
//! events (events.rs) both use them.

use crate::State;
use serde_json::Value;

/// Gives a value as a truth: a boolean as it is, a number when not 0, a string when not empty and not "false".
///
/// Why: the IF, the logic blocks and the tallies all need one rule for "on".
pub fn truth(value: &Value) -> bool {
    match value {
        Value::Bool(boolean) => *boolean,
        Value::Number(number) => number.as_f64().unwrap_or(0.0) != 0.0,
        Value::String(text) => !text.is_empty() && text != "false",
        Value::Null => false,
        _ => true,
    }
}

/// Gives a value as a number: true is 1, a string is parsed, anything else is 0.
///
/// Why: the math and compare blocks take any value.
pub(crate) fn number_of(value: &Value) -> f64 {
    match value {
        Value::Bool(boolean) => *boolean as u8 as f64,
        Value::Number(number) => number.as_f64().unwrap_or(0.0),
        Value::String(text) => text.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

/// Gives the field `key` of a Blockly block, or null. Why: `field_text` and `field_number` read the fields through it.
fn field(block: &Value, key: &str) -> Value {
    block.pointer(&format!("/fields/{key}")).cloned().unwrap_or(Value::Null)
}

/// Gives the field `key` of a block as text (empty when missing). Why: most block fields are text (paths, names).
pub(crate) fn field_text(block: &Value, key: &str) -> String {
    match field(block, key) {
        Value::String(text) => text,
        Value::Null => String::new(),
        value => value.to_string(),
    }
}

/// Gives the field `key` of a block as a number. Why: the number fields (milliseconds, OID (Object Identifier), channel …) use it.
pub(crate) fn field_number(block: &Value, key: &str) -> f64 {
    number_of(&field(block, key))
}

/// Gives the block in the input `key` of a block: the block, else its shadow.
///
/// Why: Blockly keeps a default value as a shadow block when the user put no block in the input.
pub(crate) fn input<'a>(block: &'a Value, key: &str) -> Option<&'a Value> {
    let input_entry = block.pointer(&format!("/inputs/{key}"))?;
    input_entry.get("block").or_else(|| input_entry.get("shadow"))
}

/// Compares a tally path with a pattern such as `faders/*/CH ON`. `*` is one part (and a wildcard in a part);
/// `**` is any number of parts.
///
/// Why: the "when tally" and "any of" blocks watch many tallies with one pattern.
pub fn matches(pattern: &str, path: &str) -> bool {
    /// Compares the parts in order. Why: `**` needs a recursive match.
    fn match_parts(pattern_parts: &[&str], path_parts: &[&str]) -> bool {
        match (pattern_parts.first(), path_parts.first()) {
            (None, None) => true,
            (Some(&"**"), _) => match_parts(&pattern_parts[1..], path_parts) || (!path_parts.is_empty() && match_parts(pattern_parts, &path_parts[1..])),
            (Some(pattern_part), Some(path_part)) => glob(pattern_part, path_part) && match_parts(&pattern_parts[1..], &path_parts[1..]),
            _ => false,
        }
    }
    /// Compares one part with `*` wildcards. Why: a part such as `wbs-*` matches many flow names.
    fn glob(pattern_part: &str, path_part: &str) -> bool {
        if !pattern_part.contains('*') {
            return pattern_part == path_part;
        }
        let parts: Vec<&str> = pattern_part.split('*').collect();
        let mut rest = path_part;
        for (part_index, part) in parts.iter().enumerate() {
            if part_index == 0 {
                if !rest.starts_with(part) {
                    return false;
                }
                rest = &rest[part.len()..];
            } else if part_index == parts.len() - 1 {
                return rest.ends_with(part);
            } else if let Some(at) = rest.find(part) {
                rest = &rest[at + part.len()..];
            } else {
                return false;
            }
        }
        true
    }
    let pattern_parts: Vec<&str> = pattern.split('/').collect();
    let path_parts: Vec<&str> = path.split('/').collect();
    match_parts(&pattern_parts, &path_parts)
}

/// Gives the value at a JSON pointer. The pointer can also use dots ("channels.2.level_db").
///
/// Why: the "API value" blocks let the user type a path with dots, which is easier to read.
pub(crate) fn pointer<'a>(value: &'a Value, pointer_text: &str) -> Option<&'a Value> {
    if pointer_text.is_empty() {
        return Some(value);
    }
    if pointer_text.starts_with('/') {
        value.pointer(pointer_text)
    } else {
        value.pointer(&format!("/{}", pointer_text.replace('.', "/")))
    }
}

/// Gives the value of property `prop` of object `oid` in an IS-12 device's object list, or null.
///
/// Why: the "IS-12 value" block and the "when IS-12" event read a property this way.
pub(crate) fn is12_property(device: Option<&Value>, oid: u64, property: &str) -> Value {
    device.and_then(|device_value| device_value.as_array())
        .and_then(|objects| objects.iter().find(|object| object["oid"].as_u64() == Some(oid)))
        .and_then(|object| object["props"].as_array())
        .and_then(|properties| properties.iter().find(|property_entry| property_entry["name"] == property))
        .map(|property_entry| property_entry["value"].clone())
        .unwrap_or(Value::Null)
}

/// Gives the state of an outside IS-07 source: TALLY IN (the source that the IS-07 module subscribes to) or a
/// sender in the WILD list.
///
/// Why: the "IS-07 value" block and the "when IS-07" event read the outside tallies this way.
pub(crate) fn is07_value(state_now: &State, source: &str) -> Value {
    if source == "TALLY IN" || state_now.tally_in["source_id"].as_str() == Some(source) {
        return state_now.tally_in["value"].clone();
    }
    state_now.wild
        .as_array()
        .and_then(|wild| wild.iter().find(|sender| sender["source_id"].as_str() == Some(source) || sender["id"].as_str() == Some(source) || sender["label"].as_str() == Some(source)))
        .map(|sender| sender.get("value").or_else(|| sender.get("state")).cloned().unwrap_or(Value::Null))
        .unwrap_or(Value::Null)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn patterns() {
        assert!(matches("faders/*/CH ON", "faders/M470F fader 3/CH ON"));
        assert!(!matches("faders/*/CH ON", "faders/a/b/CH ON"));
        assert!(matches("faders/**", "faders/a/b/CH ON"));
        assert!(matches("tap/sig/wbs-*", "tap/sig/wbs-arena-mix"));
        assert!(!matches("tap/sig/wbs-*", "tap/sig/other"));
        assert!(matches("a/b", "a/b"));
    }

    #[test]
    fn truths_and_pointers() {
        assert!(truth(&json!(1)) && !truth(&json!(0)) && !truth(&json!("false")) && truth(&json!("on")) && !truth(&Value::Null));
        let value = json!({"channels": [{"level_db": -10.0}, {"level_db": -3.5}]});
        assert_eq!(pointer(&value, "channels.1.level_db"), Some(&json!(-3.5)));
        assert_eq!(pointer(&value, "/channels/0/level_db"), Some(&json!(-10.0)));
    }
}
