// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The system volume: the level and the mute of the default output, as the volume keys of the keyboard set them.
//!
//! Why a separate file: the system volume is one job, apart from the crosspoint grid. lib.rs re-exports the functions;
//! plugin.rs gives them at /api/system_volume.

use serde_json::{json, Value};

use wbs_common::pactl::{run_command, run_mutating};

/// Gives the system volume, which the volume keys of the keyboard move: the level (%) and the mute of the default
/// output. While the Tap runs, the default output is its "To Tap" bus.
///
/// Why: the MONITOR knob of the XTM-4 shows the system volume (GET /api/system_volume).
pub fn system_volume() -> Value {
    let volume_line = run_command(&["pactl", "get-sink-volume", "@DEFAULT_SINK@"]).1;
    let muted = run_command(&["pactl", "get-sink-mute", "@DEFAULT_SINK@"]).1.contains("yes");
    let sink = run_command(&["pactl", "get-default-sink"]).1.trim().to_string();
    json!({"percent": parse_percent(&volume_line), "muted": muted, "sink": sink})
}

/// Sets the system volume (0-100 %), as the volume keys do. A level above 0 also cancels the mute.
/// Why: the MONITOR knob of the XTM-4 sets it (POST /api/system_volume). A value that is not a number gives `Err`.
pub fn set_system_volume(percent: f64) -> Result<Value, String> {
    if !percent.is_finite() {
        return Err("percent must be a number".into());
    }
    let rounded_percent = percent.clamp(0.0, 100.0).round() as i64;
    run_mutating(&["pactl", "set-sink-volume", "@DEFAULT_SINK@", &format!("{rounded_percent}%")]);
    if rounded_percent > 0 {
        run_mutating(&["pactl", "set-sink-mute", "@DEFAULT_SINK@", "0"]);
    }
    Ok(system_volume())
}

/// Reads the first "NN%" in the volume line of pactl ("Volume: front-left: 45875 /  70% / -9.29 dB, ...").
/// Why: `system_volume` gives the level as a number.
pub fn parse_percent(volume_line: &str) -> Option<f64> {
    let percent_position = volume_line.find('%')?;
    let digits: String = volume_line[..percent_position].chars().rev().skip_while(|character| character.is_whitespace()).take_while(|character| character.is_ascii_digit()).collect();
    digits.chars().rev().collect::<String>().parse().ok()
}

/// The unit test of the volume parse.
#[cfg(test)]
mod volume_tests {
    use super::parse_percent;

    /// Checks that the first percent of the volume line parses.
    #[test]
    fn percent() {
        assert_eq!(parse_percent("Volume: front-left: 45875 /  70% / -9.29 dB,   front-right: 45875 /  70% / -9.29 dB"), Some(70.0));
        assert_eq!(parse_percent("Volume: mono: 65536 / 100% / 0.00 dB"), Some(100.0));
        assert_eq!(parse_percent("nothing"), None);
    }
}
