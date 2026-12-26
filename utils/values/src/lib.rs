// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! How the Tap reads the loose values of a JSON (JavaScript Object Notation) request, and rounds the numbers it answers
//! (crate wbs-values).
//!
//! Why: the clients of the API (Application Programming Interface) do not all send one type. The NMOS (Networked Media
//! Open Specifications) IS-07 and IS-12 parameters and LOGIC send a switch as 1 / 0 or "on", and a web form sends a
//! number as text. These rules are the ones clients still depend on. Everything else is the standard library and
//! serde_json: see docs/PYTHON-COMPATIBILITY.md.

use serde_json::Value;

/// Tells if a value switches something on. Off: false, 0, an empty text, list or object, and null. All else is on.
///
/// Why: a switch arrives as true, as 1 or as "on".
pub fn is_switched_on(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(boolean) => *boolean,
        Value::Number(number) => number.as_f64().is_none_or(|float| float != 0.0),
        Value::String(text) => !text.is_empty(),
        Value::Array(array) => !array.is_empty(),
        Value::Object(object) => !object.is_empty(),
    }
}

/// Gives the text of a value for a name or a label: a text without its quotes, nothing for null, else the JSON text.
///
/// Why: a field such as a channel count or a clock domain is a number from one sender and a text from another.
pub fn text_of(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Reads a number from a number, or from a text that holds one. The error says what the value was.
///
/// Why: a web form sends a number as text.
pub fn number_of(value: &Value) -> Result<f64, String> {
    match value {
        Value::Number(number) => number.as_f64(),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
    .ok_or_else(|| format!("not a number: {value}"))
}

/// Reads a whole number from a number (the fraction is cut off), or from a text that holds a whole number. The error
/// says what the value was.
///
/// Why: a web form sends a number as text.
pub fn whole_number_of(value: &Value) -> Result<i64, String> {
    match value {
        Value::Number(number) => number.as_i64().or_else(|| number.as_f64().map(|float| float.trunc() as i64)),
        Value::String(text) => text.trim().parse().ok(),
        _ => None,
    }
    .ok_or_else(|| format!("not a whole number: {value}"))
}

/// Rounds to `places` decimal places: correctly rounded on the exact binary value, ties to even. A value that is not
/// finite stays as it is.
///
/// Why: the levels and times in the answers stay short. The standard library rounds to whole numbers only.
pub fn round_to_places(value: f64, places: usize) -> f64 {
    if !value.is_finite() {
        return value;
    }
    format!("{value:.places$}").parse().unwrap_or(value)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn switches() {
        for value in [json!(true), json!(1), json!("on"), json!([0]), json!({"a": 0})] {
            assert!(is_switched_on(&value), "{value}");
        }
        for value in [json!(false), json!(0), json!(0.0), json!(""), json!([]), json!({}), json!(null)] {
            assert!(!is_switched_on(&value), "{value}");
        }
    }

    #[test]
    fn texts() {
        assert_eq!(text_of(&json!("eight")), "eight");
        assert_eq!(text_of(&json!(8)), "8");
        assert_eq!(text_of(&json!(null)), "");
        assert_eq!(text_of(&json!(["8"])), "[\"8\"]");
    }

    #[test]
    fn numbers() {
        assert_eq!(whole_number_of(&json!(1000.9)), Ok(1000));
        assert_eq!(whole_number_of(&json!(" 48000 ")), Ok(48000));
        assert!(whole_number_of(&json!("1.5")).is_err());
        assert!(whole_number_of(&json!(null)).is_err());
        assert_eq!(number_of(&json!("-12.5")), Ok(-12.5));
        assert!(number_of(&json!(true)).is_err());
    }

    #[test]
    fn rounding() {
        assert_eq!(round_to_places(0.125, 2), 0.12);
        assert_eq!(round_to_places(0.375, 2), 0.38);
        assert_eq!(round_to_places(2.675, 2), 2.67);
        assert_eq!(round_to_places(-99.95, 1), -100.0); // In binary: -99.9500000000000028.
    }
}
