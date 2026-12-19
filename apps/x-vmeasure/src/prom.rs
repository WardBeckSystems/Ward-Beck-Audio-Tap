// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A reader of the Prometheus text exposition format (version 0.0.4), as `/metrics` of the mxl-scopes gives it.
//!
//! Why a separate file: the X775 reads its numbers from the scope's metrics (the issue: "mxl-scopes metrics
//! (Prometheus) read by the Tap"), and reading the format is one job. No crate is needed for it: a line is
//! `name{label="value",…} value [timestamp]`, `#` starts a comment (HELP, TYPE).

/// One sample: its metric name, its labels and its value.
#[derive(Clone, Debug, PartialEq)]
pub struct Sample {
    pub name: String,
    pub labels: Vec<(String, String)>,
    pub value: f64,
}

impl Sample {
    /// Gives the value of label `k`. Why: `input_state{state="running"}`.
    pub fn label(&self, k: &str) -> Option<&str> {
        self.labels.iter().find(|(n, _)| n == k).map(|(_, v)| v.as_str())
    }
}

/// Reads a value: a float, or NaN / +Inf / -Inf. Why: the format writes those words.
fn value(s: &str) -> Option<f64> {
    match s {
        "NaN" => Some(f64::NAN),
        "+Inf" | "Inf" => Some(f64::INFINITY),
        "-Inf" => Some(f64::NEG_INFINITY),
        _ => s.parse().ok(),
    }
}

/// Reads the labels between `{` and `}` from `s` (after the `{`). Gives the labels and the rest after `}`.
/// Why: a label value may hold `,`, `}` and the escapes \" \\ \n.
fn labels(s: &str) -> Option<(Vec<(String, String)>, &str)> {
    let mut out = Vec::new();
    let mut rest = s.trim_start();
    loop {
        if let Some(r) = rest.strip_prefix('}') {
            return Some((out, r));
        }
        let eq = rest.find('=')?;
        let name = rest[..eq].trim().to_string();
        let mut chars = rest[eq + 1..].trim_start().char_indices();
        let after_eq = rest[eq + 1..].trim_start();
        if chars.next()?.1 != '"' {
            return None;
        }
        let mut v = String::new();
        let mut end = None;
        let mut esc = false;
        for (i, c) in chars {
            if esc {
                v.push(if c == 'n' { '\n' } else { c });
                esc = false;
            } else if c == '\\' {
                esc = true;
            } else if c == '"' {
                end = Some(i + 1);
                break;
            } else {
                v.push(c);
            }
        }
        out.push((name, v));
        rest = after_eq[end?..].trim_start();
        rest = rest.strip_prefix(',').unwrap_or(rest).trim_start();
    }
}

/// Reads a whole exposition. Lines that are not samples are skipped. Why: the meter reads `/metrics` five times a
/// second; an unknown line must not stop it.
pub fn parse(text: &str) -> Vec<Sample> {
    let mut out = Vec::new();
    for line in text.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        let name_end = l.find(|c: char| c == '{' || c.is_whitespace()).unwrap_or(l.len());
        let name = l[..name_end].to_string();
        let (labels, rest) = if l[name_end..].starts_with('{') {
            match labels(&l[name_end + 1..]) {
                Some(x) => x,
                None => continue,
            }
        } else {
            (Vec::new(), &l[name_end..])
        };
        let Some(v) = rest.split_whitespace().next().and_then(value) else { continue };
        out.push(Sample { name, labels, value: v });
    }
    out
}

/// Gives the value of the first sample of `name` (with no label test). Why: the gauges of the luma.
pub fn gauge(s: &[Sample], name: &str) -> Option<f64> {
    s.iter().find(|x| x.name == name).map(|x| x.value).filter(|v| v.is_finite())
}

/// Gives the label `label` of the sample of `name` whose value is 1 (an enum gauge). Why: `input_state{state=…} 1`.
pub fn state(s: &[Sample], name: &str, label: &str) -> Option<String> {
    s.iter().find(|x| x.name == name && x.value == 1.0).and_then(|x| x.label(label)).map(String::from)
}
