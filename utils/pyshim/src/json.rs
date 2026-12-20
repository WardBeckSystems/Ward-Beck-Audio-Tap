// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Python json.dumps(indent=...) and the float repr, as the MXL (Media eXchange Layer) engine writes domain_def.json / flow_def.json.
//!
//! Why: the files and the API (Application Programming Interface) answers must be byte-identical to the Python. Why a separate file: the JSON (JavaScript Object Notation) writer is
//! one job. lib.rs (dumps) and the MXL engine use it.

use serde_json::Value;

/// Gives Python repr(float), with NaN and Infinity as json.dumps writes them. Why: json_write writes floats with it.
pub fn python_float_repr(value: f64) -> String {
    if value.is_nan() {
        return "NaN".into();
    }
    if value.is_infinite() {
        return if value > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    let scientific = format!("{:e}", value);
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let negative = mantissa.starts_with('-');
    let digits: String = mantissa.chars().filter(|character| character.is_ascii_digit()).collect();
    let mut out = String::new();
    if negative {
        out.push('-');
    }
    if (-4..16).contains(&exponent) {
        if exponent >= 0 {
            let integer_length = exponent as usize + 1;
            let mut padded_digits = digits.clone();
            while padded_digits.len() < integer_length {
                padded_digits.push('0');
            }
            let (integer_part, fraction_part) = padded_digits.split_at(integer_length);
            out.push_str(integer_part);
            out.push('.');
            out.push_str(if fraction_part.is_empty() { "0" } else { fraction_part });
        } else {
            out.push_str("0.");
            for _ in 0..(-exponent - 1) {
                out.push('0');
            }
            out.push_str(&digits);
        }
    } else {
        out.push_str(&digits[..1]);
        if digits.len() > 1 {
            out.push('.');
            out.push_str(&digits[1..]);
        }
        out.push('e');
        out.push(if exponent < 0 { '-' } else { '+' });
        out.push_str(&format!("{:02}", exponent.abs()));
    }
    out
}

/// Writes a JSON string with ensure_ascii escapes. Why: Python json.dumps escapes each non-ASCII (American Standard Code for Information Interchange) character.
fn json_string(out: &mut String, text: &str) {
    out.push('"');
    for character in text.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(character),
            _ => {
                let mut utf16_units = [0u16; 2];
                for unit in character.encode_utf16(&mut utf16_units) {
                    out.push_str(&format!("\\u{:04x}", unit));
                }
            }
        }
    }
    out.push('"');
}

/// Writes `value` with the Python separators, and the indent when one is given. Why: python_json_dumps calls it.
fn json_write(out: &mut String, value: &Value, indent: Option<usize>, level: usize) {
    match value {
        Value::Null => out.push_str("null"),
        Value::Bool(boolean) => out.push_str(if *boolean { "true" } else { "false" }),
        Value::Number(number) => {
            if number.is_i64() || number.is_u64() {
                out.push_str(&number.to_string());
            } else {
                out.push_str(&python_float_repr(number.as_f64().unwrap_or(0.0)));
            }
        }
        Value::String(text) => json_string(out, text),
        Value::Array(array) => {
            if array.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push('[');
            for (item_index, item) in array.iter().enumerate() {
                match indent {
                    Some(indent_width) => {
                        out.push_str(if item_index == 0 { "\n" } else { ",\n" });
                        out.push_str(&" ".repeat(indent_width * (level + 1)));
                    }
                    None => {
                        if item_index > 0 {
                            out.push_str(", ");
                        }
                    }
                }
                json_write(out, item, indent, level + 1);
            }
            if let Some(indent_width) = indent {
                out.push('\n');
                out.push_str(&" ".repeat(indent_width * level));
            }
            out.push(']');
        }
        Value::Object(object) => {
            if object.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push('{');
            for (item_index, (key, item)) in object.iter().enumerate() {
                match indent {
                    Some(indent_width) => {
                        out.push_str(if item_index == 0 { "\n" } else { ",\n" });
                        out.push_str(&" ".repeat(indent_width * (level + 1)));
                    }
                    None => {
                        if item_index > 0 {
                            out.push_str(", ");
                        }
                    }
                }
                json_string(out, key);
                out.push_str(": ");
                json_write(out, item, indent, level + 1);
            }
            if let Some(indent_width) = indent {
                out.push('\n');
                out.push_str(&" ".repeat(indent_width * level));
            }
            out.push('}');
        }
    }
}

/// Gives byte-exact Python `json.dumps(value)` (indent None: ", " / ": " separators) or `json.dump(v, f, indent=n)`,
/// with ensure_ascii escapes and the Python float repr. Why: each JSON text of the Tap is the same as the Python.
pub fn python_json_dumps(value: &Value, indent: Option<usize>) -> String {
    let mut out = String::new();
    json_write(&mut out, value, indent, 0);
    out
}

