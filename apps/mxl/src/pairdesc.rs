// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The descriptions of the Bit Spitter pairs: the words of the patterns and the faults, and the description of a
//! flow pair by pair.
//!
//! Why a separate file: the description text (for the SDP and the pages) is one job, apart from the spitters'
//! synths and API (spitters.rs). Users: spitters.rs (`SpitterOut::describe`, also for the batch).

use wbs_generators::spitter8::Pair8;

/// Gives the words of a pair's pattern, as the panel shows them. Why: the descriptions use the same words.
pub(crate) fn pattern_words(p: &Pair8) -> String {
    match p.pattern.as_str() {
        "sweep" => "Sweep 20 Hz-20 kHz".into(),
        "sweepdown" => "Sweep 20 kHz-20 Hz".into(),
        "sweeplin" => "Linear sweep 20 Hz-20 kHz".into(),
        "tone" => format!("Tone {} Hz", p.tone_hz),
        "pink" => "Pink noise".into(),
        "white" => "White noise".into(),
        "brown" => "Brown noise".into(),
        "walk1s" => "Walking 1s".into(),
        "prbs" => "PRBS-15".into(),
        "minmax" => "Min/Max".into(),
        o => o.to_string(),
    }
}

/// Gives the words of a line fault, as the panel shows them. Why: the descriptions use the same words.
pub(crate) fn fault_words(f: &str) -> &str {
    match f {
        "clean" => "Clean",
        "noise" => "Noise",
        "badeq" => "Bad EQ",
        "jitter" => "Jitter",
        "drop" => "Dropouts",
        "slip" => "Slips",
        "biphase" => "Bi-phase",
        "noclock" => "No clock",
        o => o,
    }
}

/// Gives the description of a spitter's flow, pair by pair: A and B of each AES pair, with its pattern, level,
/// channel B and line fault (the SDP's a=label / a=track-name / a=i / a=synth-info).
///
/// Why: the receivers of the stream and the pages see what each channel carries.
pub(crate) fn describe_pairs(source: String, channels: usize, pairs: &[Pair8]) -> wbs_plugin::services::FlowDesc {
    use wbs_plugin::services::{ChannelDesc, FlowDesc};
    let slug = |s: &str| s.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_uppercase() } else { '_' }).collect::<String>();
    let mut chans = Vec::new();
    for ch in 0..channels {
        let Some(p) = pairs.get(ch / 2) else { break };
        let (a, b) = (2 * (ch / 2) + 1, 2 * (ch / 2) + 2);
        let side = if channels == 1 { "" } else if ch % 2 == 0 { " A" } else { " B" };
        let pair = if channels == 1 { "AES 1".to_string() } else { format!("AES {a}/{b}") };
        let level = p.level_db.map(|l| format!("{l} dBFS")).unwrap_or_else(|| "Off".into());
        let b_words = match p.ch_b.as_str() {
            "same" => "same as A",
            "cycle" => "cycle",
            "invert" => "Ø 180°",
            "off" => "muted",
            o => o,
        };
        let what = pattern_words(p);
        let mut info = if p.level_db.is_none() { format!("{what}, level Off") } else { format!("{what} at {level}") };
        if ch % 2 == 1 {
            info.push_str(&format!(", channel B {b_words}"));
        }
        info.push_str(&format!(", line fault {}", fault_words(&p.fault)));
        chans.push(ChannelDesc {
            label: format!("{pair}{side}"),
            track: slug(&format!("{pair}{side} {}", p.pattern)).replace("__", "_"),
            info,
            params: format!(
                "Pattern={}; Level={}; Tone={} Hz; ChB={}; Fault={}",
                p.pattern, level, p.tone_hz, p.ch_b, p.fault
            ),
        });
    }
    let faults: Vec<&str> = pairs.iter().map(|p| p.fault.as_str()).collect();
    let fault = if faults.iter().all(|f| *f == faults[0]) {
        faults.first().map(|f| fault_words(f).to_string()).unwrap_or_default()
    } else {
        pairs.iter().enumerate().filter(|(_, p)| p.fault != "clean").map(|(i, p)| format!("{} on AES {}/{}", fault_words(&p.fault), 2 * i + 1, 2 * i + 2)).collect::<Vec<_>>().join(", ")
    };
    FlowDesc { source, fault, channels: chans }
}
