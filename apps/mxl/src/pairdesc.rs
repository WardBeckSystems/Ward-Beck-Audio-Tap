// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The descriptions of the Bit Spitter pairs: the words of the patterns and the faults, and the description of a
//! flow pair by pair.
//!
//! Why a separate file: the description text (for the SDP (Session Description Protocol) and the pages) is one job, apart from the
//! spitters' synthesizers and API (Application Programming Interface) (spitters.rs). Users: spitters.rs (`SpitterOut::describe`, also for the batch).

use wbs_generators::spitter8::Pair8;

/// Gives the words of a pair's pattern, as the panel shows them. Why: the descriptions use the same words.
pub(crate) fn pattern_words(pair: &Pair8) -> String {
    match pair.pattern.as_str() {
        "sweep" => "Sweep 20 Hz-20 kHz".into(),
        "sweepdown" => "Sweep 20 kHz-20 Hz".into(),
        "sweeplin" => "Linear sweep 20 Hz-20 kHz".into(),
        "tone" => format!("Tone {} Hz", pair.tone_hertz),
        "pink" => "Pink noise".into(),
        "white" => "White noise".into(),
        "brown" => "Brown noise".into(),
        "walk1s" => "Walking 1s".into(),
        "prbs" => "PRBS-15".into(),
        "minmax" => "Min/Max".into(),
        other => other.to_string(),
    }
}

/// Gives the words of a line fault, as the panel shows them. Why: the descriptions use the same words.
pub(crate) fn fault_words(fault: &str) -> &str {
    match fault {
        "clean" => "Clean",
        "noise" => "Noise",
        "badeq" => "Bad EQ",
        "jitter" => "Jitter",
        "drop" => "Dropouts",
        "slip" => "Slips",
        "biphase" => "Bi-phase",
        "noclock" => "No clock",
        other => other,
    }
}

/// Gives the description of a spitter's flow, pair by pair: A and B of each AES (Audio Engineering Society) pair, with its pattern, level,
/// channel B and line fault (the SDP's a=label / a=track-name / a=i / a=synth-info).
///
/// Why: the receivers of the stream and the pages see what each channel carries.
pub(crate) fn describe_pairs(source: String, channels: usize, pairs: &[Pair8]) -> wbs_plugin::services::FlowDescription {
    use wbs_plugin::services::{ChannelDescription, FlowDescription};
    let slug = |text: &str| text.chars().map(|character| if character.is_ascii_alphanumeric() { character.to_ascii_uppercase() } else { '_' }).collect::<String>();
    let mut channel_descriptions = Vec::new();
    for channel_index in 0..channels {
        let Some(pair_settings) = pairs.get(channel_index / 2) else { break };
        let (first_channel, second_channel) = (2 * (channel_index / 2) + 1, 2 * (channel_index / 2) + 2);
        let side = if channels == 1 { "" } else if channel_index % 2 == 0 { " A" } else { " B" };
        let pair_label = if channels == 1 { "AES 1".to_string() } else { format!("AES {first_channel}/{second_channel}") };
        let level = pair_settings.level_decibels.map(|level_decibels| format!("{level_decibels} dBFS")).unwrap_or_else(|| "Off".into());
        let second_of_pair_words = match pair_settings.second_channel.as_str() {
            "same" => "same as A",
            "cycle" => "cycle",
            "invert" => "Ø 180°",
            "off" => "muted",
            other => other,
        };
        let what = pattern_words(pair_settings);
        let mut information = if pair_settings.level_decibels.is_none() { format!("{what}, level Off") } else { format!("{what} at {level}") };
        if channel_index % 2 == 1 {
            information.push_str(&format!(", channel B {second_of_pair_words}"));
        }
        information.push_str(&format!(", line fault {}", fault_words(&pair_settings.fault)));
        channel_descriptions.push(ChannelDescription {
            label: format!("{pair_label}{side}"),
            track: slug(&format!("{pair_label}{side} {}", pair_settings.pattern)).replace("__", "_"),
            information,
            params: format!(
                "Pattern={}; Level={}; Tone={} Hz; ChB={}; Fault={}",
                pair_settings.pattern, level, pair_settings.tone_hertz, pair_settings.second_channel, pair_settings.fault
            ),
        });
    }
    let faults: Vec<&str> = pairs.iter().map(|pair_settings| pair_settings.fault.as_str()).collect();
    let fault = if faults.iter().all(|pair_fault| *pair_fault == faults[0]) {
        faults.first().map(|pair_fault| fault_words(pair_fault).to_string()).unwrap_or_default()
    } else {
        pairs.iter().enumerate().filter(|(_, pair_settings)| pair_settings.fault != "clean").map(|(pair_index, pair_settings)| format!("{} on AES {}/{}", fault_words(&pair_settings.fault), 2 * pair_index + 1, 2 * pair_index + 2)).collect::<Vec<_>>().join(", ")
    };
    FlowDescription { source, fault, channels: channel_descriptions }
}
