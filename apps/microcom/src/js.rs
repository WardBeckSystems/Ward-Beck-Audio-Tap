// Copyright (c) 2016 Tony Kuzub. All rights reserved. Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca). Distribution and reuse, in part or in any form, is strictly frowned upon; usage and permissions: 1@like.audio
//! The JavaScript (and Python) value rules the engine's answers follow, so its JSON reads exactly
//! like the browser engine's: whole numbers are integers, truthiness, int(), str().

use serde_json::Value;

/// A number as JSON.stringify writes it: a whole number has no ".0".
pub fn num(x: f64) -> Value {
    if x.is_finite() && x.fract() == 0.0 && x.abs() < 9.0e15 {
        Value::from(x as i64)
    } else {
        Value::from(x)
    }
}

/// A client's value with every whole float made an integer (3.0 reads back as 3, as in JavaScript).
pub fn norm(v: Value) -> Value {
    match v {
        Value::Number(n) if !n.is_i64() && !n.is_u64() => n.as_f64().map(num).unwrap_or(Value::Number(n)),
        Value::Array(a) => Value::Array(a.into_iter().map(norm).collect()),
        Value::Object(o) => Value::Object(o.into_iter().map(|(k, v)| (k, norm(v))).collect()),
        v => v,
    }
}

/// JavaScript truthiness (`!!x`).
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|x| x != 0.0 && !x.is_nan()).unwrap_or(false),
        Value::String(s) => !s.is_empty(),
        _ => true,
    }
}

/// JavaScript String(x) for a JSON value.
pub fn js_string(v: &Value) -> String {
    match v {
        Value::Null => "null".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(_) => norm(v.clone()).to_string(),
        Value::String(s) => s.clone(),
        Value::Array(a) => {
            a.iter().map(|x| if x.is_null() { String::new() } else { js_string(x) }).collect::<Vec<_>>().join(",")
        }
        Value::Object(_) => "[object Object]".into(),
    }
}

/// Python str(v) for the JSON value types a client can send.
pub fn py_str(v: &Value) -> String {
    match v {
        Value::Bool(true) => "True".into(),
        Value::Bool(false) => "False".into(),
        v => js_string(v),
    }
}

fn int_text(s: &str) -> Option<i64> {
    let t = s.trim();
    let digits = t.strip_prefix(['+', '-']).unwrap_or(t);
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    t.parse::<i64>().ok()
}

/// Python int(x) for JSON keys and values (strings of digits or numbers).
pub fn py_int(x: &Value) -> Result<i64, String> {
    match x {
        Value::Number(n) => n
            .as_i64()
            .or_else(|| n.as_f64().filter(|f| f.is_finite()).map(|f| f.trunc() as i64))
            .ok_or_else(|| "cannot convert to int".to_string()),
        Value::Bool(b) => Ok(*b as i64),
        v => {
            let s = js_string(v);
            int_text(&s).ok_or_else(|| format!("invalid literal for int() with base 10: '{s}'"))
        }
    }
}

/// Python int() of an object key.
pub fn py_int_key(k: &str) -> Result<i64, String> {
    int_text(k).ok_or_else(|| format!("invalid literal for int() with base 10: '{k}'"))
}

/// The host's num(): a number, or a string of digits, truncated to an integer.
pub fn host_num(x: &Value) -> Result<i64, String> {
    match x {
        Value::Number(n) => match n.as_i64() {
            Some(i) => Ok(i),
            None => n
                .as_f64()
                .filter(|f| f.is_finite())
                .map(|f| f.trunc() as i64)
                .ok_or_else(|| format!("invalid number {x}")),
        },
        Value::String(s) => int_text(s).ok_or_else(|| format!("invalid number {x}")),
        _ => Err(format!("invalid number {x}")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn javascript_rules() {
        assert_eq!(num(1.0).to_string(), "1");
        assert_eq!(num(0.7).to_string(), "0.7");
        assert_eq!(num(-0.0).to_string(), "0");
        assert_eq!(norm(json!({"x": 3.0, "y": [1.5]})), json!({"x": 3, "y": [1.5]}));
        assert!(!truthy(&json!(0)) && !truthy(&json!("")) && truthy(&json!([])));
        assert_eq!(py_str(&json!(true)), "True");
        assert_eq!(py_str(&json!(2.5)), "2.5");
        assert_eq!(py_int(&json!("2")).unwrap(), 2);
        assert_eq!(py_int(&json!(" -7 ")).unwrap(), -7);
        assert!(py_int(&json!("x")).is_err());
        assert_eq!(host_num(&json!("12")).unwrap(), 12);
        assert!(host_num(&json!(null)).is_err());
    }
}
