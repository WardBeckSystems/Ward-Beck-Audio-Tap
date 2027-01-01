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
/// feeds the flow and what occurs on the way (the same hops that the transmitters write in their SDP (Session Description Protocol)). An input from
/// outside the TAP is a node of its own (`origin:<words>`). There are no minimum / maximum bins: one read of the rings,
/// peak and RMS (root mean square) of each channel only.
///
/// With `islands=1` it gives only the islands and the unrooted flows (`islands`).
///
/// With one process per rack, the flows of the other processes come from the shared memory (graph/racks.rs), so
/// the map has the same nodes as in one process.
///
/// Why: XTM (Ward-Beck XTM console) #25 (the map, then the islands and the fault folding), XTM #107 (racks mode).
pub(crate) fn graph(query: &str) -> RouteResult {
    // full= with no flow named: no minimum / maximum bins, only heads and meters.
    let rings_reply = rings_value("bins=60&full=")?;
    let mut flows = rings_reply["flows"].as_array().cloned().unwrap_or_default();
    let others = racks::other_flows(&flows);
    flows.extend(others.flows);
    // The hops of the other processes' flows came with them (asked once, with a deadline); the others are this
    // process's own.
    let lookup = |id: &str| match others.hops.get(id) {
        Some(other_hop) => other_hop.clone(),
        None => wbs_plugin::path::hop(id),
    };
    let (mut nodes, edges, flow_count, origin_count) = build(&flows, &lookup);
    idle_by_inputs(&mut nodes, &edges);
    if query.split('&').any(|pair| pair == "islands=1" || pair == "islands=true") {
        return Ok(json_reply(&islands(&nodes, &edges)));
    }
    let previous = crate::faults::previous_write_sequences(&nodes);
    let faults = crate::faults::fold(&mut nodes, &edges, &previous);
    Ok(json_reply(&json!({"nodes": nodes, "edges": edges, "flows": flow_count, "origins": origin_count, "faults": faults})))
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
    for flow in flows {
        let Some(id) = flow["flow_id"].as_str() else { continue };
        if ids.iter().any(|seen_id| seen_id == id) {
            continue;
        }
        ids.push(id.to_string());
        let channels = flow["channels"].as_array().cloned().unwrap_or_default();
        let peak = channels.iter().filter_map(|channel| channel["peak_db"].as_f64()).fold(-120.0f64, f64::max);
        let rms = channels.iter().filter_map(|channel| channel["rms_db"].as_f64()).fold(-120.0f64, f64::max);
        let hop = lookup(id);
        let (inputs, steps) = match &hop {
            Some(found_hop) => (
                found_hop.inputs
                    .iter()
                    .map(|input| match input {
                        Input::Flow(seen_id) => json!({"flow": seen_id}),
                        Input::Origin(origin) => json!({"origin": origin}),
                    })
                    .collect::<Vec<_>>(),
                found_hop.steps
                    .iter()
                    .map(|step| json!({"what": wbs_plugin::path::text_of(step), "control": wbs_plugin::path::control_of(step)}))
                    .collect::<Vec<_>>(),
            ),
            None => (Vec::new(), Vec::new()),
        };
        if let Some(found_hop) = &hop {
            for input in &found_hop.inputs {
                let from = match input {
                    Input::Flow(seen_id) => seen_id.clone(),
                    Input::Origin(origin) => {
                        if !origins.contains(origin) {
                            origins.push(origin.clone());
                        }
                        format!("origin:{origin}")
                    }
                };
                edges.push(json!({"from": from, "to": id}));
            }
        }
        let mut node = json!({
            "id": id,
            "label": flow["label"],
            "kind": flow.get("kind").cloned().unwrap_or(json!("flow")),
            "channel_count": flow["channel_count"],
            "peak_db": peak,
            "rms_db": rms,
            "write_seq": flow["write_seq"],
            "inputs": inputs,
            "steps": steps,
        });
        if hop.as_ref().is_some_and(|found_hop| found_hop.idle) {
            node["idle"] = json!(true);
        }
        nodes.push(node);
    }
    for origin in &origins {
        nodes.push(json!({"id": format!("origin:{origin}"), "label": origin, "kind": "origin"}));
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
    let linked: std::collections::HashSet<&str> = edges.iter().flat_map(|edge| [edge["from"].as_str(), edge["to"].as_str()]).flatten().collect();
    let rooted = rooted(nodes, edges);
    let mut idle = 0;
    let (mut island_ids, mut unrooted) = (Vec::new(), Vec::new());
    for (node_index, node) in nodes.iter().enumerate() {
        let Some(id) = node["id"].as_str() else { continue };
        if node["kind"] == "origin" {
            continue;
        }
        if node["idle"].as_bool().unwrap_or(false) {
            idle += usize::from(!linked.contains(id));
            continue;
        }
        if !linked.contains(id) {
            island_ids.push(id);
        } else if !rooted[node_index] {
            unrooted.push(id);
        }
    }
    let (groups, unrooted_groups) = (grouped(&island_ids), grouped(&unrooted));
    json!({
        "islands": island_ids.len(),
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
        let prefix = id.trim_end_matches(|character: char| character.is_ascii_digit()).trim_end_matches(['-', '_']).to_string();
        match groups.iter_mut().find(|(group_prefix, _)| *group_prefix == prefix) {
            Some((_, group_ids)) => group_ids.push(id),
            None => groups.push((prefix, vec![id])),
        }
    }
    groups.sort_by(|first, second| second.1.len().cmp(&first.1.len()).then(first.0.cmp(&second.0)));
    groups.iter().map(|(group_prefix, group_ids)| json!({"prefix": group_prefix, "count": group_ids.len(), "ids": group_ids})).collect()
}

/// Gives the inputs (ids) of each node, in the order of `nodes`, and the index of each id.
/// Why: `rooted` and `idle_by_inputs` walk the edges up.
fn inputs_of_each<'a>(nodes: &'a [Value], edges: &'a [Value]) -> (Vec<Vec<&'a str>>, std::collections::HashMap<&'a str, usize>) {
    let at: std::collections::HashMap<&str, usize> = nodes.iter().enumerate().filter_map(|(node_index, node)| Some((node["id"].as_str()?, node_index))).collect();
    let mut inputs = vec![Vec::new(); nodes.len()];
    for edge in edges {
        if let (Some(from), Some(&to_index)) = (edge["from"].as_str(), edge["to"].as_str().and_then(|to_index| at.get(to_index))) {
            inputs[to_index].push(from);
        }
    }
    (inputs, at)
}

/// Tells, for each node, if a path up its inputs reaches an origin node.
/// Why: `islands` lists the flows that do not (unrooted).
fn rooted(nodes: &[Value], edges: &[Value]) -> Vec<bool> {
    let (inputs, at) = inputs_of_each(nodes, edges);
    let mut rooted_flags: Vec<bool> = nodes.iter().map(|node| node["kind"] == "origin").collect();
    // Grow the rooted set until it stops: a node is rooted when one of its inputs is rooted. Each pass adds at least
    // one node or ends, so the loop is bounded by the number of nodes (and safe with loops in the graph).
    loop {
        let mut grew = false;
        for node_index in 0..nodes.len() {
            if !rooted_flags[node_index] && inputs[node_index].iter().any(|input_id| at.get(input_id).is_some_and(|&input_index| rooted_flags[input_index])) {
                rooted_flags[node_index] = true;
                grew = true;
            }
        }
        if !grew {
            return rooted_flags;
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
    let (inputs, at) = inputs_of_each(nodes, edges);
    let inputs: Vec<Vec<Option<usize>>> = inputs.iter().map(|node_inputs| node_inputs.iter().map(|input_id| at.get(input_id).copied()).collect()).collect();
    let mut idle: Vec<bool> = nodes.iter().map(|node| node["idle"].as_bool().unwrap_or(false)).collect();
    let mut by_inputs = vec![false; nodes.len()];
    loop {
        let mut grew = false;
        for node_index in 0..nodes.len() {
            // An input that is not on the map (None) is a gone flow: a fault, not idle.
            if !idle[node_index] && !rooted[node_index] && !inputs[node_index].is_empty() && inputs[node_index].iter().all(|input_index| input_index.is_some_and(|input_index| idle[input_index])) {
                idle[node_index] = true;
                by_inputs[node_index] = true;
                grew = true;
            }
        }
        if !grew {
            break;
        }
    }
    for (_, node) in nodes.iter_mut().enumerate().filter(|(node_index, _)| by_inputs[*node_index]) {
        node["idle"] = json!(true);
        node["idle_by"] = json!("inputs");
    }
}

/// Gives the index of the POD-33 reference tone that writes `flow` (0 to 3), or None for another flow.
/// Why: `generator_off` asks the tone's own switch.
fn reference_tone_index(flow: &str) -> Option<usize> {
    match flow {
        "wbs-flow-ref-tone" => Some(0),
        "wbs-flow-ref-tone-2" => Some(1),
        "wbs-flow-ref-tone-3" => Some(2),
        "wbs-flow-ref-tone-4" => Some(3),
        _ => None,
    }
}

/// Tells if the generator that writes `flow` is off (a POD-33 tone, a Bit Spitter, the batch or the arpeggio that is
/// stopped).
///
/// Why: a stopped generator writes nothing by design. The map marks its flow idle, not stalled, and the flow does
/// not carry tone (XTM (Ward-Beck XTM console) issue 403).
fn generator_off(flow: &str) -> bool {
    if let Some(tone_index) = reference_tone_index(flow) {
        return !crate::reftones::is_on(tone_index);
    }
    crate::spitters::devices().into_iter().chain(crate::batch::devices()).chain([crate::arpeggio::device()]).chain(crate::shepard::devices()).any(|device| !device.on && device.writes.iter().any(|written| written == flow))
        || (flow == crate::ot157::FLOW_ID && !crate::ot157::is_on())
}

/// Gives the signal path of the engine's own flows (wbs_plugin::path): the edge bridge into the master, and every
/// generator (POD-33 tones, M452S Bit Spitter, the 8-channel test flows, the spitters, batch and arpeggio).
///
/// Why: the graph, the SDP i= lines and the pages show where each flow comes from.
/// Each generator is an origin of its own (`generator: <name>`), so its flow has an edge back to an origin.
pub(crate) fn hop(flow: &str) -> Option<Hop> {
    hop_of(engine(), flow)
}

/// Gives the hop of `flow` from the state of engine `media_engine` (`hop` with the engine of the process).
/// Why: a test drives an engine of its own (its source) and reads the path that follows it (host/tests/sdp_paths.rs).
fn hop_of(media_engine: &crate::MxlEngine, flow: &str) -> Option<Hop> {
    let generated = |name: &str, what: String| {
        let generated_hop = Hop::new().origin(format!("generator: {name}")).step(format!("Generated on the MXL clock (PTP / TAI): {what}"));
        // A test generator that runs carries tone: TONE OFF closes the console channels that it reaches.
        Some(if generator_off(flow) { generated_hop.idle() } else { generated_hop.carries("tone") })
    };
    match flow {
        "wbs-flow-master-stereo" => {
            let source = media_engine.active_source();
            let channel_words = if crate::source_channels(&source) == 6 { "5.1 whole (L R C LFE Ls Rs)" } else { "stereo, onto L / R" };
            Some(Hop::new().origin(format!("PipeWire source {source}")).step(format!("Edge bridge (parec): captured 48 kHz 16-bit, {channel_words}, into the Master Bus")))
        }
        "wbs-flow-ref-tone" => generated("POD-33 REF 1", "POD-33 REF 1: its own tone as set on its panel (default 1 kHz at -18 dBFS), L on L C Ls, R on R LFE Rs".into()),
        "wbs-flow-ref-tone-2" | "wbs-flow-ref-tone-3" | "wbs-flow-ref-tone-4" => generated(&format!("POD-33 REF {}", &flow[flow.len() - 1..]), format!("POD-33 REF {}: its own tone as set on its panel (default 1 kHz at -18 dBFS), L on L C Ls, R on R LFE Rs", &flow[flow.len() - 1..])),
        "wbs-flow-ref-tone-low" => generated("POD-33 low tone", format!("POD-33 tone, {} Hz sine at -18 dBFS, the same on all six channels", crate::low_tone_hertz())),
        crate::ot157::FLOW_ID => generated("M446 OT157", "M446 McCurdy OT157 oscillator: one sine as set on its panel, all six channels".into()),
        "wbs-flow-bit-spitter" => generated("M452S Bit Spitter", "M452S Bit Spitter walking ones: one bit a second, a 1 kHz square at that bit's weight (-6 ... -60 dBFS), all six channels".into()),
        "wbs-flow-8ch-id" => generated("8-Channel ID", "8-Channel ID: channel n at n x 100 Hz, -18 dBFS".into()),
        "wbs-flow-8ch-diagonal" => generated("8-Channel Diagonal", "8-Channel Diagonal: 1 kHz, -38 ... -3 dBFS rising across channels 1-8, mirrored every 2 s".into()),
        other_flow if crate::shepard::what(other_flow).is_some() => crate::shepard::what(other_flow).and_then(|(name, what)| generated(name, what.into())),
        other_flow if other_flow.starts_with("wbs-flow-batch-") && crate::batch::describe(other_flow).is_none() => {
            generated("M452F Bit Spitter batch", "M452F Bit Spitter batch bank, each pair its own source and tone at -20 dBFS (sent once the batch is switched on)".into())
        }
        _ => {
            let description = crate::spitters::describe(flow).or_else(|| crate::batch::describe(flow)).or_else(|| crate::arpeggio::describe(flow))?;
            let fault = if description.fault.is_empty() { String::new() } else { format!(", line fault {}", description.fault) };
            // The source names the generator; the arpeggio's source also tells its tempo and song, which change.
            let name = description.source.split_once(" BPM").and_then(|(before, _)| before.rsplit_once(", ")).map_or(description.source.as_str(), |(generator_name, _)| generator_name);
            generated(name, format!("{}{fault}", description.source))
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
    /// of its own in a scratch folder (no bridge runs, the live flows are not touched). Why: the SDP and NMOS (Networked Media Open Specifications)
    /// print this path.
    #[test]
    fn the_path_follows_its_source() {
        use wbs_plugin::path::Input;
        let test_engine = crate::MxlEngine::with_base("domain-path-test", &crate::tests::scratch("path-follows"));
        let master = "wbs-flow-master-stereo";
        test_engine.set_source("wbs_test_a.monitor");
        let first_hop = hop_of(&test_engine, master).expect("the engine makes the Master Bus");
        assert_eq!(first_hop.inputs, vec![Input::Origin("PipeWire source wbs_test_a.monitor".into())]);
        assert!(first_hop.steps[0].starts_with("Edge bridge (parec)"), "{first_hop:?}");

        test_engine.set_source("wbs_test_b.monitor");
        let second_hop = hop_of(&test_engine, master).unwrap();
        assert_eq!(second_hop.inputs, vec![Input::Origin("PipeWire source wbs_test_b.monitor".into())]);
        assert_ne!(second_hop, first_hop, "the hop must change when the source changes");

        test_engine.set_source("wbs_test_a.monitor");
        assert_eq!(hop_of(&test_engine, master), Some(first_hop), "the source set back gives the path back");
        assert!(hop_of(&test_engine, "wbs-not-the-engines").is_none());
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
            "wbs-flow-ot157",
        ];
        let flows: Vec<Value> = ids.iter().map(|id| flow(id)).collect();
        let (nodes, edges, flow_count, origin_count) = build(&flows, &hop);
        assert_eq!((flow_count, origin_count), (11, 11));
        let island_report = islands(&nodes, &edges);
        assert_eq!(island_report["islands"], 0, "{island_report}");
        assert!(edges.contains(&json!({"from": "origin:generator: POD-33 REF 3", "to": "wbs-flow-ref-tone-3"})));
    }

    /// Only a generator that runs carries tone (XTM issue 403): a stopped POD-33 tone is idle and has no mark.
    #[test]
    fn only_running_generators_carry_tone() {
        let _one = crate::reftones::ONE_TONE_TEST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let running = hop("wbs-flow-ref-tone-3").unwrap();
        assert_eq!(running.carries, ["tone"]);
        assert!(!running.idle);
        assert_eq!(hop("wbs-flow-8ch-id").unwrap().carries, ["tone"]);
        crate::reftones::set(3, None);
        let stopped = hop("wbs-flow-ref-tone-4").unwrap();
        crate::reftones::set(3, Some(json!({})));
        assert!(stopped.carries.is_empty(), "a stopped tone has no mark");
        assert!(stopped.idle, "a stopped tone is idle, not stalled");
        assert!(hop("wbs-flow-master-stereo").unwrap().carries.is_empty(), "the edge bridge is no tone");
    }

    /// The islands come grouped by their id less its number, the biggest group first; an idle flow is not one.
    #[test]
    fn islands_are_grouped_and_idle_flows_left_out() {
        let flows: Vec<Value> = ["wbs-a-zone-1", "wbs-a-zone-2", "wbs-b", "wbs-out-1", "wbs-fed"].iter().map(|id| flow(id)).collect();
        let lookup = |flow_id: &str| match flow_id {
            "wbs-out-1" => Some(Hop::new().idle()),
            "wbs-fed" => Some(Hop::new().origin("mic")),
            _ => None,
        };
        let (nodes, edges, _, _) = build(&flows, &lookup);
        assert_eq!(nodes[3]["idle"], true);
        let island_report = islands(&nodes, &edges);
        assert_eq!((island_report["islands"].as_u64(), island_report["idle"].as_u64()), (Some(3), Some(1)));
        assert_eq!(island_report["groups"][0], json!({"prefix": "wbs-a-zone", "count": 2, "ids": ["wbs-a-zone-1", "wbs-a-zone-2"]}));
        assert_eq!(island_report["groups"][1]["prefix"], "wbs-b");
    }

    /// A flow fed only by idle flows is idle by its inputs; a flow fed by a flow with no hop is unrooted; a flow with
    /// a path to an origin is neither (XTM #25).
    #[test]
    fn idle_spreads_down_and_unrooted_flows_are_listed() {
        let ids = ["wbs-mix", "wbs-zone-1", "wbs-zone-2", "wbs-raw", "wbs-chain", "wbs-tone", "wbs-bus", "wbs-gone-fed"];
        let flows: Vec<Value> = ids.iter().map(|id| flow(id)).collect();
        let lookup = |flow_id: &str| match flow_id {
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
        let by_id = |id: &str| nodes.iter().find(|node| node["id"] == id).unwrap().clone();
        assert_eq!((by_id("wbs-zone-1")["idle_by"].as_str(), by_id("wbs-zone-2")["idle_by"].as_str()), (Some("inputs"), Some("inputs")));
        assert!(by_id("wbs-bus")["idle"].is_null(), "a path to an origin keeps it live");
        assert!(by_id("wbs-gone-fed")["idle"].is_null(), "a gone input is a fault, not idle");
        let island_report = islands(&nodes, &edges);
        assert_eq!(island_report["islands"], 0, "{island_report}");
        assert_eq!(island_report["unrooted"], 3, "{island_report}");
        let unrooted: Vec<&str> = island_report["unrooted_groups"].as_array().unwrap().iter().flat_map(|group| group["ids"].as_array().unwrap().iter().filter_map(|listed| listed.as_str())).collect();
        assert_eq!(unrooted, ["wbs-chain", "wbs-gone-fed", "wbs-raw"]);
    }
}
