// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Python value semantics as the AoIP listener and the test point used them: round(), the Python string conversion,
//! truthiness, the Python integer conversion, float(), the string methods strip() / split(), maximum / minimum / sum.
//!
//! Why: the JSON (JavaScript Object Notation) and the messages of aoip / testpoint must be byte-identical to the
//! Python. Why a separate file: these value helpers are one job, apart from the socket and OS (operating system) error
//! helpers (socket.rs). socket.rs re-exports them, so callers use `wbs_pyshim::socket::*`.

use serde_json::Value;

/// Rounds as Python round(value, decimals): correctly rounded, ties to even on the exact binary value.
/// Why: the AoIP JSON must be byte-identical to the Python.
pub fn round(value: f64, decimals: usize) -> f64 {
    if !value.is_finite() {
        return value;
    }
    format!("{:.*}", decimals, value).parse().unwrap_or(value)
}

/// Gives the Python float repr (shortest round-trip, exponent outside 1e-4 .. 1e16). Why: str_of and format_general use it.
pub fn float_repr(value: f64) -> String {
    if value.is_nan() {
        return "nan".into();
    }
    if value.is_infinite() {
        return if value > 0.0 { "inf".into() } else { "-inf".into() };
    }
    if value == 0.0 {
        return if value.is_sign_negative() { "-0.0".into() } else { "0.0".into() };
    }
    let scientific = format!("{:e}", value); // For example "-1.25e-1".
    let (mantissa, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let negative = mantissa.starts_with('-');
    let digits: String = mantissa.chars().filter(|character| character.is_ascii_digit()).collect();
    let sign = if negative { "-" } else { "" };
    if (-4..16).contains(&exponent) {
        let positional = if exponent >= 0 {
            let integer_length = exponent as usize + 1;
            if digits.len() <= integer_length {
                format!("{}{}.0", digits, "0".repeat(integer_length - digits.len()))
            } else {
                format!("{}.{}", &digits[..integer_length], &digits[integer_length..])
            }
        } else {
            format!("0.{}{}", "0".repeat((-exponent - 1) as usize), digits)
        };
        format!("{sign}{positional}")
    } else {
        let scientific_mantissa = if digits.len() > 1 { format!("{}.{}", &digits[..1], &digits[1..]) } else { digits };
        format!("{sign}{scientific_mantissa}e{}{:02}", if exponent < 0 { '-' } else { '+' }, exponent.abs())
    }
}

/// Gives Python format(value, "g"), the general format (6 significant digits, no trailing zeros).
/// Why: the SDP (Session Description Protocol) rate text of the listener.
pub fn format_general(value: f64) -> String {
    if !value.is_finite() {
        return float_repr(value);
    }
    if value == 0.0 {
        return if value.is_sign_negative() { "-0".into() } else { "0".into() };
    }
    let scientific = format!("{:.5e}", value);
    let (_, exponent) = scientific.split_once('e').unwrap_or((&scientific, "0"));
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let strip = |text: String| -> String {
        if text.contains('.') {
            text.trim_end_matches('0').trim_end_matches('.').to_string()
        } else {
            text
        }
    };
    if (-4..6).contains(&exponent) {
        strip(format!("{:.*}", (5 - exponent) as usize, value))
    } else {
        let (mantissa, _) = scientific.split_once('e').unwrap_or((&scientific, ""));
        format!("{}e{}{:02}", strip(mantissa.to_string()), if exponent < 0 { '-' } else { '+' }, exponent.abs())
    }
}

/// Gives the Python string conversion of a JSON value. Why: the messages of the listener interpolate values as Python did.
pub fn str_of(value: &Value) -> String {
    match value {
        Value::Null => "None".into(),
        Value::Bool(boolean) => if *boolean { "True".into() } else { "False".into() },
        Value::Number(number) => {
            if number.is_f64() {
                float_repr(number.as_f64().unwrap_or(0.0))
            } else {
                number.to_string()
            }
        }
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Gives the Python truthiness of a JSON value. Why: the listener tests values as Python did.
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

/// Tells if `character` is a space for Python's string method isspace(). Why: strip and split use it.
pub fn is_space(character: char) -> bool {
    character.is_whitespace() || ('\x1c'..='\x1f').contains(&character)
}

/// Gives Python's string method strip(). Why: the SDP lines are stripped as in Python.
pub fn strip(text: &str) -> &str {
    text.trim_matches(is_space)
}

/// Gives Python's string method split() (no separator: split on whitespace). Why: the SDP fields are split as in
/// Python.
pub fn split_whitespace(text: &str) -> Vec<&str> {
    text.split(is_space).filter(|part| !part.is_empty()).collect()
}

/// Gives Python's string method split(None, 1). Why: an SDP attribute splits into its name and its value.
pub fn split_whitespace_once(text: &str) -> Vec<&str> {
    let text = text.trim_start_matches(is_space);
    if text.is_empty() {
        return vec![];
    }
    match text.find(is_space) {
        None => vec![text],
        Some(split_at) => {
            let rest = text[split_at..].trim_start_matches(is_space);
            if rest.is_empty() { vec![&text[..split_at]] } else { vec![&text[..split_at], rest] }
        }
    }
}

/// Tells if `text` is Python's string method isdigit(), for ASCII (American Standard Code for Information
/// Interchange) digits only (not empty). Why: the SDP number fields.
pub fn is_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())
}

/// Parses as the Python integer conversion of a string: whitespace around, optional sign, digits with single '_'
/// separators. None on an error. Why: the SDP numbers parse as in Python.
pub fn parse_int(text: &str) -> Option<i64> {
    let trimmed = strip(text);
    let (negative, body) = match trimmed.as_bytes().first() {
        Some(b'-') => (true, &trimmed[1..]),
        Some(b'+') => (false, &trimmed[1..]),
        _ => (false, trimmed),
    };
    if body.is_empty() || body.starts_with('_') || body.ends_with('_') || body.contains("__") {
        return None;
    }
    let digits: String = body.chars().filter(|&character| character != '_').collect();
    if !digits.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    let magnitude: i64 = digits.parse().ok()?;
    Some(if negative { -magnitude } else { magnitude })
}

/// Parses as Python float() of a string. None on an error. Why: the SDP numbers parse as in Python.
pub fn parse_float(text: &str) -> Option<f64> {
    let trimmed = strip(text);
    if trimmed.is_empty() || trimmed.contains("__") || trimmed.starts_with('_') || trimmed.ends_with('_') {
        return None;
    }
    let cleaned: String = trimmed.chars().filter(|&character| character != '_').collect();
    let lower = cleaned.to_ascii_lowercase();
    let body = lower.trim_start_matches(['+', '-']);
    if body == "inf" || body == "infinity" || body == "nan" {
        return lower.parse().ok().or_else(|| {
            let negative = lower.starts_with('-');
            Some(match body {
                "nan" => f64::NAN,
                _ => if negative { f64::NEG_INFINITY } else { f64::INFINITY },
            })
        });
    }
    if !cleaned.bytes().all(|byte| byte.is_ascii_digit() || matches!(byte, b'.' | b'e' | b'E' | b'+' | b'-')) {
        return None;
    }
    cleaned.parse().ok()
}

/// Gives the Python integer conversion of a JSON value. Err holds the Python exception name and text.
/// Why: the test point reports the same errors as Python.
pub fn integer_of(value: &Value) -> Result<i64, (&'static str, String)> {
    match value {
        Value::Number(number) => number
            .as_i64()
            .or_else(|| number.as_u64().map(|unsigned| unsigned as i64))
            .or_else(|| number.as_f64().map(|float| float.trunc() as i64))
            .ok_or(("ValueError", "cannot convert number".into())),
        Value::Bool(boolean) => Ok(*boolean as i64),
        Value::String(text) => parse_int(text)
            .ok_or(("ValueError", format!("invalid literal for int() with base 10: '{}'", text))),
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

/// Decodes as Python bytes.decode("ascii", "replace"). Why: a SAP (Session Announcement Protocol) packet can hold
/// bytes that are not ASCII.
pub fn decode_ascii(bytes: &[u8]) -> String {
    bytes.iter().map(|&byte| if byte < 0x80 { byte as char } else { '\u{FFFD}' }).collect()
}

/// Gives the Python built-in maximum of two values: the first wins, unless the second is greater. Why: NaN behaves as in Python.
pub fn maximum_of_two(first: f64, second: f64) -> f64 {
    if second > first { second } else { first }
}

/// Gives the Python built-in maximum of `samples`, over floats (NaN behaviour included). `samples` must not be empty.
/// Why: the test point levels are the same as in Python.
pub fn maximum_of(samples: &[f32]) -> f64 {
    let mut maximum = samples[0];
    for &sample in &samples[1..] {
        if sample > maximum {
            maximum = sample;
        }
    }
    maximum as f64
}

/// Gives the Python built-in minimum of `samples`, over floats (NaN behaviour included). `samples` must not be empty. Why: see maximum_of.
pub fn minimum_of(samples: &[f32]) -> f64 {
    let mut minimum = samples[0];
    for &sample in &samples[1..] {
        if sample < minimum {
            minimum = sample;
        }
    }
    minimum as f64
}

/// Gives the CPython 3.12 sum() of floats (Neumaier compensated summation). Why: the test point RMS (root mean
/// square) is the same as in Python.
pub fn fsum_neumaier<Values: IntoIterator<Item = f64>>(values: Values) -> f64 {
    let mut sum = 0.0f64;
    let mut compensation = 0.0f64;
    for value in values {
        let next_sum = sum + value;
        if sum.abs() >= value.abs() {
            compensation += (sum - next_sum) + value;
        } else {
            compensation += (value - next_sum) + sum;
        }
        sum = next_sum;
    }
    if compensation != 0.0 && compensation.is_finite() {
        sum += compensation;
    }
    sum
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
        assert_eq!(format_general(48.0), "48");
        assert_eq!(format_general(44.1), "44.1");
        assert_eq!(format_general(22.05), "22.05");
        assert_eq!(format_general(1234567.0), "1.23457e+06");
        assert_eq!(format_general(0.00001), "1e-05");
    }

    #[test]
    fn ints_and_splits() {
        assert_eq!(parse_int(" +5_004 "), Some(5004));
        assert_eq!(parse_int("5__0"), None);
        assert_eq!(parse_int("-"), None);
        assert_eq!(split_whitespace_once("96  L24/48000/2 "), vec!["96", "L24/48000/2 "]);
        assert_eq!(split_whitespace(" a  b "), vec!["a", "b"]);
        assert_eq!(parse_float(" 0.125 "), Some(0.125));
        assert_eq!(parse_float("1e0"), Some(1.0));
        assert_eq!(parse_float("x"), None);
    }

    #[test]
    fn neumaier() {
        let values = [1e100, 1.0, -1e100];
        assert_eq!(fsum_neumaier(values.iter().copied()), 1.0);
    }
}
