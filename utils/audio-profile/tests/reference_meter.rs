// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The same files measured by the ebur128 filter of ffmpeg, a separate program. Without ffmpeg these tests say so and stop.

mod common;

use common::*;
use std::process::Command;
use wbs_audio_profile::{profile_file, Options};

/// What ffmpeg reads: integrated, range, true peak.
fn by_ffmpeg(path: &std::path::Path) -> Option<[f64; 3]> {
    let output = Command::new("ffmpeg").args(["-hide_banner", "-nostats", "-i"]).arg(path).args(["-af", "ebur128=peak=true:framelog=quiet", "-f", "null", "-"]).output().ok()?;
    let text = String::from_utf8_lossy(&output.stderr).into_owned();
    let summary = text.split("Summary:").nth(1).unwrap_or_else(|| panic!("{text}"));
    let after = |name: &str| summary.split(name).nth(1).and_then(|rest| rest.split_whitespace().next()).and_then(|number| number.parse().ok()).unwrap_or_else(|| panic!("{name}: {summary}"));
    Some([after("I:"), after("LRA:"), after("Peak:")])
}

#[test]
fn ffmpeg_reads_the_same() {
    let folder = Folder::new();
    for (rate, channel_count, speaker_mask) in [(44_100, 2usize, None), (48_000, 2, None), (48_000, 1, None), (48_000, 6, Some(0x3Fu32)), (96_000, 2, None), (192_000, 2, None)] {
        let channels: Vec<Vec<f64>> = (0..channel_count).map(|index| programme(rate, 60, 7 + index as u64 * 1_000)).collect();
        let path = write(&folder, "programme.wav", &wave_bytes(&channels, rate, Written::Integer24, speaker_mask));
        let Some(theirs) = by_ffmpeg(&path) else {
            eprintln!("ffmpeg is not installed: not compared");
            return;
        };
        let profile = profile_file(&path, &Options::default()).unwrap();
        // At 192 kilohertz and over, ffmpeg makes no samples between the samples: its true peak is the sample peak.
        let peak = if rate < 192_000 { "true_peak" } else { "sample_peak" };
        let ours = ["integrated_loudness", "loudness_range", peak].map(|name| value(&profile, name));
        println!("{rate} hertz, {channel_count} channels: ours {ours:.2?}, ffmpeg {theirs:?}");
        for (index, tolerance) in [0.1, 0.2, 0.3].into_iter().enumerate() {
            assert!((ours[index] - theirs[index]).abs() <= tolerance, "{rate} hertz, {channel_count} channels: ours {ours:?}, ffmpeg {theirs:?}");
        }
    }
}
