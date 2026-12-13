// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The text parsers for the output of `timedatectl`, `chronyc` and the daemon configuration files.
//!
//! Why a separate file: the parse of command text is one job, with no I/O. Thus the unit tests can check it with
//! fixed text. `status()` in lib.rs uses these parsers.

use serde_json::{json, Map, Value};

/// Changes a systemd time span ("34min 8s", "45s", "1h 2min", "500ms") into seconds. An unknown unit gives `None`.
///
/// Why: `status()` compares timesyncd's `PollIntervalMaxUSec` with `POLL_WANT_S` to decide on the poll prompt.
pub fn parse_timespan(v: &str) -> Option<f64> {
    let mut total = 0.0;
    let mut any = false;
    for tok in v.split_whitespace() {
        let i = tok.find(|c: char| !(c.is_ascii_digit() || c == '.'))?;
        let n: f64 = tok[..i].parse().ok()?;
        total += n * match &tok[i..] {
            "us" | "usec" => 1e-6,
            "ms" | "msec" => 1e-3,
            "s" | "sec" => 1.0,
            "min" | "m" => 60.0,
            "h" | "hr" => 3600.0,
            "d" => 86400.0,
            _ => return None,
        };
        any = true;
    }
    any.then_some(total)
}

/// Changes `Key=Value` lines (`timedatectl show` and `show-timesync`) into a map.
///
/// Why: `status()` reads the NTP state, the timezone and the server lists from these keys.
pub fn parse_kv(text: &str) -> Map<String, Value> {
    text.lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), json!(v.trim())))
        .collect()
}

/// Changes `Name: value` lines (`timedatectl timesync-status`) into a map. The keys are lower_snake.
///
/// Why: `status()` reads timesyncd's offset, delay, jitter and server from these lines.
pub fn parse_colon(text: &str) -> Map<String, Value> {
    text.lines()
        .filter_map(|l| l.split_once(": "))
        .map(|(k, v)| (k.trim().to_lowercase().replace(' ', "_"), json!(v.trim())))
        .collect()
}

/// Gives the lines that a configuration file sets. It removes comments and empty lines.
///
/// Why: the Timing tab shows only the settings that apply, not the comments of the file.
pub fn active_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with(';'))
        .map(String::from)
        .collect()
}

/// Changes the CSV of `chronyc -c tracking` into the status fields. Fewer than 14 fields give an empty map.
///
/// Why: `status()` gives the same fields for chrony as for timesyncd, so that the XTM reads one shape.
pub fn parse_chrony_tracking(csv: &str) -> Map<String, Value> {
    let f: Vec<&str> = csv.trim().split(',').collect();
    let mut m = Map::new();
    if f.len() < 14 {
        return m;
    }
    let secs = |s: &str| s.parse::<f64>().ok();
    let us = |s: &str| secs(s).map(|v| format!("{:+.0}us", v * 1e6));
    m.insert("server".into(), json!(f[1]));
    m.insert("server_name".into(), json!(f[1])); // The source that chrony follows, as its sources list names it.
    m.insert("stratum".into(), json!(f[2]));
    m.insert("ref_time".into(), json!(f[3])); // This value changes on each update from the server.
    m.insert("offset".into(), json!(us(f[4])));
    m.insert("jitter".into(), json!(us(f[6])));
    m.insert("frequency".into(), json!(format!("{}ppm", f[7])));
    m.insert("root_distance".into(), json!(secs(f[10]).zip(secs(f[11])).map(|(d, e)| format!("{:.3}ms", (d / 2.0 + e) * 1e3))));
    m.insert("poll_interval".into(), json!(format!("{}s", f[12])));
    m.insert("leap".into(), json!(f[13].to_lowercase()));
    m
}
