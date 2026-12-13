// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The value helpers: truth and number of a JSON value, the fields and inputs of a Blockly block, the tally
//! patterns, the JSON pointers and the IS-07 / IS-12 values.
//!
//! Why a separate file: these helpers read values and do not run blocks. The interpreter (blocks.rs) and the
//! events (events.rs) both use them.

use crate::State;
use serde_json::Value;

/// Gives a value as a truth: a boolean as it is, a number when not 0, a string when not empty and not "false".
///
/// Why: the IF, the logic blocks and the tallies all need one rule for "on".
pub fn truth(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().unwrap_or(0.0) != 0.0,
        Value::String(s) => !s.is_empty() && s != "false",
        Value::Null => false,
        _ => true,
    }
}

/// Gives a value as a number: true is 1, a string is parsed, anything else is 0.
///
/// Why: the math and compare blocks take any value.
pub(crate) fn num(v: &Value) -> f64 {
    match v {
        Value::Bool(b) => *b as u8 as f64,
        Value::Number(n) => n.as_f64().unwrap_or(0.0),
        Value::String(s) => s.trim().parse().unwrap_or(0.0),
        _ => 0.0,
    }
}

/// Gives the field `k` of a Blockly block, or null. Why: `fs` and `fnum` read the fields through it.
fn field(b: &Value, k: &str) -> Value {
    b.pointer(&format!("/fields/{k}")).cloned().unwrap_or(Value::Null)
}

/// Gives the field `k` of a block as text (empty when missing). Why: most block fields are text (paths, names).
pub(crate) fn fs(b: &Value, k: &str) -> String {
    match field(b, k) {
        Value::String(s) => s,
        Value::Null => String::new(),
        v => v.to_string(),
    }
}

/// Gives the field `k` of a block as a number. Why: the number fields (MS, OID, CH …) use it.
pub(crate) fn fnum(b: &Value, k: &str) -> f64 {
    num(&field(b, k))
}

/// Gives the block in the input `k` of a block: the block, else its shadow.
///
/// Why: Blockly keeps a default value as a shadow block when the user put no block in the input.
pub(crate) fn input<'a>(b: &'a Value, k: &str) -> Option<&'a Value> {
    let i = b.pointer(&format!("/inputs/{k}"))?;
    i.get("block").or_else(|| i.get("shadow"))
}

/// Compares a tally path with a pattern such as `faders/*/CH ON`. `*` is one part (and a wildcard in a part);
/// `**` is any number of parts.
///
/// Why: the "when tally" and "any of" blocks watch many tallies with one pattern.
pub fn matches(pattern: &str, path: &str) -> bool {
    /// Compares the parts in order. Why: `**` needs a recursive match.
    fn go(p: &[&str], s: &[&str]) -> bool {
        match (p.first(), s.first()) {
            (None, None) => true,
            (Some(&"**"), _) => go(&p[1..], s) || (!s.is_empty() && go(p, &s[1..])),
            (Some(a), Some(b)) => glob(a, b) && go(&p[1..], &s[1..]),
            _ => false,
        }
    }
    /// Compares one part with `*` wildcards. Why: a part such as `wbs-*` matches many flow names.
    fn glob(p: &str, s: &str) -> bool {
        if !p.contains('*') {
            return p == s;
        }
        let parts: Vec<&str> = p.split('*').collect();
        let mut rest = s;
        for (i, part) in parts.iter().enumerate() {
            if i == 0 {
                if !rest.starts_with(part) {
                    return false;
                }
                rest = &rest[part.len()..];
            } else if i == parts.len() - 1 {
                return rest.ends_with(part);
            } else if let Some(at) = rest.find(part) {
                rest = &rest[at + part.len()..];
            } else {
                return false;
            }
        }
        true
    }
    let p: Vec<&str> = pattern.split('/').collect();
    let s: Vec<&str> = path.split('/').collect();
    go(&p, &s)
}

/// Gives the value at a JSON pointer. The pointer can also use dots ("channels.2.level_db").
///
/// Why: the "API value" blocks let the user type a path with dots, which is easier to read.
pub(crate) fn pointer<'a>(v: &'a Value, ptr: &str) -> Option<&'a Value> {
    if ptr.is_empty() {
        return Some(v);
    }
    if ptr.starts_with('/') {
        v.pointer(ptr)
    } else {
        v.pointer(&format!("/{}", ptr.replace('.', "/")))
    }
}

/// Gives the value of property `prop` of object `oid` in an IS-12 device's object list, or null.
///
/// Why: the "IS-12 value" block and the "when IS-12" event read a property this way.
pub(crate) fn is12_prop(dev: Option<&Value>, oid: u64, prop: &str) -> Value {
    dev.and_then(|d| d.as_array())
        .and_then(|objs| objs.iter().find(|o| o["oid"].as_u64() == Some(oid)))
        .and_then(|o| o["props"].as_array())
        .and_then(|ps| ps.iter().find(|p| p["name"] == prop))
        .map(|p| p["value"].clone())
        .unwrap_or(Value::Null)
}

/// Gives the state of an outside IS-07 source: TALLY IN (the source that the IS-07 module subscribes to) or a
/// sender in the WILD list.
///
/// Why: the "IS-07 value" block and the "when IS-07" event read the outside tallies this way.
pub(crate) fn is07_value(s: &State, source: &str) -> Value {
    if source == "TALLY IN" || s.rx["source_id"].as_str() == Some(source) {
        return s.rx["value"].clone();
    }
    s.wild
        .as_array()
        .and_then(|w| w.iter().find(|x| x["source_id"].as_str() == Some(source) || x["id"].as_str() == Some(source) || x["label"].as_str() == Some(source)))
        .map(|x| x.get("value").or_else(|| x.get("state")).cloned().unwrap_or(Value::Null))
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
        let v = json!({"channels": [{"level_db": -10.0}, {"level_db": -3.5}]});
        assert_eq!(pointer(&v, "channels.1.level_db"), Some(&json!(-3.5)));
        assert_eq!(pointer(&v, "/channels/0/level_db"), Some(&json!(-10.0)));
    }
}
