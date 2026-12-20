// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The signal map: GET /api/graph, and the signal path (hop) of each of the engine's own flows.
//!
//! Why a separate file: the map and the signal path describe the flows. They are a different job from the routes
//! (plugin.rs) and the data plane (service.rs). Users: plugin.rs (the /api/graph route, and `plug` gives `hop` to
//! wbs_plugin::path). graph/racks.rs adds the flows of the other processes when the Tap runs one process per rack.

use serde_json::{json, Value};
use wbs_plugin::path::{Hop, Input};
use wbs_plugin::{json_reply, RouteResult};

use crate::engine;
use crate::plugin::rings_value;

mod racks;

/// Answers GET /api/graph: every flow that the TAP holds (its own, the test point, the receivers), with its live
/// level and its hop, the edges between the flows, and the faults folded to their roots (faults.rs). The hop is what
/// feeds the flow and what occurs on the way (the same hops that the transmitters write in their SDP). An input from
/// outside the TAP is a node of its own (`origin:<words>`). There are no min/max bins: one read of the rings, peak and
/// RMS of each channel only.
///
/// With `islands=1` it gives only the islands and the unrooted flows (`islands`).
///
/// With one process per rack, the flows of the other processes come from the shared memory (graph/racks.rs), so
/// the map has the same nodes as in one process.
///
/// Why: XTM #25 (the map, then the islands and the fault folding), XTM #107 (racks mode).
pub(crate) fn graph(query: &str) -> RouteResult {
    // full= with no flow named: no min/max bins, only heads and meters.
    let rep = rings_value("bins=60&full=")?;
    let mut flows = rep["flows"].as_array().cloned().unwrap_or_default();
    let others = racks::other_flows(&flows);
    flows.extend(others.flows);
    // The hops of the other processes' flows came with them (asked once, with a deadline); the others are this
    // process's own.
    let lookup = |id: &str| match others.hops.get(id) {
        Some(h) => h.clone(),
        None => wbs_plugin::path::hop(id),
    };
    let (mut nodes, edges, n_flows, n_origins) = build(&flows, &lookup);
    idle_by_inputs(&mut nodes, &edges);
    if query.split('&').any(|kv| kv == "islands=1" || kv == "islands=true") {
        return Ok(json_reply(&islands(&nodes, &edges)));
    }
    let prev = crate::faults::previous_write_sequences(&nodes);
    let faults = crate::faults::fold(&mut nodes, &edges, &prev);
    Ok(json_reply(&json!({"nodes": nodes, "edges": edges, "flows": n_flows, "origins": n_origins, "faults": faults})))
}

/// Makes the nodes and the edges of the map from the flows of the rings reply. `lookup` gives the hop of a flow.
/// Gives (nodes, edges, number of flows, number of origins).
///
/// Why: graph() calls it with the registered hops. The tests give their own lookup.
pub(crate) fn build(flows: &[Value], lookup: &dyn Fn(&str) -> Option<Hop>) -> (Vec<Value>, Vec<Value>, usize, usize) {
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    let mut origins: Vec<String> = Vec::new();
    let mut ids: Vec<String> = Vec::new();
    for f in flows {
        let Some(id) = f["flow_id"].as_str() else { continue };
        if ids.iter().any(|x| x == id) {
            continue;
        }
        ids.push(id.to_string());
        let chans = f["channels"].as_array().cloned().unwrap_or_default();
        let peak = chans.iter().filter_map(|c| c["peak_db"].as_f64()).fold(-120.0f64, f64::max);
        let rms = chans.iter().filter_map(|c| c["rms_db"].as_f64()).fold(-120.0f64, f64::max);
        let hop = lookup(id);
        let (inputs, steps) = match &hop {
            Some(h) => (
                h.inputs
                    .iter()
                    .map(|i| match i {
                        Input::Flow(x) => json!({"flow": x}),
                        Input::Origin(o) => json!({"origin": o}),
                    })
                    .collect::<Vec<_>>(),
                h.steps
                    .iter()
                    .map(|st| json!({"what": wbs_plugin::path::text_of(st), "control": wbs_plugin::path::control_of(st)}))
                    .collect::<Vec<_>>(),
            ),
            None => (Vec::new(), Vec::new()),
        };
        if let Some(h) = &hop {
            for i in &h.inputs {
                let from = match i {
                    Input::Flow(x) => x.clone(),
                    Input::Origin(o) => {
                        if !origins.contains(o) {
                            origins.push(o.clone());
                        }
                        format!("origin:{o}")
                    }
                };
                edges.push(json!({"from": from, "to": id}));
            }
        }
        let mut node = json!({
            "id": id,
            "label": f["label"],
            "kind": f.get("kind").cloned().unwrap_or(json!("flow")),
            "channel_count": f["channel_count"],
            "peak_db": peak,
            "rms_db": rms,
            "write_seq": f["write_seq"],
            "inputs": inputs,
            "steps": steps,
        });
        if hop.as_ref().is_some_and(|h| h.idle) {
            node["idle"] = json!(true);
        }
        nodes.push(node);
    }
    for o in &origins {
        nodes.push(json!({"id": format!("origin:{o}"), "label": o, "kind": "origin"}));
    }
    (nodes, edges, ids.len(), origins.len())
}

/// Gives the islands of the map and the unrooted flows, each grouped by the id less its number
/// (`wbs-stadium-zone-3` → `wbs-stadium-zone`), the biggest group first: {islands, idle, groups: [{prefix, count,
/// ids}], unrooted, unrooted_groups}.
///
/// - An island is a flow with no edge that is not idle.
/// - An unrooted flow has edges, is not idle, and has no path up to an origin (a flow up the path has no hop).
///
/// Why: XTM #25: every flow that is not idle must have a path back to an origin. The lists tell which hops are still
/// missing.
pub(crate) fn islands(nodes: &[Value], edges: &[Value]) -> Value {
    let linked: std::collections::HashSet<&str> = edges.iter().flat_map(|e| [e["from"].as_str(), e["to"].as_str()]).flatten().collect();
    let rooted = rooted(nodes, edges);
    let mut idle = 0;
    let (mut isl, mut unrooted) = (Vec::new(), Vec::new());
    for (i, n) in nodes.iter().enumerate() {
        let Some(id) = n["id"].as_str() else { continue };
        if n["kind"] == "origin" {
            continue;
        }
        if n["idle"].as_bool().unwrap_or(false) {
            idle += usize::from(!linked.contains(id));
            continue;
        }
        if !linked.contains(id) {
            isl.push(id);
        } else if !rooted[i] {
            unrooted.push(id);
        }
    }
    let (groups, unrooted_groups) = (grouped(&isl), grouped(&unrooted));
    json!({
        "islands": isl.len(),
        "idle": idle,
        "groups": groups,
        "unrooted": unrooted.len(),
        "unrooted_groups": unrooted_groups,
    })
}

/// Groups flow ids by the id less its number, the biggest group first: [{prefix, count, ids}].
/// Why: `islands` gives two lists in this form.
fn grouped(ids: &[&str]) -> Vec<Value> {
    let mut groups: Vec<(String, Vec<&str>)> = Vec::new();
    for id in ids {
        let prefix = id.trim_end_matches(|c: char| c.is_ascii_digit()).trim_end_matches(['-', '_']).to_string();
        match groups.iter_mut().find(|(p, _)| *p == prefix) {
            Some((_, v)) => v.push(id),
            None => groups.push((prefix, vec![id])),
        }
    }
    groups.sort_by(|a, b| b.1.len().cmp(&a.1.len()).then(a.0.cmp(&b.0)));
    groups.iter().map(|(p, v)| json!({"prefix": p, "count": v.len(), "ids": v})).collect()
}

/// Gives the inputs (ids) of each node, in the order of `nodes`, and the index of each id.
/// Why: `rooted` and `idle_by_inputs` walk the edges up.
fn ups<'a>(nodes: &'a [Value], edges: &'a [Value]) -> (Vec<Vec<&'a str>>, std::collections::HashMap<&'a str, usize>) {
    let at: std::collections::HashMap<&str, usize> = nodes.iter().enumerate().filter_map(|(i, n)| Some((n["id"].as_str()?, i))).collect();
    let mut ups = vec![Vec::new(); nodes.len()];
    for e in edges {
        if let (Some(f), Some(&t)) = (e["from"].as_str(), e["to"].as_str().and_then(|t| at.get(t))) {
            ups[t].push(f);
        }
    }
    (ups, at)
}

/// Tells, for each node, if a path up its inputs reaches an origin node.
/// Why: `islands` lists the flows that do not (unrooted).
fn rooted(nodes: &[Value], edges: &[Value]) -> Vec<bool> {
    let (ups, at) = ups(nodes, edges);
    let mut r: Vec<bool> = nodes.iter().map(|n| n["kind"] == "origin").collect();
    // Grow the rooted set until it stops: a node is rooted when one of its inputs is rooted. Each pass adds at least
    // one node or ends, so the loop is bounded by the number of nodes (and safe with loops in the graph).
    loop {
        let mut grew = false;
        for i in 0..nodes.len() {
            if !r[i] && ups[i].iter().any(|f| at.get(f).is_some_and(|&j| r[j])) {
                r[i] = true;
                grew = true;
            }
        }
        if !grew {
            return r;
        }
    }
}

/// Marks idle each node with no path up to an origin whose inputs are all idle flows (`idle: true, idle_by:
/// "inputs"`), until no more change.
///
/// Why: XTM #25: a flow fed only by flows that carry nothing by design (a zone fed by a place with no live position)
/// carries nothing by design too. It is neither a gap in the map nor a fault.
pub(crate) fn idle_by_inputs(nodes: &mut [Value], edges: &[Value]) {
    let rooted = rooted(nodes, edges);
    let (ups, at) = ups(nodes, edges);
    let ups: Vec<Vec<Option<usize>>> = ups.iter().map(|u| u.iter().map(|f| at.get(f).copied()).collect()).collect();
    let mut idle: Vec<bool> = nodes.iter().map(|n| n["idle"].as_bool().unwrap_or(false)).collect();
    let mut by_inputs = vec![false; nodes.len()];
    loop {
        let mut grew = false;
        for i in 0..nodes.len() {
            // An input that is not on the map (None) is a gone flow: a fault, not idle.
            if !idle[i] && !rooted[i] && !ups[i].is_empty() && ups[i].iter().all(|j| j.is_some_and(|j| idle[j])) {
                idle[i] = true;
                by_inputs[i] = true;
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    for (_, n) in nodes.iter_mut().enumerate().filter(|(i, _)| by_inputs[*i]) {
        n["idle"] = json!(true);
        n["idle_by"] = json!("inputs");
    }
}

/// Tells if the generator that writes `flow` is off (a Bit Spitter, the batch or the arpeggio that is stopped).
///
/// Why: a stopped generator writes nothing by design. The map marks its flow idle, not stalled.
fn generator_off(flow: &str) -> bool {
    crate::spitters::devices().into_iter().chain(crate::batch::devices()).chain([crate::arpeggio::device()]).chain(crate::shepard::devices()).any(|d| !d.on && d.writes.iter().any(|w| w == flow))
}

/// Gives the signal path of the engine's own flows (wbs_plugin::path): the edge bridge into the master, and every
/// generator (POD-33 tones, M452S Bit Spitter, the 8-channel test flows, the spitters, batch and arpeggio).
///
/// Why: the graph, the SDP i= lines and the pages show where each flow comes from.
/// Each generator is an origin of its own (`generator: <name>`), so its flow has an edge back to an origin.
pub(crate) fn hop(flow: &str) -> Option<Hop> {
    hop_of(engine(), flow)
}

/// Gives the hop of `flow` from the state of engine `e` (`hop` with the engine of the process).
/// Why: a test drives an engine of its own (its source) and reads the path that follows it (host/tests/sdp_paths.rs).
fn hop_of(e: &crate::MxlEngine, flow: &str) -> Option<Hop> {
    let gen = |name: &str, what: String| {
        let h = Hop::new().origin(format!("generator: {name}")).step(format!("Generated on the MXL clock (PTP / TAI): {what}"));
        Some(if generator_off(flow) { h.idle() } else { h })
    };
    match flow {
        "wbs-flow-master-stereo" => {
            let src = e.active_source();
            let ch = if crate::source_channels(&src) == 6 { "5.1 whole (L R C LFE Ls Rs)" } else { "stereo, onto L / R" };
            Some(Hop::new().origin(format!("PipeWire source {src}")).step(format!("Edge bridge (parec): captured 48 kHz 16-bit, {ch}, into the Master Bus")))
        }
        "wbs-flow-ref-tone" => gen("POD-33 REF 1", "POD-33 REF 1: its own tone as set on its panel (default 1 kHz at -18 dBFS), L on L C Ls, R on R LFE Rs".into()),
        "wbs-flow-ref-tone-2" | "wbs-flow-ref-tone-3" | "wbs-flow-ref-tone-4" => gen(&format!("POD-33 REF {}", &flow[flow.len() - 1..]), format!("POD-33 REF {}: its own tone as set on its panel (default 1 kHz at -18 dBFS), L on L C Ls, R on R LFE Rs", &flow[flow.len() - 1..])),
        "wbs-flow-ref-tone-low" => gen("POD-33 low tone", format!("POD-33 tone, {} Hz sine at -18 dBFS, the same on all six channels", crate::low_tone_hertz())),
        "wbs-flow-bit-spitter" => gen("M452S Bit Spitter", "M452S Bit Spitter walking ones: one bit a second, a 1 kHz square at that bit's weight (-6 ... -60 dBFS), all six channels".into()),
        "wbs-flow-8ch-id" => gen("8-Channel ID", "8-Channel ID: channel n at n x 100 Hz, -18 dBFS".into()),
        "wbs-flow-8ch-diagonal" => gen("8-Channel Diagonal", "8-Channel Diagonal: 1 kHz, -38 ... -3 dBFS rising across channels 1-8, mirrored every 2 s".into()),
        f if crate::shepard::what(f).is_some() => crate::shepard::what(f).and_then(|(name, what)| gen(name, what.into())),
        f if f.starts_with("wbs-flow-batch-") && crate::batch::describe(f).is_none() => {
            gen("M452F Bit Spitter batch", "M452F Bit Spitter batch bank, each pair its own source and tone at -20 dBFS (sent once the batch is switched on)".into())
        }
        _ => {
            let d = crate::spitters::describe(flow).or_else(|| crate::batch::describe(flow)).or_else(|| crate::arpeggio::describe(flow))?;
            let fault = if d.fault.is_empty() { String::new() } else { format!(", line fault {}", d.fault) };
            // The source names the generator; the arpeggio's source also tells its tempo and song, which change.
            let name = d.source.split_once(" BPM").and_then(|(s, _)| s.rsplit_once(", ")).map_or(d.source.as_str(), |(n, _)| n);
            gen(name, format!("{}{fault}", d.source))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Makes a flow of the rings reply.
    fn flow(id: &str) -> Value {
        json!({"flow_id": id, "label": id, "channel_count": 2, "write_seq": 1, "channels": [{"peak_db": -20.0, "rms_db": -23.0}]})
    }

    /// The path of the Master Bus follows its source (the SDP contract, host/tests/sdp_paths.rs): the PipeWire source
    /// set on the engine is the origin of wbs-flow-master-stereo, and another source set changes the hop. An engine
    /// of its own in a scratch folder (no bridge runs, the live flows are not touched). Why: the SDP and NMOS print
    /// this path.
    #[test]
    fn the_path_follows_its_source() {
        use wbs_plugin::path::Input;
        let e = crate::MxlEngine::with_base("domain-path-test", &crate::tests::scratch("path-follows"));
        let master = "wbs-flow-master-stereo";
        e.set_source("wbs_test_a.monitor");
        let a = hop_of(&e, master).expect("the engine makes the Master Bus");
        assert_eq!(a.inputs, vec![Input::Origin("PipeWire source wbs_test_a.monitor".into())]);
        assert!(a.steps[0].starts_with("Edge bridge (parec)"), "{a:?}");

        e.set_source("wbs_test_b.monitor");
        let b = hop_of(&e, master).unwrap();
        assert_eq!(b.inputs, vec![Input::Origin("PipeWire source wbs_test_b.monitor".into())]);
        assert_ne!(b, a, "the hop must change when the source changes");

        e.set_source("wbs_test_a.monitor");
        assert_eq!(hop_of(&e, master), Some(a), "the source set back gives the path back");
        assert!(hop_of(&e, "wbs-not-the-engines").is_none());
    }

    /// The ratchet of XTM #25: each generator flow of the engine has an origin, so none is an island.
    #[test]
    fn the_engine_generators_are_no_islands() {
        let ids = [
            "wbs-flow-ref-tone",
            "wbs-flow-ref-tone-2",
            "wbs-flow-ref-tone-3",
            "wbs-flow-ref-tone-4",
            "wbs-flow-ref-tone-low",
            "wbs-flow-bit-spitter",
            "wbs-flow-8ch-id",
            "wbs-flow-8ch-diagonal",
            "wbs-flow-shepard-up",
            "wbs-flow-shepard-down",
        ];
        let flows: Vec<Value> = ids.iter().map(|i| flow(i)).collect();
        let (nodes, edges, n, o) = build(&flows, &hop);
        assert_eq!((n, o), (10, 10));
        let isl = islands(&nodes, &edges);
        assert_eq!(isl["islands"], 0, "{isl}");
        assert!(edges.contains(&json!({"from": "origin:generator: POD-33 REF 3", "to": "wbs-flow-ref-tone-3"})));
    }

    /// The islands come grouped by their id less its number, the biggest group first; an idle flow is not one.
    #[test]
    fn islands_are_grouped_and_idle_flows_left_out() {
        let flows: Vec<Value> = ["wbs-a-zone-1", "wbs-a-zone-2", "wbs-b", "wbs-out-1", "wbs-fed"].iter().map(|i| flow(i)).collect();
        let lookup = |f: &str| match f {
            "wbs-out-1" => Some(Hop::new().idle()),
            "wbs-fed" => Some(Hop::new().origin("mic")),
            _ => None,
        };
        let (nodes, edges, _, _) = build(&flows, &lookup);
        assert_eq!(nodes[3]["idle"], true);
        let isl = islands(&nodes, &edges);
        assert_eq!((isl["islands"].as_u64(), isl["idle"].as_u64()), (Some(3), Some(1)));
        assert_eq!(isl["groups"][0], json!({"prefix": "wbs-a-zone", "count": 2, "ids": ["wbs-a-zone-1", "wbs-a-zone-2"]}));
        assert_eq!(isl["groups"][1]["prefix"], "wbs-b");
    }

    /// A flow fed only by idle flows is idle by its inputs; a flow fed by a flow with no hop is unrooted; a flow with
    /// a path to an origin is neither (XTM #25).
    #[test]
    fn idle_spreads_down_and_unrooted_flows_are_listed() {
        let ids = ["wbs-mix", "wbs-zone-1", "wbs-zone-2", "wbs-raw", "wbs-chain", "wbs-tone", "wbs-bus", "wbs-gone-fed"];
        let flows: Vec<Value> = ids.iter().map(|i| flow(i)).collect();
        let lookup = |f: &str| match f {
            "wbs-mix" => Some(Hop::new().idle()),
            "wbs-zone-1" => Some(Hop::new().flow("wbs-mix")),
            "wbs-zone-2" => Some(Hop::new().flow("wbs-zone-1")),
            "wbs-chain" => Some(Hop::new().flow("wbs-raw")),
            "wbs-tone" => Some(Hop::new().origin("generator: tone")),
            "wbs-bus" => Some(Hop::new().flow("wbs-tone").flow("wbs-mix")),
            "wbs-gone-fed" => Some(Hop::new().flow("wbs-not-there")),
            _ => None,
        };
        let (mut nodes, edges, _, _) = build(&flows, &lookup);
        idle_by_inputs(&mut nodes, &edges);
        let by_id = |id: &str| nodes.iter().find(|n| n["id"] == id).unwrap().clone();
        assert_eq!((by_id("wbs-zone-1")["idle_by"].as_str(), by_id("wbs-zone-2")["idle_by"].as_str()), (Some("inputs"), Some("inputs")));
        assert!(by_id("wbs-bus")["idle"].is_null(), "a path to an origin keeps it live");
        assert!(by_id("wbs-gone-fed")["idle"].is_null(), "a gone input is a fault, not idle");
        let isl = islands(&nodes, &edges);
        assert_eq!(isl["islands"], 0, "{isl}");
        assert_eq!(isl["unrooted"], 3, "{isl}");
        let unrooted: Vec<&str> = isl["unrooted_groups"].as_array().unwrap().iter().flat_map(|g| g["ids"].as_array().unwrap().iter().filter_map(|v| v.as_str())).collect();
        assert_eq!(unrooted, ["wbs-chain", "wbs-gone-fed", "wbs-raw"]);
    }
}
