// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The text helpers that read the output of aplay, amixer, wpctl and avahi-browse as pipeline_inspector.py did.
//!
//! Why a separate file: the three layer files (alsa.rs, pipewire.rs, aoip.rs) all use these helpers. Each helper
//! copies one Python call (a `round`, a `re.search`, `run_cmd`), so that the reports stay the same as the Python.

use std::time::Duration;
use wbs_common::run_cmd_full;
use wbs_pyshim::text::py_strip;

/// Rounds `x` to `n` decimals as Python `round(x, n)` does: correct rounding, ties to even on the exact binary value.
///
/// Why: the reports must give the same numbers as the Python inspector. Rust's `{:.n}` format rounds the same way.
pub(crate) fn py_round(x: f64, n: usize) -> f64 {
    if !x.is_finite() {
        return x;
    }
    format!("{:.*}", n, x).parse().unwrap_or(x)
}

/// Runs a command and gives (return code, stripped stdout). The return code is -1 on a failure or a time-out.
///
/// Why: this is pipeline_inspector.run_cmd. Each layer reads a command's output with it, and a missing tool
/// gives an empty layer, not an error.
pub(crate) fn run(args: &[&str], timeout: f64) -> (i32, String) {
    match run_cmd_full(args, Duration::from_secs_f64(timeout)) {
        Some((out, code)) => (code, py_strip(&out).to_string()),
        None => (-1, String::new()),
    }
}

/// Gives the content of the first `[...]` group whose inside satisfies `pred`.
///
/// Why: it does the job of `re.search(r"\[(PATTERN)\]")` for patterns without brackets. The ALSA layer reads the
/// volume, the dB value and the on/off state of a mixer control with it.
pub(crate) fn first_bracket(s: &str, pred: impl Fn(&str) -> bool) -> Option<String> {
    let mut rest = s;
    while let Some(i) = rest.find('[') {
        let after = &rest[i + 1..];
        if let Some(j) = after.find(']') {
            let inner = &after[..j];
            if !inner.contains('[') && pred(inner) {
                return Some(inner.to_string());
            }
        }
        rest = after;
    }
    None
}

/// Tells if `s` has one or more characters and all are ASCII digits (`\d+`).
///
/// Why: the pattern helpers below use it.
fn all_digits(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
}

/// Tells if `s` matches `\d+%`. Why: the ALSA layer finds a mixer control's volume with it.
pub(crate) fn is_percent(s: &str) -> bool {
    s.strip_suffix('%').map(all_digits).unwrap_or(false)
}

/// Tells if `s` matches `-?\d+\.\d+dB`. Why: the ALSA layer finds a mixer control's level in dB with it.
pub(crate) fn is_db(s: &str) -> bool {
    let Some(body) = s.strip_suffix("dB") else { return false };
    let body = body.strip_prefix('-').unwrap_or(body);
    match body.split_once('.') {
        Some((a, b)) => all_digits(a) && all_digits(b),
        None => false,
    }
}

/// Gives the first `'name'` on a line, as `re.search(r"'([^']+)'")` does.
///
/// Why: `amixer scontrols` gives each control's name in quotes. The ALSA layer asks `amixer sget` for each name.
pub(crate) fn first_quoted(line: &str) -> Option<String> {
    let mut rest = line;
    while let Some(i) = rest.find('\'') {
        let after = &rest[i + 1..];
        match after.find('\'') {
            Some(0) => rest = after,
            Some(j) => return Some(after[..j].to_string()),
            None => return None,
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rounding_matches_python() {
        assert_eq!(py_round(8192.0 / 48000.0 * 1000.0, 2), 170.67);
        assert_eq!(py_round(256.0 / 48000.0 * 1000.0, 2), 5.33);
        assert_eq!(py_round(2.675, 2), 2.67); // Python: round(2.675, 2) == 2.67
        assert_eq!(py_round(0.125, 2), 0.12); // An exact tie goes to the even digit.
    }

    #[test]
    fn amixer_brackets() {
        let sc = "Simple mixer control 'Master',0\n  Front Left: Playback 55705 [85%] [-4.20dB] [on]\n";
        assert_eq!(first_bracket(sc, is_percent).as_deref(), Some("85%"));
        assert_eq!(first_bracket(sc, is_db).as_deref(), Some("-4.20dB"));
        assert_eq!(first_bracket(sc, |s| s == "on" || s == "off").as_deref(), Some("on"));
        assert_eq!(first_quoted("Simple mixer control 'Master',0").as_deref(), Some("Master"));
        assert_eq!(first_quoted("x '' 'A'").as_deref(), Some(" "));
    }
}
