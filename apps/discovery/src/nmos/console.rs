// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The console on NMOS: a second device, "Console". Each MXL flow of the Tap is a sender, and each ROUTER destination
//! is a receiver.
//!
//! Why: the user asked for it (user, 2026-12-10: "each module is a receiver and each is a transmitter").
//! Why a separate file: the console view is one job, apart from the wrapped streams' resources (nmos.rs).
//!
//! Each MXL flow is a sender with the transport urn:x-nmos:transport:mxl, and so also a source and a flow. Each ROUTER
//! destination (OUT 1 … 12, the insert returns) is a receiver. A route in the console is the receiver's
//! subscription: sender_id is the first input routed to it (the other inputs of the sum are in the tag
//! urn:x-wbs:sums). The subscription is active while an input is routed. A changed route posts that receiver again:
//! its version is the time when its JSON last changed. nmos.rs calls `console` for `answer` and the registrar.
//!
//! Each sender, flow and source carries the flow's path (tag urn:x-wbs:path, the words of the SDP's a=x-wbs-path): a
//! changed path (a strip on or off a bus) is a changed JSON, so a new version, posted again to the registry.

use super::{base, iface_cached, node_id, uuid, version};
use serde_json::{json, Value};
use std::collections::hash_map::DefaultHasher;
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};
use wbs_plugin::services;

/// The NMOS transport of an MXL flow. Why: the console's senders and receivers use MXL (shared memory), not RTP.
pub(super) const MXL_TRANSPORT: &str = "urn:x-nmos:transport:mxl";

/// One MXL flow of the console (a sender). Why: `console` collects them from the MXL service and the router.
pub(crate) struct ConsoleFlow {
    id: String,
    label: String,
    channels: usize,
    /// How the flow is made, source first (the same words as the SDP's a=x-wbs-path, wbs_plugin::path::chain).
    path: Vec<String>,
    /// The application that makes it and its domain's shape (wbs_plugin::shape), as other machines see it.
    app: Option<wbs_plugin::shape::AppTag>,
}

impl ConsoleFlow {
    /// Gives the IS-04 tags of the flow: its MXL id and its path (urn:x-wbs:path, one step a value, as in its SDP).
    ///
    /// Why: the SDP contract (host/tests/sdp_paths.rs; user, 2026-12-19: "a mix and a sub and a sub group should
    /// update the sdp and the signalling as things are added and taken from the busses"). The version of each resource
    /// is the time its JSON last changed (`stamped`), so a strip added to or taken from a bus changes the path, the
    /// sender's version moves, and the registrar posts it again: NMOS signals the change as SAP does for AES67.
    fn tags(&self) -> Value {
        let mut t = json!({"urn:x-wbs:mxl-flow": [self.id]});
        if !self.path.is_empty() {
            t["urn:x-wbs:path"] = json!(self.path);
        }
        // the app, its domain and the domain's shape (shape.rs): the top level, as in the SDP
        if let Some(a) = &self.app {
            t["urn:x-wbs:app"] = json!([format!("{} {}", a.model, a.name)]);
            t["urn:x-wbs:domain"] = json!([a.domain]);
            t["urn:x-wbs:shape"] = json!([a.svg]);
        }
        t
    }
}

/// One router destination (a receiver) and the flows routed to it. Why: each destination is one receiver.
pub(crate) struct ConsoleDest {
    flow: String,
    label: String,
    inputs: Vec<String>,
}

/// The console as NMOS sees it: its flows and the router's destinations, read from their services.
///
/// Why: the node's resources and the registrar read the console from this one value.
pub(crate) struct Console {
    pub(super) flows: Vec<ConsoleFlow>,
    pub(super) dests: Vec<ConsoleDest>,
}

/// Gives the console now: each MXL flow, and each router destination with the flows routed to it.
///
/// Why: NMOS must show the console as it is at this time.
pub(crate) fn console() -> Console {
    let mx = services::mxl();
    let mut flows: Vec<ConsoleFlow> = Vec::new();
    /// Adds a flow once (the label is the id when it has no label). Why: a flow can be in many places.
    fn add(flows: &mut Vec<ConsoleFlow>, id: &str, label: &str, channels: usize) {
        if !id.is_empty() && !flows.iter().any(|f| f.id == id) {
            flows.push(ConsoleFlow { id: id.into(), label: if label.is_empty() { id.into() } else { label.into() }, channels: channels.max(1), path: wbs_plugin::path::chain(id), app: wbs_plugin::path::hop(id).and_then(|h| h.app) });
        }
    }
    let known = |id: &str| mx.flow_info(id).map(|i| (i.label, i.channel_count)).unwrap_or_default();
    for id in mx.flow_ids() {
        let (l, n) = known(&id);
        add(&mut flows, &id, &l, n);
    }
    let mut dests = Vec::new();
    let st = services::router().status();
    for o in st["outputs"].as_array().into_iter().flatten() {
        let flow = o["flow"].as_str().unwrap_or("").to_string();
        let label = o["label"].as_str().unwrap_or(&flow).to_string();
        let inputs: Vec<String> = o["inputs"].as_array().into_iter().flatten().filter_map(|v| v.as_str().map(str::to_string)).collect();
        // An output is a transmitter of its own. An insert return is a flow only while an input is routed to it.
        if o["kind"].as_str().unwrap_or("out") == "out" || !inputs.is_empty() {
            add(&mut flows, &flow, &label, o["channels"].as_u64().unwrap_or(2) as usize);
        }
        for i in &inputs {
            let (l, n) = known(i);
            add(&mut flows, i, &l, if n == 0 { 2 } else { n });
        }
        if !flow.is_empty() {
            dests.push(ConsoleDest { flow, label, inputs });
        }
    }
    Console { flows, dests }
}

/// Gives the console as it was at most 1 s ago. Why: a controller asks the node for its devices, sources, flows, senders
/// and receivers one after the other, and each answer built the whole console (Ward-Beck-Audio-Tap#38).
pub(crate) fn console_recent() -> Arc<Console> {
    static C: Mutex<Option<(Instant, Arc<Console>)>> = Mutex::new(None);
    let mut c = C.lock().unwrap_or_else(|e| e.into_inner());
    match c.as_ref() {
        Some((t, v)) if t.elapsed() < Duration::from_secs(1) => v.clone(),
        _ => {
            let v = Arc::new(console());
            *c = Some((Instant::now(), v.clone()));
            v
        }
    }
}

/// Sets the resource's version: the time when its JSON last changed.
///
/// Why: a changed route then posts only its receiver again, not the whole console.
pub(super) fn stamped(mut d: Value) -> Value {
    static SEEN: OnceLock<Mutex<HashMap<String, (u64, String)>>> = OnceLock::new();
    let mut h = DefaultHasher::new();
    d.to_string().hash(&mut h);
    let h = h.finish();
    let id = d["id"].as_str().unwrap_or("").to_string();
    let mut m = SEEN.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner());
    let e = m.entry(id).or_insert_with(|| (h, version(wbs_common::now_f64())));
    if e.0 != h {
        *e = (h, version(wbs_common::now_f64()));
    }
    d["version"] = json!(e.1);
    d
}

/// Gives the stable id of a console resource from its kind and its flow. Why: the ids must stay after a restart.
fn console_id(what: &str, flow: &str) -> String {
    uuid(&format!("wbs-console-{what}:{}:{flow}", crate::host_name()))
}

impl Console {
    /// Tells if the console has no flow and no destination. Why: an empty console gives no device.
    pub(super) fn is_empty(&self) -> bool {
        self.flows.is_empty() && self.dests.is_empty()
    }

    /// Gives the id of the "Console" device. Why: each console resource points at it.
    fn device_id() -> String {
        uuid(&format!("wbs-tap-console:{}", crate::host_name()))
    }

    /// Gives the "Console" device with its senders and receivers. Why: IS-04 needs a device for each sender.
    pub(super) fn device(&self) -> Value {
        stamped(json!({
            "id": Self::device_id(), "label": "Console", "description": "The console: every flow a sender, every router destination a receiver",
            "tags": {}, "type": "urn:x-nmos:device:generic", "node_id": node_id(),
            "senders": self.flows.iter().map(|f| console_id("sender", &f.id)).collect::<Vec<_>>(),
            "receivers": self.dests.iter().map(|d| console_id("receiver", &d.flow)).collect::<Vec<_>>(),
            "controls": [{"type": "urn:x-nmos:control:sr-ctrl/v1.1", "href": format!("{}/x-nmos/connection/v1.1/", base()), "authorization": false}],
        }))
    }

    /// Gives the source of an MXL flow. Why: IS-04 needs a source for each flow.
    pub(super) fn source(&self, f: &ConsoleFlow) -> Value {
        stamped(json!({
            "id": console_id("source", &f.id), "label": f.label, "description": format!("MXL flow {}", f.id),
            "tags": f.tags(), "caps": {}, "device_id": Self::device_id(), "parents": [], "clock_name": "clk0",
            "format": "urn:x-nmos:format:audio", "channels": (1..=f.channels).map(|c| json!({"label": format!("CH {c}")})).collect::<Vec<_>>(),
        }))
    }

    /// Gives the flow of an MXL flow (L24, 48 kHz). Why: IS-04 needs a flow for each sender.
    pub(super) fn flow(&self, f: &ConsoleFlow) -> Value {
        stamped(json!({
            "id": console_id("flow", &f.id), "label": f.label, "description": format!("MXL flow {}", f.id),
            "tags": f.tags(), "source_id": console_id("source", &f.id), "device_id": Self::device_id(), "parents": [],
            "format": "urn:x-nmos:format:audio", "media_type": "audio/L24", "sample_rate": {"numerator": 48000}, "bit_depth": 24,
        }))
    }

    /// Gives the sender of an MXL flow (transport MXL, no manifest). Why: a controller sees each flow as a sender.
    pub(super) fn sender(&self, f: &ConsoleFlow) -> Value {
        stamped(json!({
            "id": console_id("sender", &f.id), "label": f.label, "description": format!("MXL flow {}", f.id),
            "tags": f.tags(), "flow_id": console_id("flow", &f.id), "transport": MXL_TRANSPORT,
            "device_id": Self::device_id(), "manifest_href": null,
            "interface_bindings": iface_cached().map(|(n, _)| vec![n]).unwrap_or_default(), "subscription": {"receiver_id": null, "active": true},
        }))
    }

    /// Gives the receiver of a router destination, with its subscription.
    ///
    /// Why: a controller sees each route of the console as a subscription.
    pub(super) fn receiver(&self, d: &ConsoleDest) -> Value {
        stamped(json!({
            "id": console_id("receiver", &d.flow), "label": d.label, "description": format!("router destination {}", d.flow),
            "tags": {"urn:x-wbs:mxl-flow": [d.flow], "urn:x-wbs:sums": d.inputs},
            "format": "urn:x-nmos:format:audio", "caps": {"media_types": ["audio/L24"]}, "device_id": Self::device_id(), "transport": MXL_TRANSPORT,
            "interface_bindings": iface_cached().map(|(n, _)| vec![n]).unwrap_or_default(),
            "subscription": {"sender_id": d.inputs.first().map(|i| console_id("sender", i)), "active": !d.inputs.is_empty()},
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bus's sender as a strip is added to and taken from the bus.
    fn bus(path: &[&str]) -> Value {
        let app = Some(wbs_plugin::shape::AppTag { name: "FADERS".into(), model: "M470F".into(), domain: "CONSOLE".into(), svg: wbs_plugin::shape::Domain::Console.svg() });
        let f = ConsoleFlow { id: "wbs-test-sub-5".into(), label: "SUB 5".into(), channels: 2, path: path.iter().map(|s| s.to_string()).collect(), app };
        Console { flows: vec![], dests: vec![] }.sender(&f)
    }

    #[test]
    fn a_bus_sender_signals_each_change_of_its_path() {
        let empty = bus(&["SUB 5: summing"]);
        std::thread::sleep(Duration::from_millis(5));
        let added = bus(&["CH 3: mic pre", "SUB 5: summing CH 3"]);
        assert_eq!(added["tags"]["urn:x-wbs:path"][1], "SUB 5: summing CH 3");
        assert_eq!(added["tags"]["urn:x-wbs:domain"][0], "CONSOLE");
        assert!(added["tags"]["urn:x-wbs:shape"][0].as_str().unwrap().starts_with("<svg"));
        assert_ne!(empty["version"], added["version"], "a strip on the bus is a new version");
        std::thread::sleep(Duration::from_millis(5));
        let same = bus(&["CH 3: mic pre", "SUB 5: summing CH 3"]);
        assert_eq!(added["version"], same["version"], "no change, no new version");
        std::thread::sleep(Duration::from_millis(5));
        let taken = bus(&["SUB 5: summing"]);
        assert_ne!(added["version"], taken["version"], "the strip taken off is a new version");
        assert_eq!(taken["tags"]["urn:x-wbs:path"], json!(["SUB 5: summing"]));
    }
}
