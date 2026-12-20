// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Fault folding on the signal map (XTM (Ward-Beck XTM console) #25, "lumen-drift"): one fault upstream shows one time, not on each flow
//! below it.
//!
//! - A node has a fault when:
//!   - it is stalled: its `write_seq` did not move since the last read of the map (1 … 60 seconds before);
//!   - it is silent and an input flow is gone;
//!   - it is silent and an input flow has level;
//!   - it has level, and each of its inputs is a flow that is there and silent (the reverse).
//! - An idle node (`idle: true`: nothing to carry by design) and an origin node never have a fault.
//! - The root of a fault is the highest node with a fault on its path up. Each other node with a fault on the path
//!   below the root, and each silent node below it, folds into the root (`folded_into`).
//! - The reply has only the roots: `faults: [{id, why, below: [ids]}]`.
//!
//! Why a separate file: the fault logic is a different job from the map (graph.rs). graph.rs calls `fold`.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde_json::{json, Value};

/// The level under which a flow is silent, in dBFS (decibels relative to full scale). Why: the meters give -120 for digital silence.
pub(crate) const SILENT_DECIBELS: f64 = -100.0;
/// The shortest time between two reads for a stall to count. Why: a flow writes many times a second.
const STALL_MINIMUM: Duration = Duration::from_secs(1);
/// The longest time between two reads for a stall to count. Why: an old read tells nothing about now.
const STALL_MAXIMUM: Duration = Duration::from_secs(60);

/// The write_seq of each node at the last read of the map, and the time of that read.
/// Why: a stall shows only between two reads.
static LAST: Mutex<Option<(Instant, HashMap<String, u64>)>> = Mutex::new(None);

/// Gives the write_seq of each node at the last read when that read is 1 … 60 seconds old, and keeps this read for the
/// next call.
///
/// Why: graph.rs calls it, then gives the result to `fold`. A read too soon after the last one keeps the older read.
pub(crate) fn previous_write_sequences(nodes: &[Value]) -> HashMap<String, u64> {
    let now = Instant::now();
    let write_sequences: HashMap<String, u64> = nodes.iter().filter_map(|node| Some((node["id"].as_str()?.to_string(), node["write_seq"].as_u64()?))).collect();
    let mut last = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let (previous, keep) = match last.as_ref() {
        Some((read_at, _)) if now.duration_since(*read_at) < STALL_MINIMUM => (HashMap::new(), false),
        Some((read_at, sequences_then)) if now.duration_since(*read_at) <= STALL_MAXIMUM => (sequences_then.clone(), true),
        _ => (HashMap::new(), true),
    };
    if keep {
        *last = Some((now, write_sequences));
    }
    previous
}

/// Tells why node `node_index` has a fault, or None.
///
/// Why: `fold` calls it for each node. `inputs` are the ids that feed node `node_index` (flows and `origin:` nodes).
fn why(nodes: &[Value], at: &HashMap<&str, usize>, inputs: &[&str], node_index: usize, previous: &HashMap<String, u64>) -> Option<String> {
    let node = &nodes[node_index];
    let id = node["id"].as_str()?;
    if node["kind"] == "origin" || node["idle"].as_bool().unwrap_or(false) {
        return None;
    }
    if let (Some(write_sequence), Some(previous_sequence)) = (node["write_seq"].as_u64(), previous.get(id)) {
        if write_sequence == *previous_sequence {
            return Some("stalled: the flow is not written".into());
        }
    }
    let live = |other_index: usize| nodes[other_index]["peak_db"].as_f64().is_some_and(|peak| peak > SILENT_DECIBELS);
    let flows: Vec<&str> = inputs.iter().copied().filter(|input_id| !input_id.starts_with("origin:")).collect();
    if !live(node_index) {
        if let Some(input_id) = flows.iter().find(|input_id| !at.contains_key(*input_id)) {
            return Some(format!("silent: its input {input_id} is gone"));
        }
        if let Some(input_id) = flows.iter().find(|input_id| live(at[*input_id])) {
            return Some(format!("silent while its input {input_id} has level"));
        }
        return None;
    }
    let all_silent = !flows.is_empty() && flows.len() == inputs.len() && flows.iter().all(|input_id| at.get(input_id).is_some_and(|other_index| !live(*other_index) && !nodes[*other_index]["idle"].as_bool().unwrap_or(false)));
    all_silent.then(|| "level while each of its inputs is silent".into())
}

/// Marks the faults on the nodes and gives the roots: each node with a fault gets `fault: <why>`. Each node that
/// folds into a root gets `folded_into: <root id>`. `previous` is the write_seq of each node at the last read
/// (`previous_write_sequences`; empty: no stall test).
///
/// Why: graph.rs adds the result to GET /api/graph as `faults`. One fault upstream must show one time.
pub(crate) fn fold(nodes: &mut [Value], edges: &[Value], previous: &HashMap<String, u64>) -> Vec<Value> {
    let ids: Vec<String> = nodes.iter().map(|node| node["id"].as_str().unwrap_or("").to_string()).collect();
    let at: HashMap<&str, usize> = ids.iter().enumerate().map(|(node_index, id)| (id.as_str(), node_index)).collect();
    let mut inputs_of: Vec<Vec<&str>> = vec![Vec::new(); ids.len()];
    let mut outputs_of: Vec<Vec<usize>> = vec![Vec::new(); ids.len()];
    for edge in edges {
        let (Some(from), Some(to)) = (edge["from"].as_str(), edge["to"].as_str()) else { continue };
        let Some(&to_index) = at.get(to) else { continue };
        inputs_of[to_index].push(from);
        if let Some(&from_index) = at.get(from) {
            outputs_of[from_index].push(to_index);
        }
    }
    let whys: Vec<Option<String>> = (0..ids.len()).map(|node_index| why(nodes, &at, &inputs_of[node_index], node_index, previous)).collect();
    // The root of each node with a fault: the highest node with a fault on its path up.
    let root_of = |node_index: usize| -> usize {
        let mut root = node_index;
        let mut seen = vec![false; ids.len()];
        let mut stack = vec![node_index];
        seen[node_index] = true;
        while let Some(current) = stack.pop() {
            for input_id in &inputs_of[current] {
                let Some(&next) = at.get(input_id) else { continue };
                if seen[next] {
                    continue;
                }
                seen[next] = true;
                if whys[next].is_some() {
                    root = next;
                }
                stack.push(next);
            }
        }
        root
    };
    let mut roots: Vec<usize> = Vec::new();
    for node_index in 0..ids.len() {
        if whys[node_index].is_some() {
            let root = root_of(node_index);
            if !roots.contains(&root) {
                roots.push(root);
            }
        }
    }
    let silent = |current: usize| !nodes[current]["peak_db"].as_f64().is_some_and(|peak| peak > SILENT_DECIBELS) && !nodes[current]["idle"].as_bool().unwrap_or(false);
    let mut folded: Vec<Option<usize>> = vec![None; ids.len()];
    let mut fault_roots = Vec::new();
    for &root in &roots {
        // Below the root: each node with a fault or silent, down the edges from the root.
        let mut below = Vec::new();
        let mut seen = vec![false; ids.len()];
        let mut stack = vec![root];
        seen[root] = true;
        while let Some(current) = stack.pop() {
            for &next in &outputs_of[current] {
                if seen[next] || roots.contains(&next) || !(whys[next].is_some() || silent(next)) {
                    continue;
                }
                seen[next] = true;
                if folded[next].is_none() {
                    folded[next] = Some(root);
                    below.push(ids[next].clone());
                }
                stack.push(next);
            }
        }
        fault_roots.push(json!({"id": ids[root], "why": whys[root], "below": below}));
    }
    for (node_index, node) in nodes.iter_mut().enumerate() {
        if roots.contains(&node_index) {
            node["fault"] = json!(whys[node_index]);
        }
        if let Some(root) = folded[node_index] {
            node["folded_into"] = json!(ids[root]);
        }
    }
    fault_roots
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes a node with a level and a write_seq.
    fn node(id: &str, peak: f64, write_sequence: u64) -> Value {
        json!({"id": id, "kind": "flow", "peak_db": peak, "write_seq": write_sequence})
    }

    /// Makes an edge.
    fn edge(from: &str, to: &str) -> Value {
        json!({"from": from, "to": to})
    }

    /// The plant of the tests: a receiver into a router output, into a fader, into an output; and a tone, on its own
    /// path, into a second router output.
    fn plant(receiver_peak: f64, receiver_write_sequence: u64) -> (Vec<Value>, Vec<Value>) {
        let nodes = vec![
            json!({"id": "origin:AES67 Studio A", "kind": "origin"}),
            node("rx", receiver_peak, receiver_write_sequence),
            node("out-1", -120.0, 7),
            node("fader", -120.0, 7),
            node("pgm", -120.0, 7),
            json!({"id": "origin:generator: tone", "kind": "origin"}),
            node("tone", -18.0, 9),
            node("out-2", -18.0, 9),
            json!({"id": "out-3", "kind": "router", "peak_db": -120.0, "write_seq": 3, "idle": true}),
        ];
        let edges = vec![
            edge("origin:AES67 Studio A", "rx"),
            edge("rx", "out-1"),
            edge("out-1", "fader"),
            edge("fader", "pgm"),
            edge("origin:generator: tone", "tone"),
            edge("tone", "out-2"),
        ];
        (nodes, edges)
    }

    /// The previous write_seq of each flow of the plant: all moved by 1 (none stalled).
    fn moved(nodes: &[Value]) -> HashMap<String, u64> {
        nodes.iter().filter_map(|node| Some((node["id"].as_str()?.to_string(), node["write_seq"].as_u64()? - 1))).collect()
    }

    #[test]
    fn a_stopped_receiver_is_one_fault_with_its_path_folded_under_it() {
        let (mut nodes, edges) = plant(-120.0, 5);
        let mut previous = moved(&nodes);
        previous.insert("rx".into(), 5);
        let faults = fold(&mut nodes, &edges, &previous);
        assert_eq!(faults.len(), 1, "{faults:?}");
        assert_eq!(faults[0]["id"], "rx");
        assert_eq!(faults[0]["below"], json!(["out-1", "fader", "pgm"]));
        assert_eq!(nodes[3]["folded_into"], "rx");
        assert!(nodes[6].get("fault").is_none() && nodes[8].get("folded_into").is_none());
    }

    #[test]
    fn a_receiver_that_is_gone_folds_at_the_first_flow_that_misses_it() {
        let (mut nodes, mut edges) = plant(-120.0, 5);
        nodes.remove(1);
        edges.retain(|edge| edge["to"] != "rx");
        let previous = moved(&nodes);
        let faults = fold(&mut nodes, &edges, &previous);
        assert_eq!(faults.len(), 1, "{faults:?}");
        assert_eq!((faults[0]["id"].as_str(), faults[0]["why"].as_str()), (Some("out-1"), Some("silent: its input rx is gone")));
        assert_eq!(faults[0]["below"], json!(["fader", "pgm"]));
    }

    #[test]
    fn a_silent_flow_under_a_live_input_is_the_root() {
        let (mut nodes, edges) = plant(-20.0, 5);
        let previous = moved(&nodes);
        let faults = fold(&mut nodes, &edges, &previous);
        assert_eq!(faults.len(), 1, "{faults:?}");
        assert_eq!(faults[0]["id"], "out-1");
        assert_eq!(faults[0]["below"], json!(["fader", "pgm"]));
    }

    #[test]
    fn a_healthy_plant_has_no_fault() {
        let (mut nodes, edges) = plant(-20.0, 5);
        for node in nodes.iter_mut().skip(2).take(3) {
            node["peak_db"] = json!(-20.0);
        }
        let previous = moved(&nodes);
        assert!(fold(&mut nodes, &edges, &previous).is_empty());
        // With no earlier read, there is no stall test.
        assert!(fold(&mut nodes, &edges, &HashMap::new()).is_empty());
    }
}
