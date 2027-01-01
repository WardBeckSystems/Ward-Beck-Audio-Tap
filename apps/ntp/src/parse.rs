// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The text parsers for the output of `timedatectl`, `chronyc` and the daemon configuration files.
//!
//! Why a separate file: the parse of command text is one job, with no I/O. Thus the unit tests can check it with
//! fixed text. `status()` in lib.rs uses these parsers.

use serde_json::{json, Map, Value};

/// Changes a systemd time span ("34min 8s", "45s", "1h 2min", "500ms") into seconds. An unknown unit gives `None`.
///
/// Why: `status()` compares timesyncd's `PollIntervalMaxUSec` with `POLL_WANTED_SECONDS` to decide on the poll prompt.
pub fn parse_timespan(text: &str) -> Option<f64> {
    let mut total = 0.0;
    let mut any = false;
    for token in text.split_whitespace() {
        let unit_start = token.find(|character: char| !(character.is_ascii_digit() || character == '.'))?;
        let number: f64 = token[..unit_start].parse().ok()?;
        total += number * match &token[unit_start..] {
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
/// Why: `status()` reads the NTP (Network Time Protocol) state, the timezone and the server lists from these keys.
pub fn parse_key_values(text: &str) -> Map<String, Value> {
    text.lines()
        .filter_map(|line| line.split_once('='))
        .map(|(key, value)| (key.trim().to_string(), json!(value.trim())))
        .collect()
}

/// Changes `Name: value` lines (`timedatectl timesync-status`) into a map. The keys are lower_snake.
///
/// Why: `status()` reads timesyncd's offset, delay, jitter and server from these lines.
pub fn parse_colon(text: &str) -> Map<String, Value> {
    text.lines()
        .filter_map(|line| line.split_once(": "))
        .map(|(key, value)| (key.trim().to_lowercase().replace(' ', "_"), json!(value.trim())))
        .collect()
}

/// Gives the lines that a configuration file sets. It removes comments and empty lines.
///
/// Why: the Timing tab shows only the settings that apply, not the comments of the file.
pub fn active_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with('#') && !line.starts_with(';'))
        .map(String::from)
        .collect()
}

/// Reads the lines of `chronyc -c sources`: the mode, the state and the name of each source. A line with fewer than
/// three fields, or with an empty mode or state, is left out.
///
/// Why: source.rs must know which source chrony selected (`*`), and whether it is a reference clock (`#`) or a server
/// (`^`). `status()` kept only the names.
pub fn parse_chrony_sources(csv: &str) -> Vec<crate::source::ChronySource> {
    csv.lines()
        .filter_map(|line| {
            let mut fields = line.trim().split(',');
            let (mode, state, name) = (fields.next()?, fields.next()?, fields.next()?);
            Some(crate::source::ChronySource { mode: mode.chars().next()?, state: state.chars().next()?, name: name.to_string() })
        })
        .collect()
}

/// Changes the CSV (Comma-Separated Values) of `chronyc -c tracking` into the status fields. Fewer than 14 fields give an empty map.
///
/// Why: `status()` gives the same fields for chrony as for timesyncd, so that the XTM (Ward-Beck XTM console) reads one shape.
pub fn parse_chrony_tracking(csv: &str) -> Map<String, Value> {
    let fields: Vec<&str> = csv.trim().split(',').collect();
    let mut map = Map::new();
    if fields.len() < 14 {
        return map;
    }
    let seconds = |text: &str| text.parse::<f64>().ok();
    let microseconds = |text: &str| seconds(text).map(|value| format!("{:+.0}us", value * 1e6));
    map.insert("server".into(), json!(fields[1]));
    map.insert("server_name".into(), json!(fields[1])); // The source that chrony follows, as its sources list names it.
    map.insert("stratum".into(), json!(fields[2]));
    map.insert("ref_time".into(), json!(fields[3])); // This value changes on each update from the server.
    map.insert("offset".into(), json!(microseconds(fields[4])));
    map.insert("jitter".into(), json!(microseconds(fields[6])));
    map.insert("frequency".into(), json!(format!("{}ppm", fields[7])));
    map.insert("root_distance".into(), json!(seconds(fields[10]).zip(seconds(fields[11])).map(|(root_delay, root_dispersion)| format!("{:.3}ms", (root_delay / 2.0 + root_dispersion) * 1e3))));
    map.insert("poll_interval".into(), json!(format!("{}s", fields[12])));
    map.insert("leap".into(), json!(fields[13].to_lowercase()));
    map
}
