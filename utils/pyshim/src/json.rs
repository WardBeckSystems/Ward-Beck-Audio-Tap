// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Python json.dumps(indent=...) and the float repr, as the MXL engine writes domain_def.json / flow_def.json.
//!
//! Why: the files and the API answers must be byte-identical to the Python. Why a separate file: the JSON writer is
//! one job. lib.rs (dumps) and the MXL engine use it.

use serde_json::Value;

/// Gives Python repr(float), with NaN and Infinity as json.dumps writes them. Why: py_json_write writes floats with it.
pub fn py_float_repr(f: f64) -> String {
    if f.is_nan() {
        return "NaN".into();
    }
    if f.is_infinite() {
        return if f > 0.0 { "Infinity".into() } else { "-Infinity".into() };
    }
    let s = format!("{:e}", f);
    let (mant, exp) = s.split_once('e').unwrap_or((&s, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let neg = mant.starts_with('-');
    let digits: String = mant.chars().filter(|c| c.is_ascii_digit()).collect();
    let mut out = String::new();
    if neg {
        out.push('-');
    }
    if (-4..16).contains(&exp) {
        if exp >= 0 {
            let e = exp as usize + 1;
            let mut d = digits.clone();
            while d.len() < e {
                d.push('0');
            }
            let (ip, fp) = d.split_at(e);
            out.push_str(ip);
            out.push('.');
            out.push_str(if fp.is_empty() { "0" } else { fp });
        } else {
            out.push_str("0.");
            for _ in 0..(-exp - 1) {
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
        out.push(if exp < 0 { '-' } else { '+' });
        out.push_str(&format!("{:02}", exp.abs()));
    }
    out
}

/// Writes a JSON string with ensure_ascii escapes. Why: Python json.dumps escapes each non-ASCII character.
fn py_json_str(out: &mut String, s: &str) {
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            '\u{8}' => out.push_str("\\b"),
            '\u{c}' => out.push_str("\\f"),
            ' '..='~' => out.push(c),
            _ => {
                let mut buf = [0u16; 2];
                for u in c.encode_utf16(&mut buf) {
                    out.push_str(&format!("\\u{:04x}", u));
                }
            }
        }
    }
    out.push('"');
}

/// Writes `v` with the Python separators, and the indent when one is given. Why: py_json_dumps calls it.
fn py_json_write(out: &mut String, v: &Value, indent: Option<usize>, level: usize) {
    match v {
        Value::Null => out.push_str("null"),
        Value::Bool(b) => out.push_str(if *b { "true" } else { "false" }),
        Value::Number(n) => {
            if n.is_i64() || n.is_u64() {
                out.push_str(&n.to_string());
            } else {
                out.push_str(&py_float_repr(n.as_f64().unwrap_or(0.0)));
            }
        }
        Value::String(s) => py_json_str(out, s),
        Value::Array(a) => {
            if a.is_empty() {
                out.push_str("[]");
                return;
            }
            out.push('[');
            for (i, item) in a.iter().enumerate() {
                match indent {
                    Some(w) => {
                        out.push_str(if i == 0 { "\n" } else { ",\n" });
                        out.push_str(&" ".repeat(w * (level + 1)));
                    }
                    None => {
                        if i > 0 {
                            out.push_str(", ");
                        }
                    }
                }
                py_json_write(out, item, indent, level + 1);
            }
            if let Some(w) = indent {
                out.push('\n');
                out.push_str(&" ".repeat(w * level));
            }
            out.push(']');
        }
        Value::Object(o) => {
            if o.is_empty() {
                out.push_str("{}");
                return;
            }
            out.push('{');
            for (i, (k, item)) in o.iter().enumerate() {
                match indent {
                    Some(w) => {
                        out.push_str(if i == 0 { "\n" } else { ",\n" });
                        out.push_str(&" ".repeat(w * (level + 1)));
                    }
                    None => {
                        if i > 0 {
                            out.push_str(", ");
                        }
                    }
                }
                py_json_str(out, k);
                out.push_str(": ");
                py_json_write(out, item, indent, level + 1);
            }
            if let Some(w) = indent {
                out.push('\n');
                out.push_str(&" ".repeat(w * level));
            }
            out.push('}');
        }
    }
}

/// Gives byte-exact Python `json.dumps(v)` (indent None: ", " / ": " separators) or `json.dump(v, f, indent=n)`,
/// with ensure_ascii escapes and the Python float repr. Why: each JSON text of the Tap is the same as the Python.
pub fn py_json_dumps(v: &Value, indent: Option<usize>) -> String {
    let mut out = String::new();
    py_json_write(&mut out, v, indent, 0);
    out
}

