// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Layer 2, the graph and session layer: the PipeWire graph and the WirePlumber session manager.
//!
//! Why a separate file: each layer of the report is one job. lib.rs (the full report) and plugin.rs
//! (GET /api/pipeline/pipewire) call `inspect_pipewire`.

use crate::text::{python_round, run};
use serde_json::{json, Value};
use wbs_pyshim::text::{python_is_space, python_splitlines, python_strip};

/// Removes the tree characters at the start of a `wpctl status` line, as
/// `re.sub(r"^[│\s*├─└]+\s*", "", line).strip()` does.
///
/// Why: the report lists the node names without the tree drawing.
fn clean_tree_line(line: &str) -> &str {
    let trimmed = line.trim_start_matches(|character: char| python_is_space(character) || matches!(character, '│' | '*' | '├' | '─' | '└'));
    python_strip(trimmed)
}

/// Reads `wpctl status` into four lists: devices, sinks, sources and streams. It does the same as the Python.
///
/// Why: `inspect_pipewire` gives these four lists. The parse is a separate function so that a test can check it.
pub(crate) fn parse_wpctl(out: &str) -> [Vec<String>; 4] {
    let mut lists: [Vec<String>; 4] = Default::default();
    let mut section: Option<usize> = None;
    for line in python_splitlines(out) {
        let stripped = python_strip(line);
        if stripped.contains("Devices:") {
            section = Some(0);
            continue;
        } else if stripped.contains("Sinks:") {
            section = Some(1);
            continue;
        } else if stripped.contains("Sources:") {
            section = Some(2);
            continue;
        } else if stripped.contains("Streams:") {
            section = Some(3);
            continue;
        } else if stripped.starts_with("Video") || stripped.starts_with("Settings") {
            section = None;
            continue;
        }
        if let Some(section_index) = section {
            if !stripped.is_empty() && !stripped.starts_with('├') && !stripped.starts_with('└') && !stripped.starts_with('│') {
                let cleaned = clean_tree_line(line);
                if cleaned.is_empty() {
                    continue;
                }
                lists[section_index].push(cleaned.to_string());
            }
        }
    }
    lists
}

/// Reads the PipeWire layer: the nodes from `wpctl status` and the graph quantum from `pw-dump Node`.
///
/// Why: the pipeline inspector shows the graph layer second. The report gives the first 12 streams only.
pub fn inspect_pipewire() -> Value {
    let (code, wpctl_output) = run(&["wpctl", "status"], 2.0);
    let [devices, sinks, sources, mut streams] =
        if code == 0 { parse_wpctl(&wpctl_output) } else { Default::default() };

    let mut graph_quantum = json!(256);
    let graph_rate = 48000;
    let (code, dump) = run(&["pw-dump", "Node"], 2.0);
    if code == 0 {
        for node in &wbs_common::parse_pipewire_dump(&dump) {
            if let Some(quantum_limit) = node.get("info").and_then(|information| information.get("props")).and_then(|properties| properties.get("clock.quantum-limit")) {
                graph_quantum = quantum_limit.clone();
            }
        }
    }
    let quantum = graph_quantum.as_f64().unwrap_or(256.0);
    streams.truncate(12);

    json!({
        "status": if !sinks.is_empty() || !sources.is_empty() { "running" } else { "idle" },
        "server": "PipeWire 1.0 (with WirePlumber)",
        "graph_sample_rate": graph_rate,
        "graph_quantum": graph_quantum,
        "graph_quantum_ms": python_round((quantum / graph_rate as f64) * 1000.0, 2),
        "devices": devices,
        "sinks": sinks,
        "sources": sources,
        "streams": streams,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wpctl_sections() {
        let out = "Audio\n ├─ Devices:\n │      33. Dev [alsa]\n │  \n ├─ Sinks:\n │  *   84. Sink\n └─ Streams:\n        55. parec   \n            150. input_FR        < X:monitor_FR\t[active]\n\nVideo\n ├─ Devices:\nSettings\n";
        let [d, s, src, st] = parse_wpctl(out);
        assert!(d.is_empty() && s.is_empty() && src.is_empty());
        assert_eq!(st, vec!["55. parec".to_string(), "150. input_FR        < X:monitor_FR\t[active]".to_string()]);
    }
}
