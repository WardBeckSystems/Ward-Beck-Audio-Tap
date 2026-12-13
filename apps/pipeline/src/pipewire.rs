// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Layer 2, the graph and session layer: the PipeWire graph and the WirePlumber session manager.
//!
//! Why a separate file: each layer of the report is one job. lib.rs (the full report) and plugin.rs
//! (GET /api/pipeline/pipewire) call `inspect_pipewire`.

use crate::text::{py_round, run};
use serde_json::{json, Value};
use wbs_pyshim::text::{py_is_space, py_splitlines, py_strip};

/// Removes the tree characters at the start of a `wpctl status` line, as
/// `re.sub(r"^[│\s*├─└]+\s*", "", line).strip()` does.
///
/// Why: the report lists the node names without the tree drawing.
fn clean_tree_line(line: &str) -> &str {
    let t = line.trim_start_matches(|c: char| py_is_space(c) || matches!(c, '│' | '*' | '├' | '─' | '└'));
    py_strip(t)
}

/// Reads `wpctl status` into four lists: devices, sinks, sources and streams. It does the same as the Python.
///
/// Why: `inspect_pipewire` gives these four lists. The parse is a separate function so that a test can check it.
pub(crate) fn parse_wpctl(out: &str) -> [Vec<String>; 4] {
    let mut lists: [Vec<String>; 4] = Default::default();
    let mut section: Option<usize> = None;
    for line in py_splitlines(out) {
        let s = py_strip(line);
        if s.contains("Devices:") {
            section = Some(0);
            continue;
        } else if s.contains("Sinks:") {
            section = Some(1);
            continue;
        } else if s.contains("Sources:") {
            section = Some(2);
            continue;
        } else if s.contains("Streams:") {
            section = Some(3);
            continue;
        } else if s.starts_with("Video") || s.starts_with("Settings") {
            section = None;
            continue;
        }
        if let Some(idx) = section {
            if !s.is_empty() && !s.starts_with('├') && !s.starts_with('└') && !s.starts_with('│') {
                let cleaned = clean_tree_line(line);
                if cleaned.is_empty() {
                    continue;
                }
                lists[idx].push(cleaned.to_string());
            }
        }
    }
    lists
}

/// Reads the PipeWire layer: the nodes from `wpctl status` and the graph quantum from `pw-dump Node`.
///
/// Why: the pipeline inspector shows the graph layer second. The report gives the first 12 streams only.
pub fn inspect_pipewire() -> Value {
    let (code, wp_out) = run(&["wpctl", "status"], 2.0);
    let [devices, sinks, sources, mut streams] =
        if code == 0 { parse_wpctl(&wp_out) } else { Default::default() };

    let mut graph_quantum = json!(256);
    let graph_rate = 48000;
    let (code, dump) = run(&["pw-dump", "Node"], 2.0);
    if code == 0 && !py_strip(&dump).is_empty() {
        if let Ok(Value::Array(nodes)) = serde_json::from_str::<Value>(&dump) {
            for node in &nodes {
                if let Some(q) = node.get("info").and_then(|i| i.get("props")).and_then(|p| p.get("clock.quantum-limit")) {
                    graph_quantum = q.clone();
                }
            }
        }
    }
    let q = graph_quantum.as_f64().unwrap_or(256.0);
    streams.truncate(12);

    json!({
        "status": if !sinks.is_empty() || !sources.is_empty() { "running" } else { "idle" },
        "server": "PipeWire 1.0 (with WirePlumber)",
        "graph_sample_rate": graph_rate,
        "graph_quantum": graph_quantum,
        "graph_quantum_ms": py_round((q / graph_rate as f64) * 1000.0, 2),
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
