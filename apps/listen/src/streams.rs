// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The playback streams: the parse of `pactl list sink-inputs` and the filter of the Tap's own streams.
//!
//! Why a separate file: the read of the streams is one job. lib.rs uses `list_streams` to group the apps and to move
//! the streams.

use std::collections::HashMap;

use wbs_pyshim::text::{py_splitlines, py_strip};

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
    pub props: HashMap<String, String>,
}

impl Stream {
    /// Gives a property of the stream, or "". Why: the filters and the app key read properties.
    pub(crate) fn prop(&self, k: &str) -> &str {
        self.props.get(k).map(String::as_str).unwrap_or("")
    }

    /// Gives the app key: application.name, else application.process.binary, else "Unknown".
    /// Why: the picker names and picks an app by this key.
    pub(crate) fn key(&self) -> String {
        [self.prop("application.name"), self.prop("application.process.binary")]
            .into_iter()
            .find(|s| !s.is_empty())
            .unwrap_or("Unknown")
            .to_string()
    }
}

/// Parses `pactl list sink-inputs`: all streams, before the filter. Why: `list_streams` and the tests use it.
pub(crate) fn parse_sink_inputs(out: &str) -> Vec<Stream> {
    let mut streams: Vec<Stream> = Vec::new();
    for line in py_splitlines(out) {
        let s = py_strip(line);
        if let Some(rest) = s.strip_prefix("Sink Input #") {
            let id: String = rest.chars().take_while(|c| c.is_ascii_digit()).collect();
            if !id.is_empty() {
                streams.push(Stream { id, sink: String::new(), corked: false, props: HashMap::new() });
                continue;
            }
        }
        let Some(cur) = streams.last_mut() else { continue };
        if let Some(v) = s.strip_prefix("Sink: ") {
            cur.sink = py_strip(v).to_string();
        } else if let Some(v) = s.strip_prefix("Corked: ") {
            cur.corked = py_strip(v) == "yes";
        } else if let Some((k, v)) = s.split_once(" = ") {
            cur.props.insert(py_strip(k).to_string(), py_strip(v).trim_matches('"').to_string());
        }
    }
    streams
}

/// Removes the streams of the Tap: its helper binaries, the loopbacks and this process.
/// Why: the picker must not list or move the Tap's own audio.
pub(crate) fn filter_own(streams: Vec<Stream>, own_pid: u32) -> Vec<Stream> {
    let own = own_pid.to_string();
    streams
        .into_iter()
        .filter(|st| {
            let binary = st.prop("application.process.binary");
            let name = format!("{} {}", st.prop("application.name"), st.prop("media.name")).to_lowercase();
            !(OWN_BINARIES.contains(&binary)
                || name.contains("loopback")
                || st.props.get("application.process.id").map(|p| *p == own).unwrap_or(false))
        })
        .collect()
}

/// Gives the playback streams now, without the Tap's own. Why: `apps` and `enforce` use it.
pub(crate) fn list_streams() -> Vec<Stream> {
    filter_own(parse_sink_inputs(&run(&["pactl", "list", "sink-inputs"], 2.0)), std::process::id())
}
