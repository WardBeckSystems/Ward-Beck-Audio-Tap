// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The helpers that copy the numbers and the files of the Python engine: rounding, minimum and maximum, dBFS, JSON (JavaScript Object Notation) values,
//! and small file functions.
//!
//! Why a separate file: the engine was ported from Python. These helpers make the Rust answers the same as the
//! Python answers, number for number. They are not part of the ring format. lib.rs re-exports them. Users: flow.rs,
//! view.rs, multichannel.rs and apps/mxl.

use super::*;

/// Gives a flow's age as the pages show it: whole seconds below 90 s, minutes below 90 minimum, hours below 48 h, then
/// days.
///
/// Why: the answer must change at most one time each minute, not at each tick. The stream (/api/stream/flow) sends
/// an answer only when it changed. An age in 0.1 s steps made /api/mxl and /api/status (430 kilobytes) new ten times each
/// second (2026-12-11 HAR (HTTP (HyperText Transfer Protocol) Archive): 436 MB in 63 s).
pub fn shown_age(s: f64) -> f64 {
    let unit = if s < 90.0 { 1.0 } else if s < 5400.0 { 60.0 } else if s < 172800.0 { 3600.0 } else { 86400.0 };
    (s / unit).floor() * unit
}

/// Rounds like Python round(x, n): correctly rounded, half to even on the exact binary value.
///
/// It formats into a buffer on the stack and parses that back, so it does not allocate. Only a number whose text is
/// longer than the buffer (|x| above about 1e300 with many places) goes through a `String`.
///
/// Why: the bins and the API (Application Programming Interface) values must be the same as the values of the Python engine. Why no allocation: every
/// ring write rounds four bins with it, on the audio threads (docs/ELASTIC-DSP.md R4, Tap #17).
pub fn py_round(x: f64, n: usize) -> f64 {
    use std::io::Write;
    if !x.is_finite() {
        return x;
    }
    let mut buf = [0u8; 384];
    let mut w: &mut [u8] = &mut buf;
    if write!(w, "{:.*}", n, x).is_err() {
        return format!("{:.*}", n, x).parse().unwrap_or(x);
    }
    let used = 384 - w.len();
    std::str::from_utf8(&buf[..used]).ok().and_then(|t| t.parse().ok()).unwrap_or(x)
}

/// Gives the minimum like Python `min(a, b)`: gives a, except when b < a. Why: the NaN cases are then the same as in Python.
#[doc(hidden)]
pub fn py_min(a: f64, b: f64) -> f64 {
    if b < a { b } else { a }
}

/// Gives the maximum like Python `max(a, b)`: gives a, except when b > a. Why: the NaN cases are then the same as in Python.
#[doc(hidden)]
pub fn py_max(a: f64, b: f64) -> f64 {
    if b > a { b } else { a }
}

/// Gives the minimum of a slice like Python `min(s)`. The slice must not be empty. Why: the waveform bins use it.
#[doc(hidden)]
pub fn seq_min(s: &[f64]) -> f64 {
    s.iter().skip(1).fold(s[0], |a, &b| py_min(a, b))
}

/// Gives the maximum of a slice like Python `max(s)`. The slice must not be empty. Why: the waveform bins use it.
#[doc(hidden)]
pub fn seq_max(s: &[f64]) -> f64 {
    s.iter().skip(1).fold(s[0], |a, &b| py_max(a, b))
}

/// Changes a linear amplitude to dBFS, rounded to 0.01 decibels. Gives −120 at 1e-6 and below.
///
/// Why: the meters of the API show dBFS, the same as the Python lambda in ring_snapshot / get_flow_levels.
#[doc(hidden)]
pub fn to_db(v: f64) -> f64 {
    if v > 1e-6 { py_round(20.0 * v.log10(), 2) } else { -120.0 }
}

/// Changes an f64 to a JSON number, or to null when it is not finite. Why: JSON has no NaN or infinity.
#[doc(hidden)]
pub fn f64v(x: f64) -> Value {
    serde_json::Number::from_f64(x).map(Value::Number).unwrap_or(Value::Null)
}

/// Changes a slice of f64 to a JSON array (see `f64v`). Why: the API sends the bins as arrays.
#[doc(hidden)]
pub fn f64_list(v: &[f64]) -> Value {
    Value::Array(v.iter().map(|&x| f64v(x)).collect())
}

/// Gives the Python truth value of a JSON value. Why: the port keeps the Python `a or b` choices.
#[doc(hidden)]
pub fn truthy(v: &Value) -> bool {
    match v {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().map(|x| x != 0.0).unwrap_or(true),
        Value::String(s) => !s.is_empty(),
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

pub use wbs_pyshim::json::{py_float_repr, py_json_dumps};

/// Writes `v` to `path` as JSON with an indent of 2, the same as Python json.dump. Why: flow_def.json must be the same as the Python file.
#[doc(hidden)]
pub fn write_json_file(path: &Path, v: &Value) -> std::io::Result<()> {
    fs::write(path, py_json_dumps(v, Some(2)))
}

/// Reads a JSON file. Gives None when the file is missing or is not JSON. Why: the scans read flow_def.json files.
#[doc(hidden)]
pub fn read_json_file(path: &Path) -> Option<Value> {
    let s = fs::read_to_string(path).ok()?;
    serde_json::from_str(&s).ok()
}

/// Gives true when `p` is a folder (Python os.path.isdir). Why: the domain scans use it.
#[doc(hidden)]
pub fn is_dir(p: &Path) -> bool {
    fs::metadata(p).map(|m| m.is_dir()).unwrap_or(false)
}

/// Gives true when `p` is a file (Python os.path.isfile). Why: the domain scans use it.
#[doc(hidden)]
pub fn is_file(p: &Path) -> bool {
    fs::metadata(p).map(|m| m.is_file()).unwrap_or(false)
}

/// Joins two path parts into a string (Python os.path.join). Why: the flow paths are strings, as in Python.
#[doc(hidden)]
pub fn join(a: &str, b: &str) -> String {
    Path::new(a).join(b).to_string_lossy().into_owned()
}

/// Gives the time, in Unix seconds, when the flow appeared. This is the birth time of the folder when the file
/// system keeps one (tmpfs does). Else it is the modification time of flow_def.json (written one time, at create).
///
/// Why: the pages show the age of each flow (`shown_age`).
#[doc(hidden)]
pub fn flow_started_at(flow_dir: &Path) -> Option<f64> {
    let secs = |t: std::time::SystemTime| t.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs_f64());
    fs::metadata(flow_dir)
        .ok()
        .and_then(|m| m.created().ok())
        .and_then(secs)
        .or_else(|| fs::metadata(flow_dir.join("flow_def.json")).ok().and_then(|m| m.modified().ok()).and_then(secs))
}

/// Gives the names in a folder, or none when the folder cannot be read (Python os.listdir). Why: the domain scans use it.
#[doc(hidden)]
pub fn list_dir(p: &Path) -> Vec<String> {
    match fs::read_dir(p) {
        Ok(rd) => rd.filter_map(|e| e.ok()).map(|e| e.file_name().to_string_lossy().into_owned()).collect(),
        Err(_) => Vec::new(),
    }
}

/// Changes little-endian bytes to f32 samples. Extra bytes at the end are ignored. Why: the rings hold Float32 LE.
#[doc(hidden)]
pub fn bytes_to_f32(raw: &[u8]) -> Vec<f32> {
    raw.chunks_exact(4).map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]])).collect()
}
