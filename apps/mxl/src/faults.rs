// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Fault folding on the signal map (XTM #25, "lumen-drift"): one fault upstream shows one time, not on each flow
//! below it.
//!
//! - A node has a fault when:
//!   - it is stalled: its `write_seq` did not move since the last read of the map (1 … 60 s before);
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

/// The level under which a flow is silent, in dBFS. Why: the meters give -120 for digital silence.
pub(crate) const SILENT_DB: f64 = -100.0;
/// The shortest time between two reads for a stall to count. Why: a flow writes many times a second.
const STALL_MIN: Duration = Duration::from_secs(1);
/// The longest time between two reads for a stall to count. Why: an old read tells nothing about now.
const STALL_MAX: Duration = Duration::from_secs(60);

/// The write_seq of each node at the last read of the map, and the time of that read.
/// Why: a stall shows only between two reads.
static LAST: Mutex<Option<(Instant, HashMap<String, u64>)>> = Mutex::new(None);

/// Gives the write_seq of each node at the last read when that read is 1 … 60 s old, and keeps this read for the
/// next call.
///
/// Why: graph.rs calls it, then gives the result to `fold`. A read too soon after the last one keeps the older read.
pub(crate) fn previous_seqs(nodes: &[Value]) -> HashMap<String, u64> {
    let now = Instant::now();
    let seqs: HashMap<String, u64> = nodes.iter().filter_map(|n| Some((n["id"].as_str()?.to_string(), n["write_seq"].as_u64()?))).collect();
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    let (prev, keep) = match last.as_ref() {
        Some((t, _)) if now.duration_since(*t) < STALL_MIN => (HashMap::new(), false),
        Some((t, m)) if now.duration_since(*t) <= STALL_MAX => (m.clone(), true),
        _ => (HashMap::new(), true),
    };
    if keep {
        *last = Some((now, seqs));
    }
    prev
}

/// Tells why node `i` has a fault, or None.
///
/// Why: `fold` calls it for each node. `ins` are the ids that feed node `i` (flows and `origin:` nodes).
fn why(nodes: &[Value], at: &HashMap<&str, usize>, ins: &[&str], i: usize, prev: &HashMap<String, u64>) -> Option<String> {
    let n = &nodes[i];
    let id = n["id"].as_str()?;
    if n["kind"] == "origin" || n["idle"].as_bool().unwrap_or(false) {
        return None;
    }
    if let (Some(s), Some(p)) = (n["write_seq"].as_u64(), prev.get(id)) {
        if s == *p {
            return Some("stalled: the flow is not written".into());
        }
    }
    let live = |j: usize| nodes[j]["peak_db"].as_f64().is_some_and(|d| d > SILENT_DB);
    let flows: Vec<&str> = ins.iter().copied().filter(|f| !f.starts_with("origin:")).collect();
    if !live(i) {
        if let Some(f) = flows.iter().find(|f| !at.contains_key(*f)) {
            return Some(format!("silent: its input {f} is gone"));
        }
        if let Some(f) = flows.iter().find(|f| live(at[*f])) {
            return Some(format!("silent while its input {f} has level"));
        }
        return None;
    }
    let all_silent = !flows.is_empty() && flows.len() == ins.len() && flows.iter().all(|f| at.get(f).is_some_and(|j| !live(*j) && !nodes[*j]["idle"].as_bool().unwrap_or(false)));
    all_silent.then(|| "level while each of its inputs is silent".into())
}

/// Marks the faults on the nodes and gives the roots: each node with a fault gets `fault: <why>`. Each node that
/// folds into a root gets `folded_into: <root id>`. `prev` is the write_seq of each node at the last read
/// (`previous_seqs`; empty: no stall test).
///
/// Why: graph.rs adds the result to GET /api/graph as `faults`. One fault upstream must show one time.
pub(crate) fn fold(nodes: &mut [Value], edges: &[Value], prev: &HashMap<String, u64>) -> Vec<Value> {
    let ids: Vec<String> = nodes.iter().map(|n| n["id"].as_str().unwrap_or("").to_string()).collect();
    let at: HashMap<&str, usize> = ids.iter().enumerate().map(|(i, s)| (s.as_str(), i)).collect();
    let mut ups: Vec<Vec<&str>> = vec![Vec::new(); ids.len()];
    let mut downs: Vec<Vec<usize>> = vec![Vec::new(); ids.len()];
    for e in edges {
        let (Some(from), Some(to)) = (e["from"].as_str(), e["to"].as_str()) else { continue };
        let Some(&t) = at.get(to) else { continue };
        ups[t].push(from);
        if let Some(&f) = at.get(from) {
            downs[f].push(t);
        }
    }
    let whys: Vec<Option<String>> = (0..ids.len()).map(|i| why(nodes, &at, &ups[i], i, prev)).collect();
    // The root of each node with a fault: the highest node with a fault on its path up.
    let root_of = |i: usize| -> usize {
        let mut root = i;
        let mut seen = vec![false; ids.len()];
        let mut stack = vec![i];
        seen[i] = true;
        while let Some(j) = stack.pop() {
            for f in &ups[j] {
                let Some(&k) = at.get(f) else { continue };
                if seen[k] {
                    continue;
                }
                seen[k] = true;
                if whys[k].is_some() {
                    root = k;
                }
                stack.push(k);
            }
        }
        root
    };
    let mut roots: Vec<usize> = Vec::new();
    for i in 0..ids.len() {
        if whys[i].is_some() {
            let r = root_of(i);
            if !roots.contains(&r) {
                roots.push(r);
            }
        }
    }
    let silent = |j: usize| !nodes[j]["peak_db"].as_f64().is_some_and(|d| d > SILENT_DB) && !nodes[j]["idle"].as_bool().unwrap_or(false);
    let mut folded: Vec<Option<usize>> = vec![None; ids.len()];
    let mut out = Vec::new();
    for &r in &roots {
        // Below the root: each node with a fault or silent, down the edges from the root.
        let mut below = Vec::new();
        let mut seen = vec![false; ids.len()];
        let mut stack = vec![r];
        seen[r] = true;
        while let Some(j) = stack.pop() {
            for &k in &downs[j] {
                if seen[k] || roots.contains(&k) || !(whys[k].is_some() || silent(k)) {
                    continue;
                }
                seen[k] = true;
                if folded[k].is_none() {
                    folded[k] = Some(r);
                    below.push(ids[k].clone());
                }
                stack.push(k);
            }
        }
        out.push(json!({"id": ids[r], "why": whys[r], "below": below}));
    }
    for (i, n) in nodes.iter_mut().enumerate() {
        if roots.contains(&i) {
            n["fault"] = json!(whys[i]);
        }
        if let Some(r) = folded[i] {
            n["folded_into"] = json!(ids[r]);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes a node with a level and a write_seq.
    fn node(id: &str, peak: f64, seq: u64) -> Value {
        json!({"id": id, "kind": "flow", "peak_db": peak, "write_seq": seq})
    }

    /// Makes an edge.
    fn edge(from: &str, to: &str) -> Value {
        json!({"from": from, "to": to})
    }

    /// The plant of the tests: a receiver into a router output, into a fader, into an output; and a tone, on its own
    /// path, into a second router output.
    fn plant(rx_peak: f64, rx_seq: u64) -> (Vec<Value>, Vec<Value>) {
        let nodes = vec![
            json!({"id": "origin:AES67 Studio A", "kind": "origin"}),
            node("rx", rx_peak, rx_seq),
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
        nodes.iter().filter_map(|n| Some((n["id"].as_str()?.to_string(), n["write_seq"].as_u64()? - 1))).collect()
    }

    #[test]
    fn a_stopped_receiver_is_one_fault_with_its_path_folded_under_it() {
        let (mut nodes, edges) = plant(-120.0, 5);
        let mut prev = moved(&nodes);
        prev.insert("rx".into(), 5);
        let f = fold(&mut nodes, &edges, &prev);
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(f[0]["id"], "rx");
        assert_eq!(f[0]["below"], json!(["out-1", "fader", "pgm"]));
        assert_eq!(nodes[3]["folded_into"], "rx");
        assert!(nodes[6].get("fault").is_none() && nodes[8].get("folded_into").is_none());
    }

    #[test]
    fn a_receiver_that_is_gone_folds_at_the_first_flow_that_misses_it() {
        let (mut nodes, mut edges) = plant(-120.0, 5);
        nodes.remove(1);
        edges.retain(|e| e["to"] != "rx");
        let prev = moved(&nodes);
        let f = fold(&mut nodes, &edges, &prev);
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!((f[0]["id"].as_str(), f[0]["why"].as_str()), (Some("out-1"), Some("silent: its input rx is gone")));
        assert_eq!(f[0]["below"], json!(["fader", "pgm"]));
    }

    #[test]
    fn a_silent_flow_under_a_live_input_is_the_root() {
        let (mut nodes, edges) = plant(-20.0, 5);
        let prev = moved(&nodes);
        let f = fold(&mut nodes, &edges, &prev);
        assert_eq!(f.len(), 1, "{f:?}");
        assert_eq!(f[0]["id"], "out-1");
        assert_eq!(f[0]["below"], json!(["fader", "pgm"]));
    }

    #[test]
    fn a_healthy_plant_has_no_fault() {
        let (mut nodes, edges) = plant(-20.0, 5);
        for n in nodes.iter_mut().skip(2).take(3) {
            n["peak_db"] = json!(-20.0);
        }
        let prev = moved(&nodes);
        assert!(fold(&mut nodes, &edges, &prev).is_empty());
        // With no earlier read, there is no stall test.
        assert!(fold(&mut nodes, &edges, &HashMap::new()).is_empty());
    }
}
