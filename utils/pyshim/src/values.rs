// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Python value semantics as the AoIP listener and the test point used them: round(), str(), truthiness, int(),
//! float(), str.strip() / split(), max / min / sum.
//!
//! Why: the JSON and the messages of aoip / testpoint must be byte-identical to the Python. Why a separate file:
//! these value helpers are one job, apart from the socket and OS-error helpers (sock.rs). sock.rs re-exports them,
//! so callers use `wbs_pyshim::sock::*`.

use serde_json::Value;

/// Rounds as Python round(x, n): correctly rounded, ties to even on the exact binary value.
/// Why: the AoIP JSON must be byte-identical to the Python.
pub fn round(x: f64, n: usize) -> f64 {
    if !x.is_finite() {
        return x;
    }
    format!("{:.*}", n, x).parse().unwrap_or(x)
}

/// Gives the Python float repr (shortest round-trip, exponent outside 1e-4 .. 1e16). Why: str_of and fmt_g use it.
pub fn float_repr(v: f64) -> String {
    if v.is_nan() {
        return "nan".into();
    }
    if v.is_infinite() {
        return if v > 0.0 { "inf".into() } else { "-inf".into() };
    }
    if v == 0.0 {
        return if v.is_sign_negative() { "-0.0".into() } else { "0.0".into() };
    }
    let e = format!("{:e}", v); // For example "-1.25e-1".
    let (mant, exp) = e.split_once('e').unwrap_or((&e, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let neg = mant.starts_with('-');
    let digits: String = mant.chars().filter(|c| c.is_ascii_digit()).collect();
    let sign = if neg { "-" } else { "" };
    if (-4..16).contains(&exp) {
        let s = if exp >= 0 {
            let int_len = exp as usize + 1;
            if digits.len() <= int_len {
                format!("{}{}.0", digits, "0".repeat(int_len - digits.len()))
            } else {
                format!("{}.{}", &digits[..int_len], &digits[int_len..])
            }
        } else {
            format!("0.{}{}", "0".repeat((-exp - 1) as usize), digits)
        };
        format!("{sign}{s}")
    } else {
        let m = if digits.len() > 1 { format!("{}.{}", &digits[..1], &digits[1..]) } else { digits };
        format!("{sign}{m}e{}{:02}", if exp < 0 { '-' } else { '+' }, exp.abs())
    }
}

/// Gives Python format(v, "g") (6 significant digits, no trailing zeros). Why: the SDP rate text of the listener.
pub fn fmt_g(v: f64) -> String {
    if !v.is_finite() {
        return float_repr(v);
    }
    if v == 0.0 {
        return if v.is_sign_negative() { "-0".into() } else { "0".into() };
    }
    let e = format!("{:.5e}", v);
    let (_, exp) = e.split_once('e').unwrap_or((&e, "0"));
    let exp: i32 = exp.parse().unwrap_or(0);
    let strip = |s: String| -> String {
        if s.contains('.') {
            s.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            s
        }
    };
    if (-4..6).contains(&exp) {
        strip(format!("{:.*}", (5 - exp) as usize, v))
    } else {
        let (m, _) = e.split_once('e').unwrap_or((&e, ""));
        format!("{}e{}{:02}", strip(m.to_string()), if exp < 0 { '-' } else { '+' }, exp.abs())
    }
}

/// Gives Python str(value) for JSON values. Why: the messages of the listener interpolate values as Python did.
pub fn str_of(v: &Value) -> String {
    match v {
        Value::Null => "None".into(),
        Value::Bool(b) => if *b { "True".into() } else { "False".into() },
        Value::Number(n) => {
            if n.is_f64() {
                float_repr(n.as_f64().unwrap_or(0.0))
            } else {
                n.to_string()
            }
        }
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Gives the Python truthiness of a JSON value. Why: the listener tests values as Python did.
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|f| f != 0.0).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Tells if `c` is a space for Python str.isspace(). Why: strip and split use it.
pub fn is_space(c: char) -> bool {
    c.is_whitespace() || ('\x1c'..='\x1f').contains(&c)
}

/// Gives Python str.strip(). Why: the SDP lines are stripped as in Python.
pub fn strip(s: &str) -> &str {
    s.trim_matches(is_space)
}

/// Gives Python str.split() (no separator). Why: the SDP fields are split as in Python.
pub fn split_ws(s: &str) -> Vec<&str> {
    s.split(is_space).filter(|p| !p.is_empty()).collect()
}

/// Gives Python str.split(None, 1). Why: an SDP attribute splits into its name and its value.
pub fn split_ws_once(s: &str) -> Vec<&str> {
    let s = s.trim_start_matches(is_space);
    if s.is_empty() {
        return vec![];
    }
    match s.find(is_space) {
        None => vec![s],
        Some(i) => {
            let rest = s[i..].trim_start_matches(is_space);
            if rest.is_empty() { vec![&s[..i]] } else { vec![&s[..i], rest] }
        }
    }
}

/// Tells if `s` is Python str.isdigit(), for ASCII digits only (not empty). Why: the SDP number fields.
pub fn is_digits(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit())
}

/// Parses as Python int(str): whitespace around, optional sign, digits with single '_' separators. None on an error.
/// Why: the SDP numbers parse as in Python.
pub fn parse_int(s: &str) -> Option<i64> {
    let t = strip(s);
    let (neg, body) = match t.as_bytes().first() {
        Some(b'-') => (true, &t[1..]),
        Some(b'+') => (false, &t[1..]),
        _ => (false, t),
    };
    if body.is_empty() || body.starts_with('_') || body.ends_with('_') || body.contains("__") {
        return None;
    }
    let digits: String = body.chars().filter(|&c| c != '_').collect();
    if !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let v: i64 = digits.parse().ok()?;
    Some(if neg { -v } else { v })
}

/// Parses as Python float(str). None on an error. Why: the SDP numbers parse as in Python.
pub fn parse_float(s: &str) -> Option<f64> {
    let t = strip(s);
    if t.is_empty() || t.contains("__") || t.starts_with('_') || t.ends_with('_') {
        return None;
    }
    let t: String = t.chars().filter(|&c| c != '_').collect();
    let l = t.to_ascii_lowercase();
    let body = l.trim_start_matches(['+', '-']);
    if body == "inf" || body == "infinity" || body == "nan" {
        return l.parse().ok().or_else(|| {
            let neg = l.starts_with('-');
            Some(match body {
                "nan" => f64::NAN,
                _ => if neg { f64::NEG_INFINITY } else { f64::INFINITY },
            })
        });
    }
    if !t.bytes().all(|b| b.is_ascii_digit() || matches!(b, b'.' | b'e' | b'E' | b'+' | b'-')) {
        return None;
    }
    t.parse().ok()
}

/// Gives Python int(value) for a JSON value. Err holds the Python exception name and text.
/// Why: the test point reports the same errors as Python.
pub fn int_of(v: &Value) -> Result<i64, (&'static str, String)> {
    match v {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_u64().map(|u| u as i64))
            .or_else(|| n.as_f64().map(|f| f.trunc() as i64))
            .ok_or(("ValueError", "cannot convert number".into())),
        Value::Bool(b) => Ok(*b as i64),
        Value::String(s) => parse_int(s)
            .ok_or(("ValueError", format!("invalid literal for int() with base 10: '{}'", s))),
        Value::Null => Err((
            "TypeError",
            "int() argument must be a string, a bytes-like object or a real number, not 'NoneType'".into(),
        )),
        Value::Array(_) => Err((
            "TypeError",
            "int() argument must be a string, a bytes-like object or a real number, not 'list'".into(),
        )),
        Value::Object(_) => Err((
            "TypeError",
            "int() argument must be a string, a bytes-like object or a real number, not 'dict'".into(),
        )),
    }
}

/// Decodes as Python bytes.decode("ascii", "replace"). Why: a SAP packet can hold bytes that are not ASCII.
pub fn decode_ascii(b: &[u8]) -> String {
    b.iter().map(|&c| if c < 0x80 { c as char } else { '\u{FFFD}' }).collect()
}

/// Gives Python max(a, b): the first wins, unless the second is greater. Why: NaN behaves as in Python.
pub fn max2(a: f64, b: f64) -> f64 {
    if b > a { b } else { a }
}

/// Gives Python max(seq) over floats (NaN behaviour included). `seq` must not be empty.
/// Why: the test point levels are the same as in Python.
pub fn max_of(seq: &[f32]) -> f64 {
    let mut m = seq[0];
    for &v in &seq[1..] {
        if v > m {
            m = v;
        }
    }
    m as f64
}

/// Gives Python min(seq) over floats (NaN behaviour included). `seq` must not be empty. Why: see max_of.
pub fn min_of(seq: &[f32]) -> f64 {
    let mut m = seq[0];
    for &v in &seq[1..] {
        if v < m {
            m = v;
        }
    }
    m as f64
}

/// Gives the CPython 3.12 sum() of floats (Neumaier compensated summation). Why: the test point RMS is the same as in Python.
pub fn fsum_neumaier<I: IntoIterator<Item = f64>>(it: I) -> f64 {
    let mut f = 0.0f64;
    let mut c = 0.0f64;
    for x in it {
        let t = f + x;
        if f.abs() >= x.abs() {
            c += (f - t) + x;
        } else {
            c += (x - t) + f;
        }
        f = t;
    }
    if c != 0.0 && c.is_finite() {
        f += c;
    }
    f
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_matches_python() {
        assert_eq!(round(0.125, 2), 0.12);
        assert_eq!(round(0.375, 2), 0.38);
        assert_eq!(round(2.675, 2), 2.67);
        assert_eq!(round(21.3333333, 3), 21.333);
        assert_eq!(round(-0.04, 1).to_string(), "-0");
    }

    #[test]
    fn reprs() {
        assert_eq!(float_repr(1.0), "1.0");
        assert_eq!(float_repr(0.125), "0.125");
        assert_eq!(float_repr(1e16), "1e+16");
        assert_eq!(float_repr(0.0001), "0.0001");
        assert_eq!(float_repr(0.00001), "1e-05");
        assert_eq!(float_repr(123456.0), "123456.0");
        assert_eq!(fmt_g(48.0), "48");
        assert_eq!(fmt_g(44.1), "44.1");
        assert_eq!(fmt_g(22.05), "22.05");
        assert_eq!(fmt_g(1234567.0), "1.23457e+06");
        assert_eq!(fmt_g(0.00001), "1e-05");
    }

    #[test]
    fn ints_and_splits() {
        assert_eq!(parse_int(" +5_004 "), Some(5004));
        assert_eq!(parse_int("5__0"), None);
        assert_eq!(parse_int("-"), None);
        assert_eq!(split_ws_once("96  L24/48000/2 "), vec!["96", "L24/48000/2 "]);
        assert_eq!(split_ws(" a  b "), vec!["a", "b"]);
        assert_eq!(parse_float(" 0.125 "), Some(0.125));
        assert_eq!(parse_float("1e0"), Some(1.0));
        assert_eq!(parse_float("x"), None);
    }

    #[test]
    fn neumaier() {
        let v = [1e100, 1.0, -1e100];
        assert_eq!(fsum_neumaier(v.iter().copied()), 1.0);
    }
}
