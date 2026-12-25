// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The helpers that copy the numbers and the files of the Python engine: rounding, minimum and maximum, dBFS, JSON (JavaScript Object Notation) values,
//! and small file functions.
//!
//! Why a separate file: the engine was ported from Python. These helpers make the Rust answers the same as the
//! Python answers, number for number. They are not part of the ring format. lib.rs re-exports them. Users: write.rs,
//! view.rs, write.rs and apps/mxl.

use super::*;

/// Gives a flow's age as the pages show it: whole seconds below 90 s, minutes below 90 minimum, hours below 48 h, then
/// days.
///
/// Why: the answer must change at most one time each minute, not at each tick. The stream (/api/stream/flow) sends
/// an answer only when it changed. An age in 0.1 s steps made /api/mxl and /api/status (430 kilobytes) new ten times each
/// second (2026-12-11 HAR (HTTP (HyperText Transfer Protocol) Archive): 436 MB in 63 s).
pub fn shown_age(age_seconds: f64) -> f64 {
    let unit = if age_seconds < 90.0 { 1.0 } else if age_seconds < 5400.0 { 60.0 } else if age_seconds < 172800.0 { 3600.0 } else { 86400.0 };
    (age_seconds / unit).floor() * unit
}

/// Rounds like Python round(x, n): correctly rounded, half to even on the exact binary value.
///
/// It formats into a buffer on the stack and parses that back, so it does not allocate. Only a number whose text is
/// longer than the buffer (|x| above about 1e300 with many places) goes through a `String`.
///
/// Why: the bins and the API (Application Programming Interface) values must be the same as the values of the Python engine. Why no allocation: every
/// ring write rounds four bins with it, on the audio threads (docs/ELASTIC-DSP.md R4, Tap #17).
pub fn python_round(value: f64, digits: usize) -> f64 {
    use std::io::Write;
    if !value.is_finite() {
        return value;
    }
    let mut buffer = [0u8; 384];
    let mut writer: &mut [u8] = &mut buffer;
    if write!(writer, "{:.*}", digits, value).is_err() {
        return format!("{:.*}", digits, value).parse().unwrap_or(value);
    }
    let used = 384 - writer.len();
    std::str::from_utf8(&buffer[..used]).ok().and_then(|text| text.parse().ok()).unwrap_or(value)
}

/// Gives the minimum like Python `min(a, b)`: gives `first`, except when `second` < `first`. Why: the NaN cases are then the same as in Python.
#[doc(hidden)]
pub fn python_minimum(first: f64, second: f64) -> f64 {
    if second < first { second } else { first }
}

/// Gives the maximum like Python `max(a, b)`: gives `first`, except when `second` > `first`. Why: the NaN cases are then the same as in Python.
#[doc(hidden)]
pub fn python_maximum(first: f64, second: f64) -> f64 {
    if second > first { second } else { first }
}

/// Gives the minimum of a slice like Python `min(s)`. The slice must not be empty. Why: the waveform bins use it.
#[doc(hidden)]
pub fn sequence_minimum(values: &[f64]) -> f64 {
    values.iter().skip(1).fold(values[0], |minimum, &value| python_minimum(minimum, value))
}

/// Gives the maximum of a slice like Python `max(s)`. The slice must not be empty. Why: the waveform bins use it.
#[doc(hidden)]
pub fn sequence_maximum(values: &[f64]) -> f64 {
    values.iter().skip(1).fold(values[0], |maximum, &value| python_maximum(maximum, value))
}

/// Changes a linear amplitude to dBFS, rounded to 0.01 decibels. Gives −120 at 1e-6 and below.
///
/// Why: the meters of the API show dBFS, the same as the Python lambda in ring_snapshot / get_flow_levels.
#[doc(hidden)]
pub fn to_decibels(level: f64) -> f64 {
    if level > 1e-6 { python_round(20.0 * level.log10(), 2) } else { -120.0 }
}

/// Changes an f64 to a JSON number, or to null when it is not finite. Why: JSON has no NaN or infinity.
#[doc(hidden)]
pub fn json_number(value: f64) -> Value {
    serde_json::Number::from_f64(value).map(Value::Number).unwrap_or(Value::Null)
}

/// Changes a slice of f64 to a JSON array (see `json_number`). Why: the API sends the bins as arrays.
#[doc(hidden)]
pub fn json_number_list(values: &[f64]) -> Value {
    Value::Array(values.iter().map(|&value| json_number(value)).collect())
}

/// Gives the Python truth value of a JSON value. Why: the port keeps the Python `a or b` choices.
#[doc(hidden)]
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

pub use wbs_pyshim::json::{python_float_repr, python_json_dumps};

/// Writes `value` to `path` as JSON with an indent of 2, the same as Python json.dump. Why: flow_def.json must be the same as the Python file.
#[doc(hidden)]
pub fn write_json_file(path: &Path, value: &Value) -> std::io::Result<()> {
    let mut file = wbs_common::open_options_without_links().write(true).create(true).truncate(true).open(path)?;
    std::io::Write::write_all(&mut file, python_json_dumps(value, Some(2)).as_bytes())
}

/// Reads a JSON file. Gives None when the file is missing or is not JSON. Why: the scans read flow_def.json files.
#[doc(hidden)]
pub fn read_json_file(path: &Path) -> Option<Value> {
    let text = fs::read_to_string(path).ok()?;
    serde_json::from_str(&text).ok()
}

/// Gives true when `path` is a folder (Python os.path.isdir). Why: the domain scans use it.
#[doc(hidden)]
pub fn is_folder(path: &Path) -> bool {
    fs::metadata(path).map(|metadata| metadata.is_dir()).unwrap_or(false)
}

/// Gives true when `path` is a file (Python os.path.isfile). Why: the domain scans use it.
#[doc(hidden)]
pub fn is_file(path: &Path) -> bool {
    fs::metadata(path).map(|metadata| metadata.is_file()).unwrap_or(false)
}

/// Joins two path parts into a string (Python os.path.join). Why: the flow paths are strings, as in Python.
#[doc(hidden)]
pub fn join(first: &str, second: &str) -> String {
    Path::new(first).join(second).to_string_lossy().into_owned()
}

/// Gives the time, in Unix seconds, when the flow appeared. This is the birth time of the folder when the file
/// system keeps one (tmpfs does). Else it is the modification time of flow_def.json (written one time, at create).
///
/// Why: the pages show the age of each flow (`shown_age`).
#[doc(hidden)]
pub fn flow_started_at(flow_folder: &Path) -> Option<f64> {
    let seconds_of = |time: std::time::SystemTime| time.duration_since(std::time::UNIX_EPOCH).ok().map(|duration| duration.as_secs_f64());
    fs::metadata(flow_folder)
        .ok()
        .and_then(|metadata| metadata.created().ok())
        .and_then(seconds_of)
        .or_else(|| fs::metadata(flow_folder.join("flow_def.json")).ok().and_then(|metadata| metadata.modified().ok()).and_then(seconds_of))
}

/// Gives the names in a folder, or none when the folder cannot be read (Python os.listdir). Why: the domain scans use it.
#[doc(hidden)]
pub fn list_folder(path: &Path) -> Vec<String> {
    match fs::read_dir(path) {
        Ok(entries) => entries.filter_map(|entry| entry.ok()).map(|entry| entry.file_name().to_string_lossy().into_owned()).collect(),
        Err(_) => Vec::new(),
    }
}

/// Changes little-endian bytes to f32 samples. Extra bytes at the end are ignored. Why: the rings hold Float32 LE.
#[doc(hidden)]
pub fn bytes_to_samples(raw: &[u8]) -> Vec<f32> {
    raw.chunks_exact(4).map(|sample_bytes| f32::from_le_bytes([sample_bytes[0], sample_bytes[1], sample_bytes[2], sample_bytes[3]])).collect()
}
