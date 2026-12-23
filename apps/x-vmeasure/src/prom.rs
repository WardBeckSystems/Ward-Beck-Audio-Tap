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
    pub fn label(&self, key: &str) -> Option<&str> {
        self.labels.iter().find(|(name, _)| name == key).map(|(_, value)| value.as_str())
    }
}

/// Reads a value: a float, or NaN / `+Inf` / `-Inf`. Why: the format writes those words.
fn value(text: &str) -> Option<f64> {
    match text {
        "NaN" => Some(f64::NAN),
        "+Inf" | "Inf" => Some(f64::INFINITY),
        "-Inf" => Some(f64::NEG_INFINITY),
        _ => text.parse().ok(),
    }
}

/// Reads the labels between `{` and `}` from `s` (after the `{`). Gives the labels and the rest after `}`.
/// Why: a label value may hold `,`, `}` and the escapes \" \\ \n.
fn labels(text: &str) -> Option<(Vec<(String, String)>, &str)> {
    let mut out = Vec::new();
    let mut rest = text.trim_start();
    loop {
        if let Some(after) = rest.strip_prefix('}') {
            return Some((out, after));
        }
        let equals = rest.find('=')?;
        let name = rest[..equals].trim().to_string();
        let mut chars = rest[equals + 1..].trim_start().char_indices();
        let after_equals = rest[equals + 1..].trim_start();
        if chars.next()?.1 != '"' {
            return None;
        }
        let mut value = String::new();
        let mut end = None;
        let mut escaped = false;
        for (position, character) in chars {
            if escaped {
                value.push(if character == 'n' { '\n' } else { character });
                escaped = false;
            } else if character == '\\' {
                escaped = true;
            } else if character == '"' {
                end = Some(position + 1);
                break;
            } else {
                value.push(character);
            }
        }
        out.push((name, value));
        rest = after_equals[end?..].trim_start();
        rest = rest.strip_prefix(',').unwrap_or(rest).trim_start();
    }
}

/// Reads a whole exposition. Lines that are not samples are skipped. Why: the meter reads `/metrics` five times a
/// second; an unknown line must not stop it.
pub fn parse(text: &str) -> Vec<Sample> {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let name_end = trimmed.find(|character: char| character == '{' || character.is_whitespace()).unwrap_or(trimmed.len());
        let name = trimmed[..name_end].to_string();
        let (labels, rest) = if trimmed[name_end..].starts_with('{') {
            match labels(&trimmed[name_end + 1..]) {
                Some(parsed) => parsed,
                None => continue,
            }
        } else {
            (Vec::new(), &trimmed[name_end..])
        };
        let Some(number) = rest.split_whitespace().next().and_then(value) else { continue };
        out.push(Sample { name, labels, value: number });
    }
    out
}

/// Gives the value of the first sample of `name` (with no label test). Why: the gauges of the luma.
pub fn gauge(samples: &[Sample], name: &str) -> Option<f64> {
    samples.iter().find(|sample| sample.name == name).map(|sample| sample.value).filter(|number| number.is_finite())
}

/// Gives the label `label` of the sample of `name` whose value is 1 (an enum gauge). Why: `input_state{state=…} 1`.
pub fn state(samples: &[Sample], name: &str, label: &str) -> Option<String> {
    samples.iter().find(|sample| sample.name == name && sample.value == 1.0).and_then(|sample| sample.label(label)).map(String::from)
}
