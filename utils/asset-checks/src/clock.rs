// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The clock of the recorder. SPROCKETS writes in each take whether the clock of its computer followed the network time, and
//! each change of that (WardBeckSystems/WBSps.ca-Site-building-tools#142). Recorders of other makers do not say it.
//!
//! The record keeps the first 8192 characters of a text, so a value can be cut. Each part is therefore read on its own.

use crate::fields::{field, shown};
use crate::Limits;
use serde_json::{json, Value};
use wbs_ingest::Headers;

pub(crate) fn check(headers: &Headers, limits: &Limits, faults: &mut Vec<String>) {
    let Some(context) = field(headers, "WARD_BECK/CAPTURE_CONTEXT") else { return };
    let clock = clock_of(context).unwrap_or_default();
    if limits.needs_synchronized_clock {
        if clock["synchronized"] == json!(false) {
            faults.push("the clock of the recorder did not follow the network time when the take started".into());
        }
        let changes = field(headers, "WARD_BECK/CAPTURE_CHANGES").map(changes_of).unwrap_or_default();
        if let Some(lost) = changes.iter().find(|change| change["what"] == json!("clock/synchronized") && change["now"] == json!(false)) {
            faults.push(format!("the clock of the recorder lost the network time during the take, about {} samples after its start", lost["sample"].as_u64().unwrap_or_default()));
        }
    }
    let offset = clock["offset"].as_str().unwrap_or_default();
    if seconds_of(offset).is_some_and(|seconds| seconds.abs() > limits.clock_offset_seconds) {
        faults.push(format!("the clock of the recorder was {} off the network time, more than {} s", shown(offset), limits.clock_offset_seconds));
    }
}

/// Gives the first value in `text`, and the bytes that it takes. What comes after it can be anything.
fn first_value(text: &str) -> Option<(Value, usize)> {
    let mut values = serde_json::Deserializer::from_str(text).into_iter();
    let value = values.next()?.ok()?;
    Some((value, values.byte_offset()))
}

/// Gives the clock of a capture context. Inside a text of the context a quotation mark has a backslash before it, so this
/// name with its marks is only the name of a value.
fn clock_of(context: &str) -> Option<Value> {
    first_value(context.split_once("\"clock\":")?.1).map(|(clock, _)| clock)
}

/// Gives the changes, up to the place where the text is cut.
fn changes_of(text: &str) -> Vec<Value> {
    let mut changes = Vec::new();
    let mut rest = text.strip_prefix('[').unwrap_or_default();
    while let Some((change, length)) = first_value(rest) {
        changes.push(change);
        rest = rest[length..].trim_start().trim_start_matches(',');
    }
    changes
}

/// Reads an offset as the programs for the network time write it: `+259us`, `-1.5ms`, `0.000012 seconds`. None: another form.
fn seconds_of(text: &str) -> Option<f64> {
    let text = text.trim();
    let unit_at = text.find(|character: char| character.is_alphabetic() || character == ' ')?;
    let factor = match text[unit_at..].trim() {
        "ns" => 1e-9,
        "us" | "µs" | "μs" => 1e-6,
        "ms" => 1e-3,
        "s" | "sec" | "seconds" => 1.0,
        "min" => 60.0,
        _ => return None,
    };
    text[..unit_at].parse::<f64>().ok().map(|number| number * factor)
}
