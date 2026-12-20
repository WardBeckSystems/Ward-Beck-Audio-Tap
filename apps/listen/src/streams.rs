// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The playback streams: the parse of `pactl list sink-inputs` and the filter of the Tap's own streams.
//!
//! Why a separate file: the read of the streams is one job. lib.rs uses `list_streams` to group the apps and to move
//! the streams.

use std::collections::HashMap;

use wbs_pyshim::text::{python_splitlines, python_strip};

use crate::run;

/// The helper binaries of the Tap. Why: their streams are the Tap's own; the picker never lists or moves them.
const OWN_BINARIES: &[&str] = &["pacat", "parec", "pw-cat", "pw-play", "pw-record", "pw-loopback", "paplay"];
/// One playback stream (a sink input) of `pactl list sink-inputs`.
/// Why: the picker groups streams into apps and moves them between the meter bus and the speakers.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Stream {
    pub id: String,
    pub sink: String,
    pub corked: bool,
    pub properties: HashMap<String, String>,
}

impl Stream {
    /// Gives a property of the stream, or "". Why: the filters and the app key read properties.
    pub(crate) fn property(&self, key: &str) -> &str {
        self.properties.get(key).map(String::as_str).unwrap_or("")
    }

    /// Gives the app key: application.name, else application.process.binary, else "Unknown".
    /// Why: the picker names and picks an app by this key.
    pub(crate) fn key(&self) -> String {
        [self.property("application.name"), self.property("application.process.binary")]
            .into_iter()
            .find(|value| !value.is_empty())
            .unwrap_or("Unknown")
            .to_string()
    }
}

/// Parses `pactl list sink-inputs`: all streams, before the filter. Why: `list_streams` and the tests use it.
pub(crate) fn parse_sink_inputs(listing: &str) -> Vec<Stream> {
    let mut streams: Vec<Stream> = Vec::new();
    for line in python_splitlines(listing) {
        let trimmed = python_strip(line);
        if let Some(rest) = trimmed.strip_prefix("Sink Input #") {
            let id: String = rest.chars().take_while(|character| character.is_ascii_digit()).collect();
            if !id.is_empty() {
                streams.push(Stream { id, sink: String::new(), corked: false, properties: HashMap::new() });
                continue;
            }
        }
        let Some(current) = streams.last_mut() else { continue };
        if let Some(value) = trimmed.strip_prefix("Sink: ") {
            current.sink = python_strip(value).to_string();
        } else if let Some(value) = trimmed.strip_prefix("Corked: ") {
            current.corked = python_strip(value) == "yes";
        } else if let Some((key, value)) = trimmed.split_once(" = ") {
            current.properties.insert(python_strip(key).to_string(), python_strip(value).trim_matches('"').to_string());
        }
    }
    streams
}

/// Removes the streams of the Tap: its helper binaries, the loopbacks and this process.
/// Why: the picker must not list or move the Tap's own audio.
pub(crate) fn filter_own(streams: Vec<Stream>, own_process_id: u32) -> Vec<Stream> {
    let own = own_process_id.to_string();
    streams
        .into_iter()
        .filter(|stream| {
            let binary = stream.property("application.process.binary");
            let name = format!("{} {}", stream.property("application.name"), stream.property("media.name")).to_lowercase();
            !(OWN_BINARIES.contains(&binary)
                || name.contains("loopback")
                || stream.properties.get("application.process.id").map(|process_id| *process_id == own).unwrap_or(false))
        })
        .collect()
}

/// Gives the playback streams now, without the Tap's own. Why: `apps` and `enforce` use it.
pub(crate) fn list_streams() -> Vec<Stream> {
    filter_own(parse_sink_inputs(&run(&["pactl", "list", "sink-inputs"], 2.0)), std::process::id())
}
