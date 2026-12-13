// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The signal map: GET /api/graph, and the signal path (hop) of each of the engine's own flows.
//!
//! Why a separate file: the map and the signal path describe the flows. They are a different job from the routes
//! (plugin.rs) and the data plane (service.rs). Users: plugin.rs (the /api/graph route, and `plug` gives `hop` to
//! wbs_plugin::path).

use serde_json::json;
use wbs_plugin::{json_reply, RouteResult};

use crate::engine;
use crate::plugin::rings_value;

/// Answers GET /api/graph: every flow that the TAP holds (its own, the test point, the receivers), with its live
/// level and its hop, and the edges between the flows. The hop is what feeds the flow and what occurs on the way
/// (the same hops that the transmitters write in their SDP). An input from outside the TAP is a node of its own
/// (`origin:<words>`). There are no min/max bins: one read of the rings, peak and RMS of each channel only.
///
/// Why: XTM #25, first step ("just the map, no fault logic yet").
pub(crate) fn graph() -> RouteResult {
    // full= with no flow named: no min/max bins, only heads and meters.
    let rep = rings_value("bins=60&full=")?;
    let flows = rep["flows"].as_array().cloned().unwrap_or_default();
    let mut nodes = Vec::new();
    let mut edges = Vec::new();
    let mut origins: Vec<String> = Vec::new();
    let mut ids: Vec<String> = Vec::new();
    for f in &flows {
        let Some(id) = f["flow_id"].as_str() else { continue };
        if ids.iter().any(|x| x == id) {
            continue;
        }
        ids.push(id.to_string());
        let chans = f["channels"].as_array().cloned().unwrap_or_default();
        let peak = chans.iter().filter_map(|c| c["peak_db"].as_f64()).fold(-120.0f64, f64::max);
        let rms = chans.iter().filter_map(|c| c["rms_db"].as_f64()).fold(-120.0f64, f64::max);
        let hop = wbs_plugin::path::hop(id);
        let (inputs, steps) = match &hop {
            Some(h) => (
                h.inputs
                    .iter()
                    .map(|i| match i {
                        wbs_plugin::path::Input::Flow(x) => json!({"flow": x}),
                        wbs_plugin::path::Input::Origin(o) => json!({"origin": o}),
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
                    wbs_plugin::path::Input::Flow(x) => x.clone(),
                    wbs_plugin::path::Input::Origin(o) => {
                        if !origins.contains(o) {
                            origins.push(o.clone());
                        }
                        format!("origin:{o}")
                    }
                };
                edges.push(json!({"from": from, "to": id}));
            }
        }
        nodes.push(json!({
            "id": id,
            "label": f["label"],
            "kind": f.get("kind").cloned().unwrap_or(json!("flow")),
            "channel_count": f["channel_count"],
            "peak_db": peak,
            "rms_db": rms,
            "write_seq": f["write_seq"],
            "inputs": inputs,
            "steps": steps,
        }));
    }
    for o in &origins {
        nodes.push(json!({"id": format!("origin:{o}"), "label": o, "kind": "origin"}));
    }
    Ok(json_reply(&json!({"nodes": nodes, "edges": edges, "flows": ids.len(), "origins": origins.len()})))
}

/// Gives the signal path of the engine's own flows (wbs_plugin::path): the edge bridge into the master, and every
/// generator (POD-33 tones, ABP-1 Bit Spitter, the 8-channel test flows, the spitters, batch and arpeggio).
///
/// Why: the graph, the SDP i= lines and the pages show where each flow comes from.
pub(crate) fn hop(flow: &str) -> Option<wbs_plugin::path::Hop> {
    use wbs_plugin::path::Hop;
    let gen = |what: String| Some(Hop::new().step(format!("Generated on the MXL clock (PTP / TAI): {what}")));
    match flow {
        "wbs-flow-master-stereo" => {
            let src = engine().active_source();
            let ch = if crate::source_channels(&src) == 6 { "5.1 whole (L R C LFE Ls Rs)" } else { "stereo, onto L / R" };
            Some(Hop::new().origin(format!("PipeWire source {src}")).step(format!("Edge bridge (parec): captured 48 kHz 16-bit, {ch}, into the Master Bus")))
        }
        "wbs-flow-ref-tone" => gen("POD-33 REF 1: its own tone as set on its panel (default 1 kHz at -18 dBFS), L on L C Ls, R on R LFE Rs".into()),
        "wbs-flow-ref-tone-2" | "wbs-flow-ref-tone-3" | "wbs-flow-ref-tone-4" => gen(format!("POD-33 REF {}: its own tone as set on its panel (default 1 kHz at -18 dBFS), L on L C Ls, R on R LFE Rs", &flow[flow.len() - 1..])),
        "wbs-flow-ref-tone-low" => gen(format!("POD-33 tone, {} Hz sine at -18 dBFS, the same on all six channels", crate::low_tone_hz())),
        "wbs-flow-bit-spitter" => gen("ABP-1 Bit Spitter walking ones: one bit a second, a 1 kHz square at that bit's weight (-6 ... -60 dBFS), all six channels".into()),
        "wbs-flow-8ch-id" => gen("8-Channel ID: channel n at n x 100 Hz, -18 dBFS".into()),
        "wbs-flow-8ch-diagonal" => gen("8-Channel Diagonal: 1 kHz, -38 ... -3 dBFS rising across channels 1-8, mirrored every 2 s".into()),
        f if f.starts_with("wbs-flow-batch-") && crate::batch::describe(f).is_none() => {
            gen("ABS-1 Bit Spitter batch bank, each pair its own source and tone at -20 dBFS (sent once the batch is switched on)".into())
        }
        _ => {
            let d = crate::spitters::describe(flow).or_else(|| crate::batch::describe(flow)).or_else(|| crate::arpeggio::describe(flow))?;
            let fault = if d.fault.is_empty() { String::new() } else { format!(", line fault {}", d.fault) };
            gen(format!("{}{fault}", d.source))
        }
    }
}
