// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Python-compatible helpers (json.dumps, the Python string conversion, truthiness, round, the Python integer conversion,
//! float()) for each application (crate wbs-pyshim).
//!
//! Why: the Tap is a port of a Python daemon. The HTTP (Hypertext Transfer Protocol) API (Application Programming
//! Interface) must answer byte for byte as the Python daemon did.
//!
//!   (root)  json.dumps / string / repr / truthiness / round / integer / float
//!   json    json.dumps(indent=...) and float repr, as the MXL (Media eXchange Layer) engine writes its JSON (JavaScript
//!           Object Notation) files
//!   text    the Python string methods strip / splitlines / isspace
//!   socket  errno / exception names, if_nameindex, inet_ntop (as the AoIP listener reported them)
//!   values  the value helpers of the AoIP listener and test point (re-exported by socket)

pub mod json;
pub mod socket;
pub mod text;
mod values;
use serde_json::Value;
use std::fmt::Write as _;

/// Gives the Python truthiness of a JSON value. Why: the routes test values as Python did.
pub fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(boolean) => *boolean,
        Value::Number(number) => number.as_f64().map(|float| float != 0.0).unwrap_or(true),
        Value::String(text) => !text.is_empty(),
        Value::Array(array) => !array.is_empty(),
        Value::Object(object) => !object.is_empty(),
    }
}

/// Gives `first or fallback` on optional JSON values, as Python. Why: the routes read a value with a fallback key.
pub fn or<'value>(first: Option<&'value Value>, fallback: Option<&'value Value>) -> Option<&'value Value> {
    match first {
        Some(value) if truthy(value) => Some(value),
        _ => fallback,
    }
}

/// Gives the shortest round-trip digits and the position of the decimal point: value = 0.DIGITS x 10^decimal_point.
/// Why: repr_float builds the Python text from them.
fn digits_and_decimal_point(value: f64) -> (String, i32) {
    let scientific = format!("{:e}", value.abs()); // For example "1.7953980435718203e9".
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let digits: String = mantissa.chars().filter(|character| character.is_ascii_digit()).collect();
    let digits = digits.trim_end_matches('0').to_string();
    let digits = if digits.is_empty() { "0".to_string() } else { digits };
    (digits, exponent + 1)
}

/// Gives Python repr(float) (also the text that json.dumps writes for finite floats). Why: str_of and the reference
/// serializer use it.
pub fn repr_float(value: f64) -> String {
    if value.is_nan() {
        return "nan".into();
    }
    if value.is_infinite() {
        return if value > 0.0 { "inf".into() } else { "-inf".into() };
    }
    let sign = if value.is_sign_negative() { "-" } else { "" };
    if value == 0.0 {
        return format!("{sign}0.0");
    }
    let (digits, decimal_point) = digits_and_decimal_point(value);
    let digit_count = digits.len() as i32;
    if decimal_point > -4 && decimal_point <= 16 {
        if decimal_point <= 0 {
            format!("{sign}0.{}{}", "0".repeat((-decimal_point) as usize), digits)
        } else if decimal_point >= digit_count {
            format!("{sign}{}{}.0", digits, "0".repeat((decimal_point - digit_count) as usize))
        } else {
            format!("{sign}{}.{}", &digits[..decimal_point as usize], &digits[decimal_point as usize..])
        }
    } else {
        let exponent = decimal_point - 1;
        let mantissa = if digit_count > 1 { format!("{}.{}", &digits[..1], &digits[1..]) } else { digits.clone() };
        let exponent_sign = if exponent < 0 { '-' } else { '+' };
        format!("{sign}{mantissa}e{exponent_sign}{:02}", exponent.abs())
    }
}

/// Writes a JSON string with ensure_ascii escapes. Why: the reference serializer (dumps_local).
#[cfg_attr(not(test), allow(dead_code))]
fn json_string(out: &mut String, text: &str) {
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{08}' => out.push_str("\\b"),
            '\u{0c}' => out.push_str("\\f"),
            ' '..='~' => out.push(character),
            _ => {
                let mut utf16_units = [0u16; 2];
                for unit in character.encode_utf16(&mut utf16_units) {
                    let _ = write!(out, "\\u{:04x}", unit);
                }
            }
        }
    }
    out.push('"');
}

/// Writes `value` as Python json.dumps. Why: the reference serializer (dumps_local).
#[cfg_attr(not(test), allow(dead_code))]
fn dump_into(out: &mut String, value: &Value) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(boolean) => out.push_str(if *boolean { "true" } else { "false" }),
        Value::Number(number) => {
            if let Some(signed) = number.as_i64() {
                let _ = write!(out, "{signed}");
            } else if let Some(unsigned) = number.as_u64() {
                let _ = write!(out, "{unsigned}");
            } else {
                let float = number.as_f64().unwrap_or(0.0);
                if float.is_nan() {
                    out.push_str("NaN");
                } else if float.is_infinite() {
                    out.push_str(if float > 0.0 { "Infinity" } else { "-Infinity" });
                } else {
                    out.push_str(&repr_float(float));
                }
            }
        }
        Value::String(text) => json_string(out, text),
        Value::Array(array) => {
            out.push('[');
            for (item_index, item) in array.iter().enumerate() {
                if item_index > 0 {
                    out.push_str(", ");
                }
                dump_into(out, item);
            }
            out.push(']');
        }
        Value::Object(object) => {
            out.push('{');
            for (item_index, (key, item)) in object.iter().enumerate() {
                if item_index > 0 {
                    out.push_str(", ");
                }
                json_string(out, key);
                out.push_str(": ");
                dump_into(out, item);
            }
            out.push('}');
        }
    }
}

/// Gives Python json.dumps(value) with the default settings (", " / ": " separators, ensure_ascii).
/// The implementation is crate::json::python_json_dumps.
///
/// Why: each JSON answer of the Tap uses it.
pub fn dumps(value: &Value) -> String {
    crate::json::python_json_dumps(value, None)
}

/// Gives JSON from an independent reference serializer. Why: the tests cross-check json::python_json_dumps with it.
#[doc(hidden)]
pub fn dumps_local(value: &Value) -> String {
    let mut out = String::new();
    dump_into(&mut out, value);
    out
}

/// Gives Python repr() of a string. Why: repr and the error texts quote strings as Python did.
fn repr_string(text: &str) -> String {
    let quote = if text.contains('\'') && !text.contains('"') { '"' } else { '\'' };
    let mut out = String::new();
    out.push(quote);
    for character in text.chars() {
        match character {
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            quoted if quoted == quote => {
                out.push('\\');
                out.push(quoted);
            }
            control if (control as u32) < 0x20 || control as u32 == 0x7f => {
                let _ = write!(out, "\\x{:02x}", control as u32);
            }
            other => out.push(other),
        }
    }
    out.push(quote);
    out
}

/// Gives Python repr() of a JSON value (dict/list/str/...). Why: messages that show a dict or a list.
pub fn repr(value: &Value) -> String {
    match value {
        Value::String(text) => repr_string(text),
        Value::Array(array) => format!("[{}]", array.iter().map(repr).collect::<Vec<_>>().join(", ")),
        Value::Object(object) => format!(
            "{{{}}}",
            object.iter().map(|(key, item)| format!("{}: {}", repr_string(key), repr(item))).collect::<Vec<_>>().join(", ")
        ),
        _ => str_of(value),
    }
}

/// Gives the Python string conversion of a JSON value (the text that an f-string interpolates). Why: messages built as in Python.
pub fn str_of(value: &Value) -> String {
    match value {
        Value::Null => "None".into(),
        Value::Bool(boolean) => if *boolean { "True".into() } else { "False".into() },
        Value::Number(number) => {
            if let Some(signed) = number.as_i64() {
                signed.to_string()
            } else if let Some(unsigned) = number.as_u64() {
                unsigned.to_string()
            } else {
                repr_float(number.as_f64().unwrap_or(0.0))
            }
        }
        Value::String(text) => text.clone(),
        _ => repr(value),
    }
}

/// Gives the Python string of an optional dictionary lookup, with a default. Why: the short form of
/// dictionary.get(key, default).
pub fn string_or(value: Option<&Value>, default: &str) -> String {
    value.map(str_of).unwrap_or_else(|| default.to_string())
}

/// Rounds as Python round(value, decimals) for floats (correctly rounded, ties to even on the exact value).
/// Why: the JSON numbers must be the same as the Python.
pub fn round(value: f64, decimals: usize) -> f64 {
    if !value.is_finite() {
        return value;
    }
    format!("{:.*}", decimals, value).parse().unwrap_or(value)
}

/// Parses as the Python integer conversion of a string: whitespace around, optional sign, digits with single
/// underscores. Err holds the Python error text. Why: the query and body numbers parse as in Python.
pub fn parse_int(text: &str) -> Result<i64, String> {
    let trimmed = text.trim();
    let bad = || format!("invalid literal for int() with base 10: {}", repr_string(text));
    let (negative, body) = match trimmed.as_bytes().first() {
        Some(b'-') => (true, &trimmed[1..]),
        Some(b'+') => (false, &trimmed[1..]),
        _ => (false, trimmed),
    };
    if body.is_empty() || body.starts_with('_') || body.ends_with('_') || body.contains("__") {
        return Err(bad());
    }
    let digits: String = body.chars().filter(|character| *character != '_').collect();
    if !digits.chars().all(|character| character.is_ascii_digit()) {
        return Err(bad());
    }
    let magnitude: i64 = digits.parse().map_err(|_| bad())?;
    Ok(if negative { -magnitude } else { magnitude })
}

/// Gives the Python integer conversion of a JSON value. Why: the POST bodies parse as in Python.
pub fn integer_of(value: &Value) -> Result<i64, String> {
    match value {
        Value::Bool(boolean) => Ok(*boolean as i64),
        Value::Number(number) => {
            if let Some(signed) = number.as_i64() {
                Ok(signed)
            } else if let Some(unsigned) = number.as_u64() {
                Ok(unsigned as i64)
            } else {
                let float = number.as_f64().unwrap_or(0.0);
                if float.is_finite() { Ok(float.trunc() as i64) } else { Err("cannot convert float to integer".into()) }
            }
        }
        Value::String(text) => parse_int(text),
        _ => Err(format!("int() argument must be a string or a number, not {}", type_name(value))),
    }
}

/// Gives Python float(value) of a JSON value. Why: the POST bodies parse as in Python.
pub fn float_of(value: &Value) -> Result<f64, String> {
    match value {
        Value::Bool(boolean) => Ok(*boolean as i64 as f64),
        Value::Number(number) => Ok(number.as_f64().unwrap_or(0.0)),
        Value::String(text) => {
            let cleaned: String = text.trim().chars().filter(|character| *character != '_').collect();
            let lower = cleaned.to_ascii_lowercase();
            let lower = lower.trim_start_matches(['+', '-']);
            if matches!(lower, "inf" | "infinity" | "nan") || cleaned.parse::<f64>().is_ok() {
                cleaned.parse::<f64>().map_err(|_| String::new()).or_else(|_| {
                    let negative = cleaned.starts_with('-');
                    Ok(match lower {
                        "nan" => f64::NAN,
                        _ if negative => f64::NEG_INFINITY,
                        _ => f64::INFINITY,
                    })
                })
            } else {
                Err(format!("could not convert string to float: {}", repr_string(text)))
            }
        }
        _ => Err(format!("float() argument must be a string or a real number, not '{}'", type_name(value))),
    }
}

/// Gives the Python type name of a JSON value ("dict", "list" …). Why: the error texts name the type as Python did.
pub fn type_name(value: &Value) -> &'static str {
    match value {
        Value::Null => "NoneType",
        Value::Bool(_) => "bool",
        Value::Number(number) => if number.is_f64() { "float" } else { "int" },
        Value::String(_) => "str",
        Value::Array(_) => "list",
        Value::Object(_) => "dict",
    }
}

/// Gives the first `character_count` characters (Python text[:character_count]). Why: the log and the reports cut long
/// text.
pub fn head(text: &str, character_count: usize) -> String {
    text.chars().take(character_count).collect()
}

/// Tells if `text` is Python's string method isdigit(), for the ASCII (American Standard Code for Information
/// Interchange) text that pactl/ps print. Why: the parse of their output.
pub fn isdigit(text: &str) -> bool {
    !text.is_empty() && text.chars().all(|character| character.is_ascii_digit())
}
