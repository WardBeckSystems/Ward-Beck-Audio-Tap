// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The outputs of the router: the ROUTER of the XTM (Ward-Beck XTM console), with its OUT 1 … OUT 12 columns.
//!
//! User request, 2026-12-06: "more outputs", "when this route is changed … it shall map as close to 0 latency … the in
//! to the out".
//!
//! Outputs:
//! - There are twelve MXL (Media eXchange Layer) flows, wbs-router-out-1 … -12 (2026-12-08: RTR (Right Top Rear) 11 and 12 for the second rack).
//! - Each output is its own AES67 transmitter (groups .191 … .202, apps/aes67).
//! - An output is the sum of the inputs routed to it, at unity gain, then its own gain (0 decibels unless a
//!   caller sets one). The inputs are any MXL flows with N channels.
//!   The output is as wide as its widest input; a narrower input goes on the first channels.
//!
//! Zero latency:
//! - Each ring is phase-locked to TAI (International Atomic Time), so the place of a sample in its ring is its time.
//! - The worker writes the samples of an output at the same sample index as its inputs (`wbs_mxl::write_planar_at`).
//!   Thus a sample leaves the router with the time stamp that it came in with, and the AES67 packets carry it.
//! - An input whose head stands still for 60 milliseconds gives silence and holds no output back; the others go on.
//!   When it writes again, only what it writes from then on is heard (worker.rs, Ward-Beck-Audio-Tap#116).
//! - The worker looks each 1 millisecond, so the output has the input's samples within approximately 1 millisecond of wall time.
//! - A route change sounds as soon as the discovery thread has opened the new input, normally a few passes later. No
//!   buffer is behind it. The audio loop itself looks for no flow (WardBeckSystems/WBSps.ca-Site-building-tools#64).
//!
//! No feedback: a router flow is not an input, and a flow that the destination already feeds through modules is
//! refused too (`no_loop`, Ward-Beck-Audio-Tap#118).
//!
//! The INSERT RETURNS. The user, 2026-12-10: "if it's routed there to that input in the input section, this is the
//! way"; "each insert return is a destination in the INPUTS router, whatever you route there comes back in".
//! - There are 136 more destinations after the twelve outputs.
//! - Out 13 … 140 = insert channel 1 … 128 (wbs-router-ins-ch-<n>), the insert returns of the FADERS strips. 25 … 48 are there
//!   since 2026-12-12, 49 … 128 since 2026-12-13.
//! - Out 141 … 148 = insert SG 1 … 8 (wbs-router-ins-sg-<n>), the returns of the M473 sub-groups.
//! - Out 149 … 276 = `PRE EQ` insert channel 1 … 128 (wbs-router-ins-preeq-ch-<n>), and out 277 … 404 = POST FADER insert
//!   channel 1 … 128 (wbs-router-ins-post-ch-<n>): the returns of the two other INSERT points of a FADERS strip. They
//!   are after the sub-groups, so that no older destination moves.
//! - The worker sums a return in the same way. But a return has a flow only while something is routed to it. With
//!   no route there is no flow, so the insert passes dry. A return is not a transmitter.
//!
//! API (Application Programming Interface):
//! ```text
//! GET  /api/router   {outputs: [{out, flow, label, kind: "out"|"ins_ch"|"ins_sg"|"ins_pre_eq"|"ins_post", n,
//!                    inputs: [flow], channels, gain_decibels, dbfs: [..], error}] ×404, tick_ms, latency_samples}
//! POST /api/router   {out: 1…404, inputs: [flow]}          the whole list
//!                    {out: 1…404, flow, on: boolean}           one crosspoint
//!                    {out: 1…404, label}                    its name (the transmitter's)
//!                    {out: 1…404, gain_decibels: -96 … 20}  its gain, with any of the above or alone
//!                    {ins_ch: 1…128, …} / {ins_sg: 1…8, …} / {ins_pre_eq: 1…128, …} / {ins_post: 1…128, …}
//!                                                              an insert return by name, in place of `out`
//! ```
//! The routes stay in router.json beside the log.
//!
//! The browser tab of the page comes in as its own flow (wbs-flow-browser-tab), so it routes as any input. Since
//! 2026-12-12 that ingest and the browser's microphone are in the BROWSER module (XTM #83,
//! XTM.WBSps.ca/Browser.WBSps.ca rust/, crate wbs-browser), not in this crate.
//!
//! Files:
//! - lib.rs: the destinations, the route table, the status and the POST (this file).
//! - worker.rs: the audio thread that reads the inputs and writes the outputs.
//! - discovery.rs: the thread that looks for the routed inputs, opens them and closes them.
//! - mix.rs: the sum of one block (`mix_block`), which tests/golden.rs checks against tests/golden/.
//! - store.rs: router.json.
//! - loop_tests.rs: the refusal of a loop through a module.
//! - pass_tests.rs: one pass of the audio loop at a given time: a stalled input, a width change, a restart.
//! - discovery_tests.rs: what the discovery does with a late answer, a route that is gone and a flow it cannot take.
//! - stall_tests.rs: the worker thread in real time, with an input that stops.
//! - plugin.rs: the host plugin, /api/router and the signal-path step.
//!
//! Golden files: re-write them after a meant change of the sound with
//! `WBS_GOLDEN_BLESS=1 cargo test -p wbs-router --test golden`.

mod mix;
pub use mix::{apply_gain, mix_block, mix_into};
mod plugin;
pub use plugin::plug;

mod discovery;
pub mod source_routes;
pub mod sources;
mod store;
mod worker;
#[cfg(test)]
mod stall_tests;
#[cfg(test)]
mod loop_tests;
#[cfg(test)]
mod pass_tests;
#[cfg(test)]
mod discovery_tests;
#[cfg(test)]
mod allocation_tests;

use store::{restore, save};
use worker::worker;

use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use wbs_rackio::lock;

/// The number of outputs of the router. Why: the outputs come before the insert returns in each list.
pub const OUTPUTS: usize = 12;
/// The sample rate of the router, in hertz. Why: the router reads and writes only 48 kHz flows.
const SAMPLE_RATE: u32 = 48000;
/// The time between two passes of the worker, in milliseconds. Why: it sets the latency in wall time (approximately 1 millisecond).
pub const TICK_MILLISECONDS: u64 = 1;

/// The number of channel insert returns: one for each FADERS strip (128; 25 … 128 are the user's own, user 2026-12-12
/// and 2026-12-13: "Make the console 128 channels wide").
///
/// Why: each strip insert needs a return destination. A return is written only while something is routed to it, so
/// the unused returns cost nothing.
pub const INSERT_CHANNELS: usize = 128;
/// The value of INSERT_CHANNELS before 2026-12-12. Why: in a router.json of that time (no {kind, n}), the sub-group returns
/// come directly after channel 24. The files of the 48-channel console carry {kind, n}, so they keep their places.
const INSERT_CHANNELS_BEFORE: usize = 24;
/// The number of sub-group insert returns: one for each M473 sub-group. Why: each sub-group insert needs a return.
pub const INSERT_SUBGROUPS: usize = 8;
/// The destinations of the first two kinds of insert return. Why: the `PRE EQ` and POST FADER returns come after them.
const FIRST_RETURNS_END: usize = OUTPUTS + INSERT_CHANNELS + INSERT_SUBGROUPS;
/// The number of destinations: the twelve outputs, then the insert returns. Why: the state has one entry for each.
pub const DESTINATIONS: usize = FIRST_RETURNS_END + 2 * INSERT_CHANNELS;

/// The places of the route table: the destinations of the router, then the named sources (sources.rs, XTM issue
/// WardBeckSystems/XTM.WBSps.ca#443). Why: GET /api/router, router.json and the snapshots stay at `DESTINATIONS`;
/// the worker writes each place.
pub(crate) const PLACES: usize = DESTINATIONS + sources::SOURCES;

/// The kinds of insert return that a POST can name, each with its first destination less one and how many there are.
const RETURN_KINDS: [(&str, usize, usize); 4] = [
    ("ins_ch", OUTPUTS, INSERT_CHANNELS),
    ("ins_sg", OUTPUTS + INSERT_CHANNELS, INSERT_SUBGROUPS),
    ("ins_pre_eq", FIRST_RETURNS_END, INSERT_CHANNELS),
    ("ins_post", FIRST_RETURNS_END + INSERT_CHANNELS, INSERT_CHANNELS),
];

/// Gives the kind of destination `destination` (from 1): ("out", n), ("ins_ch", strip), ("ins_sg", group),
/// ("ins_pre_eq", strip) or ("ins_post", strip).
/// Why: the status, the devices, the labels and the store name a destination by its kind.
pub fn destination_kind(destination: usize) -> (&'static str, usize) {
    if destination > DESTINATIONS {
        return ("source", destination - DESTINATIONS);
    }
    RETURN_KINDS
        .iter()
        .rev()
        .find(|(_, before, _)| destination > *before)
        .map_or(("out", destination), |(kind, before, _)| (*kind, destination - before))
}
/// Tells if destination `destination` is an insert return. Why: a return is written only while something is routed to it.
fn is_return(destination: usize) -> bool {
    destination > OUTPUTS && destination <= DESTINATIONS
}

/// Gives the flow ID of destination `destination` (from 1). Why: the worker writes this flow; the devices give it.
pub fn output_flow_id(destination: usize) -> String {
    match destination_kind(destination) {
        ("out", number) => format!("wbs-router-out-{number}"),
        ("source", number) => format!("wbs-source-{number}"),
        ("ins_ch", number) => format!("wbs-router-ins-ch-{number}"),
        ("ins_pre_eq", number) => format!("wbs-router-ins-preeq-ch-{number}"),
        ("ins_post", number) => format!("wbs-router-ins-post-ch-{number}"),
        (_, number) => format!("wbs-router-ins-sg-{number}"),
    }
}

/// The lowest and the highest gain of a destination, in decibels. Why: POST and router.json are held to this range.
const GAIN_LOWEST: f64 = -96.0;
const GAIN_HIGHEST: f64 = 20.0;

/// The most inputs of one destination. Why: each input is a reader, and each look at the list goes over all of them.
const MOST_INPUTS: usize = 256;

/// The route and the state of one destination: its inputs, label, gain, width, levels and error.
/// Why: the POST writes the route; the worker writes the width, the levels and the error.
#[derive(Clone, Default)]
struct Output {
    inputs: Vec<String>,
    label: String,
    gain_decibels: f64,
    channels: usize,
    dbfs: Vec<f64>,
    error: String,
    /// The fixed width of a named source, 1 or 2; 0 for a destination whose width follows its inputs, and for a
    /// source that is not declared (no flow).
    fixed_width: usize,
    /// The first channel of the input that a named source takes, from 0.
    first_channel: usize,
}

/// The route table: one `Output` for each destination. Why: one table for the whole Tap.
struct Router {
    outputs: Vec<Output>,
}

/// Gives the route table. Why: the routes, the worker and the store share it.
fn router() -> &'static Mutex<Router> {
    static ROUTER: OnceLock<Mutex<Router>> = OnceLock::new();
    ROUTER.get_or_init(|| Mutex::new(Router { outputs: vec![Output::default(); PLACES] }))
}
/// The revision of the route table. Why: the worker copies the table only when this number changes.
static REVISION: AtomicU64 = AtomicU64::new(1);

/// Gives the label of destination `destination`: the user's label, else a default ("ROUTER OUT 1", "INS CH 2").
/// Why: the status, the devices and the flow names show the label.
fn label_of(destination: usize, output: &Output) -> String {
    if !output.label.is_empty() {
        return output.label.clone();
    }
    match destination_kind(destination) {
        ("out", number) => format!("ROUTER OUT {number}"),
        ("source", number) => format!("SOURCE {number}"),
        ("ins_ch", number) => format!("INS CH {number}"),
        ("ins_pre_eq", number) => format!("PRE EQ INS CH {number}"),
        ("ins_post", number) => format!("POST INS CH {number}"),
        (_, number) => format!("INS SG {number}"),
    }
}

/// Gives GET /api/router: each destination with its route, width, levels and error.
/// Why: the XTM ROUTER and the router service read it.
pub fn status() -> Value {
    // The audio thread waits for this lock: it is held for a copy only, and the text is built after that.
    let outputs = lock(router()).outputs.clone();
    let output_list: Vec<Value> = outputs
        .iter()
        // the named sources are not destinations of the router: GET /api/sources has them
        .take(DESTINATIONS)
        .enumerate()
        .map(|(index, output)| {
            let (kind, number) = destination_kind(index + 1);
            json!({"out": index + 1, "flow": output_flow_id(index + 1), "label": label_of(index + 1, output), "kind": kind, "n": number, "inputs": output.inputs,
                   "gain_decibels": output.gain_decibels, "channels": output.channels, "dbfs": output.dbfs, "error": output.error})
        })
        .collect();
    json!({"outputs": output_list, "tick_ms": TICK_MILLISECONDS, "latency_samples": 0})
}

/// Gives the devices of the router: the twelve outputs (RTR 1 … 12, kind "router-output"), and each insert return
/// while something is routed to it (kind "insert-return").
///
/// Why: GET /api/plugins lists them. It copies the outputs under the lock of the router and does no I/O.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let outputs = lock(router()).outputs.clone();
    outputs
        .iter()
        .take(DESTINATIONS)
        .enumerate()
        .filter(|(index, output)| !is_return(index + 1) || !output.inputs.is_empty())
        .map(|(index, output)| {
            let destination = index + 1;
            let (kind, number) = destination_kind(destination);
            let (id, device_kind, endpoint) = match kind {
                "out" => (format!("rtr{number}"), "router-output", format!("/api/router#out={destination}")),
                "ins_ch" => (format!("ins-ch-{number}"), "insert-return", format!("/api/router#ins_ch={number}")),
                "ins_pre_eq" => (format!("ins-preeq-ch-{number}"), "insert-return", format!("/api/router#ins_pre_eq={number}")),
                "ins_post" => (format!("ins-post-ch-{number}"), "insert-return", format!("/api/router#ins_post={number}")),
                _ => (format!("ins-sg-{number}"), "insert-return", format!("/api/router#ins_sg={number}")),
            };
            wbs_plugin::Device {
                id,
                label: label_of(destination, output),
                kind: device_kind.into(),
                on: !output.inputs.is_empty(),
                writes: vec![output_flow_id(destination)],
                reads: output.inputs.clone(),
                endpoints: vec![endpoint],
                // `input_places`: one input place, listed also while nothing is routed (XTM (Ward-Beck XTM console) issue 260)
                extra: json!({"input_places": 1, "out": destination, "channels": output.channels, "error": output.error}),
            }
        })
        .collect()
}

/// Tells if the router can take a flow as an input: any flow, but not its own outputs.
/// Why: a router output must not feed the router (no feedback).
fn usable(flow: &str) -> bool {
    !flow.is_empty() && !flow.starts_with("wbs-router-")
}

/// Refuses `flow` as a new input of destination `destination` when that destination is already on the signal path of
/// the flow: a module takes the destination and gives the flow (Ward-Beck-Audio-Tap#118).
///
/// Why: the sum would feed itself and howl. The caller must not hold the lock of the router: the walk asks the router's
/// own lookup. Limit: the walk sees only what the applications of this Tap tell (wbs_plugin::path).
fn no_loop(destination: usize, flow: &str) -> Result<(), String> {
    if !wbs_plugin::path::upstream(flow).contains(&output_flow_id(destination)) {
        return Ok(());
    }
    let name = label_of(destination, &Output::default());
    Err(format!("{flow}: not routed to {name}, because it is already fed by {name} (a loop: feedback)"))
}

/// Gives the destination that a POST names: an insert return by its kind and number, else `out`.
/// Why: a caller names a return without its place in the list.
fn destination_of(fields: &Map<String, Value>) -> Result<usize, String> {
    for (kind, before, count) in RETURN_KINDS {
        let Some(requested) = fields.get(kind) else { continue };
        let number = requested.as_u64().filter(|candidate| (1..=count as u64).contains(candidate)).ok_or(format!("{kind}: 1 … {count}"))?;
        return Ok(before + number as usize);
    }
    Ok(fields.get("out").and_then(Value::as_u64).ok_or(format!("out: 1 … {DESTINATIONS}"))? as usize)
}

/// Applies POST /api/router: the whole input list, one crosspoint or a label, for an output or an insert return.
/// Gives the new status, or an error text.
///
/// A new input that the destination already feeds, also through modules, is refused (`no_loop`).
///
/// Why: the XTM ROUTER and the insert keys set the routes with it.
pub fn post(fields: &Map<String, Value>) -> Result<Value, String> {
    let destination = destination_of(fields)?;
    if !(1..=DESTINATIONS).contains(&destination) {
        return Err(format!("out: 1 … {DESTINATIONS}"));
    }
    {
        if fields.get("inputs").and_then(Value::as_array).is_some_and(|list| list.len() > MOST_INPUTS) {
            return Err(format!("inputs: at most {MOST_INPUTS}"));
        }
        // One change at a time. Why: two changes checked together could close a loop that neither of them sees.
        static CHANGE: Mutex<()> = Mutex::new(());
        let _change = lock(&CHANGE);
        // The signal paths are walked before the router is locked. An input that is routed already is not checked.
        let routed = lock(router()).outputs[destination - 1].inputs.clone();
        let listed = fields.get("inputs").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str);
        let switched_on = fields.get("flow").and_then(Value::as_str).filter(|_| fields.get("on").and_then(Value::as_bool).unwrap_or(true));
        for flow in listed.chain(switched_on).filter(|flow| usable(flow) && !routed.iter().any(|input| input == flow)) {
            no_loop(destination, flow)?;
        }
        // Checked before anything changes. Why: a refused request changes nothing.
        if switched_on.is_some_and(|flow| routed.len() >= MOST_INPUTS && !routed.iter().any(|input| input == flow)) {
            return Err(format!("inputs: at most {MOST_INPUTS}"));
        }
        let gain = match fields.get("gain_decibels") {
            Some(value) => Some(value.as_f64().filter(|decibels| (GAIN_LOWEST..=GAIN_HIGHEST).contains(decibels)).ok_or(format!("gain_decibels: {GAIN_LOWEST} … {GAIN_HIGHEST}"))?),
            None => None,
        };
        let mut locked = lock(router());
        let output = &mut locked.outputs[destination - 1];
        if let Some(decibels) = gain {
            output.gain_decibels = decibels;
        }
        if let Some(list) = fields.get("inputs") {
            let list = list.as_array().ok_or("inputs: a list of flow ids")?;
            let mut unique: Vec<String> = Vec::new();
            for entry in list {
                let flow = entry.as_str().ok_or("inputs: flow ids")?.to_string();
                if !usable(&flow) {
                    return Err(format!("{flow}: not an input (a router output cannot feed the router)"));
                }
                if !unique.contains(&flow) {
                    unique.push(flow);
                }
            }
            output.inputs = unique;
        }
        if let Some(flow) = fields.get("flow").and_then(Value::as_str) {
            if !usable(flow) {
                return Err(format!("{flow}: not an input (a router output cannot feed the router)"));
            }
            let on = fields.get("on").and_then(Value::as_bool).unwrap_or(true);
            output.inputs.retain(|input| input != flow);
            if on {
                output.inputs.push(flow.to_string());
            }
        }
        if let Some(label) = fields.get("label").and_then(Value::as_str) {
            output.label = label.chars().filter(|character| !character.is_control()).take(64).collect::<String>().trim().to_string();
        }
    }
    REVISION.fetch_add(1, Ordering::AcqRel);
    save();
    Ok(status())
}

/// Starts the router one time: it restores router.json and starts the worker. Call it when the MXL engine is up.
/// Why: `plug` calls it 3 s after the host starts.
pub fn start() {
    static ONCE: OnceLock<()> = OnceLock::new();
    if ONCE.set(()).is_err() {
        return;
    }
    restore();
    // the named sources take their inputs again, as sources.json has them
    source_routes::restore();
    REVISION.fetch_add(1, Ordering::AcqRel);
    std::thread::Builder::new().name("router".into()).spawn(worker).ok();
}

/// The unit tests of the destinations, the store places and the POST.
#[cfg(test)]
mod tests {
    use crate::store::saved_destination;

    /// Checks that a router.json from before 2026-12-12 keeps its routes in the correct places.
    #[test]
    fn an_older_router_json_keeps_its_places() {
        use super::*;
        let old = OUTPUTS + INSERT_CHANNELS_BEFORE + INSERT_SUBGROUPS;
        let entry = json!({"inputs": []});
        assert_eq!(saved_destination(0, old, &entry), Some(1), "OUT 1");
        assert_eq!(saved_destination(OUTPUTS + 23, old, &entry), Some(OUTPUTS + 24), "INS CH 24");
        assert_eq!(saved_destination(OUTPUTS + 24, old, &entry), Some(OUTPUTS + INSERT_CHANNELS + 1), "INS SG 1 past the new channels");
        assert_eq!(saved_destination(old - 1, old, &entry), Some(FIRST_RETURNS_END), "INS SG 8");
        assert_eq!(saved_destination(5, DESTINATIONS, &json!({"kind": "ins_sg", "n": 8})), Some(FIRST_RETURNS_END), "by kind");
        assert_eq!(saved_destination(5, DESTINATIONS, &json!({"kind": "ins_post", "n": 128})), Some(DESTINATIONS), "by kind");
        assert_eq!(saved_destination(5, DESTINATIONS, &json!({"kind": "ins_ch", "n": 30})), Some(OUTPUTS + 30));
        assert_eq!(saved_destination(OUTPUTS + 24, DESTINATIONS, &entry), Some(OUTPUTS + 25), "a new file by place");
        // A router.json of the 48-channel console (68 entries, each with {kind, n}): insert SG 1 past channel 128, channel 48 kept.
        assert_eq!(saved_destination(OUTPUTS + 48, 68, &json!({"kind": "ins_sg", "n": 1})), Some(OUTPUTS + INSERT_CHANNELS + 1), "INS SG 1 of a 48-wide file");
        assert_eq!(saved_destination(OUTPUTS + 47, 68, &json!({"kind": "ins_ch", "n": 48})), Some(OUTPUTS + 48), "INS CH 48 of a 48-wide file");
    }

    use super::*;

    /// Checks the flow IDs, the inputs that the router can take and the default labels.
    #[test]
    fn the_flows() {
        assert_eq!(output_flow_id(1), "wbs-router-out-1");
        assert_eq!(output_flow_id(OUTPUTS), "wbs-router-out-12");
        assert!(!usable("wbs-router-out-3") && !usable("") && usable("wbs-flow-ref-tone"));
        // The insert returns come after the twelve outputs.
        assert_eq!(output_flow_id(13), "wbs-router-ins-ch-1");
        assert_eq!(output_flow_id(OUTPUTS + INSERT_CHANNELS), "wbs-router-ins-ch-128");
        assert_eq!(output_flow_id(OUTPUTS + 48), "wbs-router-ins-ch-48");
        assert_eq!(output_flow_id(OUTPUTS + 24), "wbs-router-ins-ch-24");
        assert_eq!(output_flow_id(OUTPUTS + INSERT_CHANNELS + 1), "wbs-router-ins-sg-1");
        assert_eq!(output_flow_id(FIRST_RETURNS_END), "wbs-router-ins-sg-8");
        assert_eq!(output_flow_id(149), "wbs-router-ins-preeq-ch-1");
        assert_eq!(output_flow_id(277), "wbs-router-ins-post-ch-1");
        assert_eq!(output_flow_id(DESTINATIONS), "wbs-router-ins-post-ch-128");
        assert_eq!(DESTINATIONS, 404);
        assert_eq!((label_of(149, &Output::default()), label_of(404, &Output::default())), ("PRE EQ INS CH 1".into(), "POST INS CH 128".into()));
        assert!(!is_return(12) && is_return(13) && !usable("wbs-router-ins-ch-1"), "a return never feeds the router");
        assert_eq!(label_of(14, &Output::default()), "INS CH 2");
        assert_eq!(label_of(148, &Output::default()), "INS SG 8");
    }

    /// Checks that a POST can name an insert return by `ins_ch` or `ins_sg`.
    #[test]
    fn insert_returns_by_name() {
        let mut fields = Map::new();
        fields.insert("ins_ch".into(), json!(3));
        fields.insert("inputs".into(), json!(["wbs-rack-m404"]));
        post(&fields).unwrap();
        assert_eq!(lock(router()).outputs[OUTPUTS + 2].inputs, ["wbs-rack-m404"]);
        let state = status();
        assert_eq!(state["outputs"][OUTPUTS + 2]["flow"], "wbs-router-ins-ch-3");
        assert_eq!(state["outputs"][OUTPUTS + 2]["kind"], "ins_ch");
        let mut fields = Map::new();
        fields.insert("ins_sg".into(), json!(8));
        fields.insert("flow".into(), json!("wbs-faders-gins-8"));
        post(&fields).unwrap();
        assert_eq!(lock(router()).outputs[FIRST_RETURNS_END - 1].inputs, ["wbs-faders-gins-8"]);
        fields.insert("ins_sg".into(), json!(9));
        assert!(post(&fields).is_err());
        for (kind, flow) in [("ins_pre_eq", "wbs-router-ins-preeq-ch-4"), ("ins_post", "wbs-router-ins-post-ch-4")] {
            let body = json!({kind: 4, "inputs": ["wbs-rack-m404"]});
            post(body.as_object().unwrap()).unwrap();
            let state = status();
            let routed = state["outputs"].as_array().unwrap().iter().find(|output| output["kind"] == kind && output["n"] == 4).unwrap().clone();
            assert_eq!((routed["flow"].as_str(), routed["inputs"][0].as_str()), (Some(flow), Some("wbs-rack-m404")));
        }
    }

    /// Checks that a destination takes no list without end, and that a refused request changes nothing.
    #[test]
    fn a_destination_has_a_limit_of_inputs() {
        let flows: Vec<String> = (0..MOST_INPUTS + 1).map(|number| format!("wbs-test-{number}")).collect();
        let send = |body: Value| post(body.as_object().unwrap());
        assert!(send(json!({"out": 9, "inputs": flows})).is_err());
        send(json!({"out": 9, "inputs": flows[1..]})).unwrap();
        assert!(send(json!({"out": 9, "flow": flows[0], "gain_decibels": -3})).is_err());
        let kept = { let state = lock(router()); (state.outputs[8].inputs.len(), state.outputs[8].gain_decibels) };
        assert_eq!(kept, (MOST_INPUTS, 0.0));
        assert!(send(json!({"out": 9, "flow": flows[1]})).is_ok(), "one that is there");
        send(json!({"out": 9, "inputs": []})).unwrap();
    }

    /// Checks that a gain is set, shown and held to its range (XTM#247: the SA141's programme gain).
    #[test]
    fn a_destination_takes_a_gain() {
        let mut fields = Map::new();
        fields.insert("out".into(), json!(10));
        fields.insert("gain_decibels".into(), json!(-6));
        assert_eq!(post(&fields).unwrap()["outputs"][9]["gain_decibels"], -6.0);
        fields.insert("gain_decibels".into(), json!(21));
        assert!(post(&fields).is_err());
        fields.insert("gain_decibels".into(), json!("loud"));
        assert!(post(&fields).is_err());
        assert_eq!(lock(router()).outputs[9].gain_decibels, -6.0, "a refused request changes nothing");
    }

    /// Checks one crosspoint on and off, and that a router output cannot feed the router.
    #[test]
    fn crosspoints() {
        let mut fields = Map::new();
        fields.insert("out".into(), json!(2));
        fields.insert("flow".into(), json!("wbs-flow-ref-tone"));
        post(&fields).unwrap();
        assert_eq!(lock(router()).outputs[1].inputs, ["wbs-flow-ref-tone"]);
        fields.insert("on".into(), json!(false));
        post(&fields).unwrap();
        assert!(lock(router()).outputs[1].inputs.is_empty());
        fields.remove("flow");
        fields.insert("inputs".into(), json!(["wbs-router-out-1"]));
        assert!(post(&fields).is_err(), "no feedback");
        fields.insert("out".into(), json!(11));
        assert!(post(&fields).is_err());
    }
}
