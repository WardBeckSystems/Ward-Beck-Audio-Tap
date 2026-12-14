// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The outputs of the router: the ROUTER of the XTM, with its OUT 1 … OUT 12 columns.
//!
//! User request, 2026-12-06: "more outputs", "when this route is changed … it shall map as close to 0 latency … the in
//! to the out".
//!
//! Outputs:
//! - There are twelve MXL flows, wbs-router-out-1 … -12 (2026-12-08: RTR 11 and 12 for the second rack).
//! - Each output is its own AES67 transmitter (groups .191 … .202, apps/aes67).
//! - An output is the sum of the inputs routed to it, at unity gain. The inputs are any MXL flows with N channels.
//!   The output is as wide as its widest input; a narrower input goes on the first channels.
//!
//! Zero latency:
//! - Each ring is phase-locked to TAI, so the place of a sample in its ring is its time.
//! - The worker writes the samples of an output at the same sample index as its inputs (`wbs_mxl::write_planar_at`).
//!   Thus a sample leaves the router with the time stamp that it came in with, and the AES67 packets carry it.
//! - The worker looks each 1 ms, so the output has the input's samples within approx. 1 ms of wall time.
//! - A route change sounds from the next pass. No buffer is behind it.
//!
//! The INSERT RETURNS. The user, 2026-12-10: "if it's routed there to that input in the input section, this is the
//! way"; "each insert return is a destination in the INPUTS router, whatever you route there comes back in".
//! - There are 136 more destinations after the twelve outputs.
//! - Out 13 … 140 = INS CH 1 … 128 (wbs-router-ins-ch-<n>), the insert returns of the FADERS strips. 25 … 48 are there
//!   since 2026-12-12, 49 … 128 since 2026-12-13.
//! - Out 141 … 148 = INS SG 1 … 8 (wbs-router-ins-sg-<n>), the returns of the M473 sub-groups.
//! - The worker sums a return in the same way. But a return has a flow only while something is routed to it. With
//!   no route there is no flow, so the insert passes dry. A return is not a transmitter.
//!
//! API:
//! ```text
//! GET  /api/router   {outputs: [{out, flow, label, kind: "out"|"ins_ch"|"ins_sg", n, inputs: [flow], channels,
//!                    dbfs: [..], error}] ×148, tick_ms, latency_samples}
//! POST /api/router   {out: 1…148, inputs: [flow]}          the whole list
//!                    {out: 1…148, flow, on: bool}           one crosspoint
//!                    {out: 1…148, label}                    its name (the transmitter's)
//!                    {ins_ch: 1…128, …} / {ins_sg: 1…8, …}  an insert return by name, in place of `out`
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
//! - mix.rs: the sum of one block (`mix_block`), which tests/golden.rs checks against tests/golden/.
//! - store.rs: router.json.
//! - plugin.rs: the host plugin, /api/router and the signal-path step.
//!
//! Golden files: re-write them after a meant change of the sound with
//! `WBS_GOLDEN_BLESS=1 cargo test -p wbs-router --test golden`.

mod mix;
pub use mix::{mix_block, mix_into};
mod plugin;
pub use plugin::plug;

mod store;
mod worker;

use store::{restore, save};
use worker::worker;

use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use wbs_rackio::lock;

/// The number of outputs of the router. Why: the outputs come before the insert returns in each list.
pub const OUTS: usize = 12;
/// The sample rate of the router, in Hz. Why: the router reads and writes only 48 kHz flows.
const RATE: u32 = 48000;
/// The time between two passes of the worker, in milliseconds. Why: it sets the latency in wall time (approx. 1 ms).
pub const TICK_MS: u64 = 1;

/// The number of channel insert returns: one for each FADERS strip (128; 25 … 128 are the user's own, user 2026-12-12
/// and 2026-12-13: "Make the console 128 channels wide").
///
/// Why: each strip insert needs a return destination. A return is written only while something is routed to it, so
/// the unused returns cost nothing.
pub const INS_CH: usize = 128;
/// The value of INS_CH before 2026-12-12. Why: in a router.json of that time (no {kind, n}), the sub-group returns
/// come directly after CH 24. The files of the 48-channel console carry {kind, n}, so they keep their places.
const INS_CH_WAS: usize = 24;
/// The number of sub-group insert returns: one for each M473 sub-group. Why: each sub-group insert needs a return.
pub const INS_SG: usize = 8;
/// The number of destinations: the twelve outputs, then the insert returns. Why: the state has one entry for each.
pub const DESTS: usize = OUTS + INS_CH + INS_SG;

/// Gives the kind of destination `n` (from 1): ("out", n), ("ins_ch", strip) or ("ins_sg", group).
/// Why: the status, the devices, the labels and the store name a destination by its kind.
pub fn dest_kind(n: usize) -> (&'static str, usize) {
    if n <= OUTS {
        ("out", n)
    } else if n <= OUTS + INS_CH {
        ("ins_ch", n - OUTS)
    } else {
        ("ins_sg", n - OUTS - INS_CH)
    }
}
/// Tells if destination `n` is an insert return. Why: a return is written only while something is routed to it.
fn is_return(n: usize) -> bool {
    n > OUTS
}

/// Gives the flow ID of destination `n` (from 1). Why: the worker writes this flow; the devices give it.
pub fn out_id(n: usize) -> String {
    match dest_kind(n) {
        ("out", k) => format!("wbs-router-out-{k}"),
        ("ins_ch", k) => format!("wbs-router-ins-ch-{k}"),
        (_, k) => format!("wbs-router-ins-sg-{k}"),
    }
}

/// The route and the state of one destination: its inputs, label, width, levels and error.
/// Why: the POST writes the route; the worker writes the width, the levels and the error.
#[derive(Clone, Default)]
struct Out {
    inputs: Vec<String>,
    label: String,
    channels: usize,
    dbfs: Vec<f64>,
    error: String,
}

/// The route table: one `Out` for each destination. Why: one table for the whole Tap.
struct Router {
    outs: Vec<Out>,
}

/// Gives the route table. Why: the routes, the worker and the store share it.
fn router() -> &'static Mutex<Router> {
    static R: OnceLock<Mutex<Router>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(Router { outs: vec![Out::default(); DESTS] }))
}
/// The revision of the route table. Why: the worker copies the table only when this number changes.
static REV: AtomicU64 = AtomicU64::new(1);

/// Gives the label of destination `n`: the user's label, else a default ("ROUTER OUT 1", "INS CH 2").
/// Why: the status, the devices and the flow names show the label.
fn label_of(n: usize, o: &Out) -> String {
    if !o.label.is_empty() {
        return o.label.clone();
    }
    match dest_kind(n) {
        ("out", k) => format!("ROUTER OUT {k}"),
        ("ins_ch", k) => format!("INS CH {k}"),
        (_, k) => format!("INS SG {k}"),
    }
}

/// Gives GET /api/router: each destination with its route, width, levels and error.
/// Why: the XTM ROUTER and the router service read it.
pub fn status() -> Value {
    let r = lock(router());
    let outs: Vec<Value> = r
        .outs
        .iter()
        .enumerate()
        .map(|(i, o)| {
            let (kind, k) = dest_kind(i + 1);
            json!({"out": i + 1, "flow": out_id(i + 1), "label": label_of(i + 1, o), "kind": kind, "n": k, "inputs": o.inputs,
                   "channels": o.channels, "dbfs": o.dbfs, "error": o.error})
        })
        .collect();
    json!({"outputs": outs, "tick_ms": TICK_MS, "latency_samples": 0})
}

/// Gives the devices of the router: the twelve outputs (RTR 1 … 12, kind "router-output"), and each insert return
/// while something is routed to it (kind "insert-return").
///
/// Why: GET /api/plugins lists them. It reads under the lock of the router and does no I/O.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let r = lock(router());
    r.outs
        .iter()
        .enumerate()
        .filter(|(i, o)| !is_return(i + 1) || !o.inputs.is_empty())
        .map(|(i, o)| {
            let n = i + 1;
            let (kind, k) = dest_kind(n);
            let (id, dkind, ep) = match kind {
                "out" => (format!("rtr{k}"), "router-output", format!("/api/router#out={n}")),
                "ins_ch" => (format!("ins-ch-{k}"), "insert-return", format!("/api/router#ins_ch={k}")),
                _ => (format!("ins-sg-{k}"), "insert-return", format!("/api/router#ins_sg={k}")),
            };
            wbs_plugin::Device {
                id,
                label: label_of(n, o),
                kind: dkind.into(),
                on: !o.inputs.is_empty(),
                writes: vec![out_id(n)],
                reads: o.inputs.clone(),
                endpoints: vec![ep],
                extra: json!({"out": n, "channels": o.channels, "error": o.error}),
            }
        })
        .collect()
}

/// Tells if the router can take a flow as an input: any flow, but not its own outputs.
/// Why: a router output must not feed the router (no feedback).
fn usable(flow: &str) -> bool {
    !flow.is_empty() && !flow.starts_with("wbs-router-")
}

/// Applies POST /api/router: the whole input list, one crosspoint or a label, for an output or an insert return.
/// Gives the new status, or an error text.
///
/// Why: the XTM ROUTER and the insert keys set the routes with it.
pub fn post(d: &Map<String, Value>) -> Result<Value, String> {
    let n = if let Some(k) = d.get("ins_ch") {
        let k = k.as_u64().filter(|k| (1..=INS_CH as u64).contains(k)).ok_or(format!("ins_ch: 1 … {INS_CH}"))? as usize;
        OUTS + k
    } else if let Some(k) = d.get("ins_sg") {
        let k = k.as_u64().filter(|k| (1..=INS_SG as u64).contains(k)).ok_or(format!("ins_sg: 1 … {INS_SG}"))? as usize;
        OUTS + INS_CH + k
    } else {
        d.get("out").and_then(Value::as_u64).ok_or(format!("out: 1 … {DESTS}"))? as usize
    };
    if !(1..=DESTS).contains(&n) {
        return Err(format!("out: 1 … {DESTS}"));
    }
    {
        let mut r = lock(router());
        let o = &mut r.outs[n - 1];
        if let Some(list) = d.get("inputs") {
            let list = list.as_array().ok_or("inputs: a list of flow ids")?;
            let mut v: Vec<String> = Vec::new();
            for f in list {
                let f = f.as_str().ok_or("inputs: flow ids")?.to_string();
                if !usable(&f) {
                    return Err(format!("{f}: not an input (a router output cannot feed the router)"));
                }
                if !v.contains(&f) {
                    v.push(f);
                }
            }
            o.inputs = v;
        }
        if let Some(f) = d.get("flow").and_then(Value::as_str) {
            if !usable(f) {
                return Err(format!("{f}: not an input (a router output cannot feed the router)"));
            }
            let on = d.get("on").and_then(Value::as_bool).unwrap_or(true);
            o.inputs.retain(|x| x != f);
            if on {
                o.inputs.push(f.to_string());
            }
        }
        if let Some(l) = d.get("label").and_then(Value::as_str) {
            o.label = l.chars().filter(|c| !c.is_control()).take(64).collect::<String>().trim().to_string();
        }
    }
    REV.fetch_add(1, Ordering::AcqRel);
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
    REV.fetch_add(1, Ordering::AcqRel);
    std::thread::Builder::new().name("router".into()).spawn(worker).ok();
}

/// The unit tests of the destinations, the store places and the POST.
#[cfg(test)]
mod tests {
    use crate::store::saved_dest;

    /// Checks that a router.json from before 2026-12-12 keeps its routes in the correct places.
    #[test]
    fn an_older_router_json_keeps_its_places() {
        use super::*;
        let old = OUTS + INS_CH_WAS + INS_SG;
        let e = json!({"inputs": []});
        assert_eq!(saved_dest(0, old, &e), Some(1), "OUT 1");
        assert_eq!(saved_dest(OUTS + 23, old, &e), Some(OUTS + 24), "INS CH 24");
        assert_eq!(saved_dest(OUTS + 24, old, &e), Some(OUTS + INS_CH + 1), "INS SG 1 past the new channels");
        assert_eq!(saved_dest(old - 1, old, &e), Some(DESTS), "INS SG 8");
        assert_eq!(saved_dest(5, DESTS, &json!({"kind": "ins_sg", "n": 8})), Some(DESTS), "by kind");
        assert_eq!(saved_dest(5, DESTS, &json!({"kind": "ins_ch", "n": 30})), Some(OUTS + 30));
        assert_eq!(saved_dest(OUTS + 24, DESTS, &e), Some(OUTS + 25), "a new file by place");
        // A router.json of the 48-channel console (68 entries, each with {kind, n}): INS SG 1 past CH 128, CH 48 kept.
        assert_eq!(saved_dest(OUTS + 48, 68, &json!({"kind": "ins_sg", "n": 1})), Some(OUTS + INS_CH + 1), "INS SG 1 of a 48-wide file");
        assert_eq!(saved_dest(OUTS + 47, 68, &json!({"kind": "ins_ch", "n": 48})), Some(OUTS + 48), "INS CH 48 of a 48-wide file");
    }

    use super::*;

    /// Checks the flow IDs, the inputs that the router can take and the default labels.
    #[test]
    fn the_flows() {
        assert_eq!(out_id(1), "wbs-router-out-1");
        assert_eq!(out_id(OUTS), "wbs-router-out-12");
        assert!(!usable("wbs-router-out-3") && !usable("") && usable("wbs-flow-ref-tone"));
        // The insert returns come after the twelve outputs.
        assert_eq!(out_id(13), "wbs-router-ins-ch-1");
        assert_eq!(out_id(OUTS + INS_CH), "wbs-router-ins-ch-128");
        assert_eq!(out_id(OUTS + 48), "wbs-router-ins-ch-48");
        assert_eq!(out_id(OUTS + 24), "wbs-router-ins-ch-24");
        assert_eq!(out_id(OUTS + INS_CH + 1), "wbs-router-ins-sg-1");
        assert_eq!(out_id(DESTS), "wbs-router-ins-sg-8");
        assert_eq!(DESTS, 148);
        assert!(!is_return(12) && is_return(13) && !usable("wbs-router-ins-ch-1"), "a return never feeds the router");
        assert_eq!(label_of(14, &Out::default()), "INS CH 2");
        assert_eq!(label_of(148, &Out::default()), "INS SG 8");
    }

    /// Checks that a POST can name an insert return by `ins_ch` or `ins_sg`.
    #[test]
    fn insert_returns_by_name() {
        let mut d = Map::new();
        d.insert("ins_ch".into(), json!(3));
        d.insert("inputs".into(), json!(["wbs-rack-m404"]));
        post(&d).unwrap();
        assert_eq!(lock(router()).outs[OUTS + 2].inputs, ["wbs-rack-m404"]);
        let st = status();
        assert_eq!(st["outputs"][OUTS + 2]["flow"], "wbs-router-ins-ch-3");
        assert_eq!(st["outputs"][OUTS + 2]["kind"], "ins_ch");
        let mut d = Map::new();
        d.insert("ins_sg".into(), json!(8));
        d.insert("flow".into(), json!("wbs-faders-gins-8"));
        post(&d).unwrap();
        assert_eq!(lock(router()).outs[DESTS - 1].inputs, ["wbs-faders-gins-8"]);
        d.insert("ins_sg".into(), json!(9));
        assert!(post(&d).is_err());
    }

    /// Checks one crosspoint on and off, and that a router output cannot feed the router.
    #[test]
    fn crosspoints() {
        let mut d = Map::new();
        d.insert("out".into(), json!(2));
        d.insert("flow".into(), json!("wbs-flow-ref-tone"));
        post(&d).unwrap();
        assert_eq!(lock(router()).outs[1].inputs, ["wbs-flow-ref-tone"]);
        d.insert("on".into(), json!(false));
        post(&d).unwrap();
        assert!(lock(router()).outs[1].inputs.is_empty());
        d.remove("flow");
        d.insert("inputs".into(), json!(["wbs-router-out-1"]));
        assert!(post(&d).is_err(), "no feedback");
        d.insert("out".into(), json!(11));
        assert!(post(&d).is_err());
    }
}
