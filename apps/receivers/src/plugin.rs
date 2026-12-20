// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the receivers to the Tap host: /api/testpoint, /api/receiver, /api/ams81, the
//! receivers service and the signal path.
//!
//! Why a separate file: the host contract (routes, services, devices) is one job, apart from the receivers.
//! lib.rs re-exports `plug`, and the host calls it at the start. The MXL engine serves the rings and the audio
//! of the receivers with its own flows.

use serde_json::{json, Map, Value};
use wbs_common::PcmChunk;
use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, services, Plugin, RouteResult};
use wbs_pyshim as py;

use crate::{ams81, SLOTS, TEST_POINT};

/// The plugin and the receivers service. Why: the host calls the `Plugin` and `services::Receivers` traits.
struct Receivers;

impl Plugin for Receivers {
    wbs_plugin::endpoints!();
    /// Gives "receivers". Why: the host and GET /api/plugins name the plugin.
    fn name(&self) -> &'static str {
        "receivers"
    }
    /// Gives each slot as a device. Why: GET /api/plugins.
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        crate::devices()
    }

    /// Serves GET /api/testpoint, /api/receiver and /api/ams81. Why: the XTM faces read the state.
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/testpoint" => Some(Ok(json_reply(&crate::status()))),
            "/api/receiver" => Some(Ok(json_reply(&crate::receivers_status()))),
            "/api/ams81" => Some(Ok(json_reply(&crate::ams81_status()))),
            _ => None,
        }
    }

    /// Serves POST /api/testpoint, /api/receiver and /api/ams81. Why: the XTM faces start, stop and set the slots.
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/testpoint" => Some((|| {
                // {kind: hw|pw|mxl|aoip, ref, label} connects the test point. {stop: true} disconnects it.
                let data = loads_obj(body)?;
                let payload = if data.get("stop").map(py::truthy).unwrap_or(false) {
                    crate::stop_point();
                    crate::status()
                } else {
                    let s = |k: &str| data.get(k).map(py::str_of).unwrap_or_default();
                    json!({"active": true, "point": crate::set_point(&s("kind"), &s("ref"), &s("label"))})
                };
                Ok(json_reply(&payload))
            })()),
            "/api/receiver" => Some((|| {
                // {slot: network|moip|rx1..rx16, kind: aoip (default), ref, label} starts that receiver.
                // {slot, stop: true} stops it. The reply is the status of each receiver.
                let data = loads_obj(body)?;
                let s = |k: &str| data.get(k).map(py::str_of).unwrap_or_default();
                let slot = receiver_slot(&s("slot"))?;
                if data.get("stop").map(py::truthy).unwrap_or(false) {
                    crate::stop_in(slot);
                } else {
                    let kind = if s("kind").is_empty() { "aoip".to_string() } else { s("kind") };
                    crate::around_rx(&kind, &s("ref"))?;
                    crate::set_in(slot, &kind, &s("ref"), &s("label"));
                }
                Ok(json_reply(&crate::receivers_status()))
            })()),
            "/api/ams81" => Some(loads_obj(body).and_then(|d| ams81_post(&d)).map(|v| json_reply(&v))),
            _ => None,
        }
    }
}

/// Gives the error for a slot name that the routes refuse: "slot must be network, moip or rx1-rx16, not 'x'".
///
/// Why: the range comes from `SLOTS` (the first and the last rx name), so a new rack needs no change of the text.
fn slot_error(name: &str) -> String {
    let mut rx = SLOTS.iter().map(|s| s.name).filter(|n| n.starts_with("rx"));
    let first = rx.next().unwrap_or("rx1");
    let last = rx.next_back().unwrap_or(first);
    format!("slot must be network, moip or {first}-{last}, not '{name}'")
}

/// Gives the index of the receiver slot `name`. The test point is not a receiver.
///
/// Why: POST /api/receiver starts and stops only receivers.
fn receiver_slot(name: &str) -> Result<usize, String> {
    match crate::slot_named(name) {
        Some(i) if i != TEST_POINT => Ok(i),
        _ => Err(slot_error(name)),
    }
}

/// Gives the index of the slot `name` that has an AMS-81 fold-down. The test point has none.
///
/// Why: POST /api/ams81 sets only the fold-downs of the receivers.
fn fold_slot(name: &str) -> Result<usize, String> {
    match crate::slot_named(name) {
        Some(i) if !SLOTS[i].fold_flow_id.is_empty() => Ok(i),
        _ => Err(slot_error(name)),
    }
}

/// Serves POST /api/ams81. Saves ams81.json after each change. The reply is the fold-down of each receiver.
///
/// - {slot, select: "1/2".."7/8" | "A".."D" | "LoRo"} selects what the fold-down plays.
/// - {slot, preset, side: L|R, ch: 1-8, db: number | null} sets one gain (null = off): in the live mix of the
///   selected preset, or in the own mix of a pair.
/// - {slot, store: "A".."D"} stores what plays into a preset (the held preset key) and selects it. The preset
///   keeps `stream` (the receiver's ref).
///
/// Why: the keys and faders of the AMS-81 face. The function is apart from `post` so that the tests can call it.
fn ams81_post(data: &Map<String, Value>) -> Result<Value, String> {
    let s = |k: &str| data.get(k).map(py::str_of).unwrap_or_default();
    let slot = fold_slot(&s("slot"))?;
    {
        let mut all = ams81::settings();
        if data.contains_key("store") {
            let stream = data.get("stream").and_then(Value::as_str).filter(|v| !v.is_empty()).map(String::from);
            all[slot].store(&s("store"), stream)?;
        } else if data.contains_key("select") {
            let sel = ams81::Ams81::parse_select(&s("select"))
                .ok_or_else(|| format!("select must be 1/2, 3/4, 5/6, 7/8, A-D or LoRo, not '{}'", s("select")))?;
            all[slot].select(sel);
        } else if data.contains_key("preset") {
            let ch = data.get("ch").and_then(Value::as_f64).filter(|c| c.fract() == 0.0 && *c >= 1.0);
            let ch = ch.ok_or("ch must be 1 to 8")? as usize - 1;
            let db = match data.get("db") {
                None | Some(Value::Null) => None,
                Some(v) => Some(v.as_f64().filter(|d| d.is_finite()).ok_or("db must be a number or null")?),
            };
            all[slot].set_gain(&s("preset"), &s("side"), ch, db)?;
        } else {
            return Err("give select, or preset + side + ch + db".into());
        }
        ams81::save(&all);
    }
    Ok(crate::ams81_status())
}

/// The receivers service. Why: the MXL engine and the shutdown use the receivers without a dependency on this crate.
impl services::Receivers for Receivers {
    /// Stops the test point. Why: the service contract.
    fn stop_point(&self) -> bool {
        crate::stop_point()
    }
    /// Stops each receiver. Why: the service contract.
    fn stop_receivers(&self) -> bool {
        crate::stop_receivers()
    }
    /// Gives the ring of the test point, and the rings and fold rings of the receivers. Why: the MXL engine lists them.
    fn rings(&self, bins: usize) -> (Option<Value>, Vec<Value>) {
        let rx = (1..SLOTS.len()).filter_map(|slot| crate::ring_snapshot_in(slot, bins));
        let folds = (1..SLOTS.len()).filter_map(|slot| crate::fold_snapshot_in(slot, bins));
        let others = rx.chain(folds).collect();
        (crate::ring_snapshot(bins), others)
    }
    /// Gives the status of the test point. Why: the service contract.
    fn test_point_status(&self) -> Value {
        crate::status()
    }
    /// Gives the status of the receivers. Why: the service contract.
    fn receivers_status(&self) -> Value {
        crate::receivers_status()
    }
    /// Gives the new audio of a receiver's flow or fold flow. None = not a flow of this crate. Why: the /pcm route.
    fn pcm(&self, flow_id: &str, since: i64, max_frames: usize) -> Option<Option<PcmChunk>> {
        crate::slot_of_flow(flow_id)
            .map(|slot| crate::pcm_since_in(slot, since, max_frames))
            .or_else(|| crate::slot_of_fold(flow_id).map(|slot| crate::fold_pcm_since_in(slot, since, max_frames)))
    }
    /// Gives the multicast group of a receiver's flow or fold flow. Why: the MXL engine shows it.
    fn source_group(&self, flow_id: &str) -> Option<String> {
        crate::slot_of_flow(flow_id).or_else(|| crate::slot_of_fold(flow_id)).and_then(crate::source_group_in)
    }
    /// Starts receiver `slot` on the stream `reference` (kind aoip), or stops it. Why: the NMOS IS-05 node connects
    /// a receiver as POST /api/receiver does.
    fn connect(&self, slot: &str, reference: Option<&str>, label: &str) -> Result<(), String> {
        let i = receiver_slot(slot)?;
        match reference {
            Some(r) => {
                crate::set_in(i, "aoip", r, label);
            }
            None => {
                crate::stop_in(i);
            }
        }
        Ok(())
    }
}

/// Registers the plugin, the signal path and the receivers service with the host.
///
/// Why: the host calls this at the start, so that the test point and the receivers serve their routes.
pub fn plug() {
    wbs_plugin::register(&Receivers);
    wbs_plugin::path::provide(hop);
    wbs_plugin::shape::declare(&APP);
    services::provide_receivers(Box::new(Receivers));
}

/// The receivers, as they declare themselves (plugin/src/shape.rs): the test point, NETWORK RX, MOIP RX and the
/// sixteen S482 audio monitors (RX 1 … 16), each with its AMS-81 fold-down.
///
/// Why: each application that makes MXL flows declares its name, model and domain (the SDP contract).
static APP: wbs_plugin::shape::App = wbs_plugin::shape::App {
    name: "RECEIVERS",
    model: "S482",
    domain: wbs_plugin::shape::Domain::Inputs,
    flows: &[crate::FLOW_ID, "wbs-network-rx", "wbs-network-ams81", "wbs-moip-rx", "wbs-moip-ams81", "wbs-rx"],
};

#[cfg(test)]
mod shape_tests {
    /// Every slot's flow and fold-down is the receivers'.
    #[test]
    fn the_receivers_declare_themselves() {
        wbs_plugin::shape::declare(&super::APP);
        for s in crate::SLOTS.iter() {
            for f in [s.flow_id, s.fold_flow_id].into_iter().filter(|f| !f.is_empty()) {
                let a = wbs_plugin::shape::app_of(f).unwrap_or_else(|| panic!("{f}"));
                assert_eq!((a.name, a.domain), ("RECEIVERS", wbs_plugin::shape::Domain::Inputs), "{f}");
            }
        }
    }
}

/// Gives the signal path of a receiver's flow or of its AMS-81 fold-down: what it receives, then the fold.
///
/// Why: the XTM shows where the audio of each flow comes from (`wbs_plugin::path`).
fn hop(flow: &str) -> Option<wbs_plugin::path::Hop> {
    use wbs_plugin::path::Hop;
    let (slot, fold) = match (crate::slot_of_flow(flow), crate::slot_of_fold(flow)) {
        (Some(s), _) => (s, false),
        (_, Some(s)) => (s, true),
        _ => return None,
    };
    let s = &crate::SLOTS[slot];
    if fold {
        let sel = crate::ams81::settings()[slot].select_name();
        let what = match sel.as_str() {
            "Lo/Ro" => "Lo/Ro: the received 5.1 passed as it is (readers fold it to stereo at their edge)".to_string(),
            p if p.contains('/') => format!("INPUTS {p}: that pair's own mix (level and pan per channel) onto L / R"),
            p => format!("PRESET {p}: the stored L / R mix of every channel"),
        };
        return Some(Hop::new().flow(s.flow_id).step(format!("{} AMS-81 fold-down, {what}", s.title)));
    }
    let st = crate::status_in(slot);
    let p = &st["point"];
    if p.is_null() {
        return Some(Hop::new().step(format!("{}: nothing received", s.title)));
    }
    let label = p["label"].as_str().filter(|l| !l.is_empty()).or_else(|| p["ref"].as_str()).unwrap_or("");
    let fmt = format!("{} ch {} Hz", p["channel_count"], p["sample_rate"]);
    let origin = match p["kind"].as_str().unwrap_or("") {
        "aoip" | "gst" => {
            let g = crate::source_group_in(slot).map(|g| format!(" at {g}")).unwrap_or_default();
            format!("AES67 / RTP stream \"{label}\"{g} ({fmt})")
        }
        "hw" => format!("sound card input {label} ({fmt})"),
        "pw" => format!("PipeWire source {label} ({fmt})"),
        "mxl" => return Some(Hop::new().flow(p["ref"].as_str().unwrap_or("")).step(format!("{} receives it", s.title))),
        k => format!("{k} {label} ({fmt})"),
    };
    Some(Hop::new().origin(origin).step(format!("{} receiver: jitter buffer into its MXL ring", s.title)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Posts `body` to `ams81_post`. Why: a short form for the tests.
    fn post(body: Value) -> Result<Value, String> {
        ams81_post(body.as_object().unwrap())
    }

    /// The IS-05 connect of the service takes only rx and the router receivers; a stop of an idle slot is fine.
    #[test]
    fn connect_takes_only_receivers() {
        use services::Receivers as _;
        assert!(Receivers.connect("rx17", None, "").unwrap_err().contains("rx1-rx16"));
        assert!(Receivers.connect("testpoint", None, "").is_err());
        assert_eq!(Receivers.connect("rx16", None, ""), Ok(()));
    }

    #[test]
    fn devices_list_every_slot() {
        let d = Receivers.devices();
        let ids: Vec<&str> = d.iter().map(|d| d.id.as_str()).collect();
        let mut want = vec!["testpoint".to_string(), "network".into(), "moip".into()];
        want.extend((1..=16).map(|n| format!("rx{n}")));
        assert_eq!(ids, want);
        let rx3 = &d[5];
        assert_eq!((rx3.label.as_str(), rx3.kind.as_str(), rx3.on), ("RX 3", "receiver", false));
        assert!(rx3.writes.is_empty() && rx3.reads.is_empty());
        assert_eq!(rx3.extra["flow_id"], "wbs-rx3");
        assert_eq!(rx3.endpoints[0], "/api/receiver#rx3");
    }

    /// The slot errors give the whole rx range (rx1-rx16), and rx16 is a slot of both routes.
    #[test]
    fn slot_errors_give_the_whole_range() {
        let e = Receivers.post("/api/receiver", r#"{"slot": "rx17"}"#).unwrap().err().unwrap();
        assert_eq!(e, "slot must be network, moip or rx1-rx16, not 'rx17'");
        assert_eq!(post(json!({"slot": "rx17", "select": "A"})).unwrap_err(), e);
        assert!(receiver_slot("testpoint").unwrap_err().contains("rx1-rx16"));
        assert_eq!(receiver_slot("rx16"), Ok(SLOTS.len() - 1));
        assert_eq!(fold_slot("rx16"), Ok(SLOTS.len() - 1));
        assert_eq!(fold_slot("rx9"), Ok(11));
    }

    /// Tests only rejected requests. An accepted request saves ams81.json beside the live log.
    #[test]
    fn ams81_post_rejects() {
        assert!(post(json!({"slot": "testpoint", "select": "A"})).unwrap_err().starts_with("slot must"));
        assert!(post(json!({"slot": "network", "select": "2/3"})).unwrap_err().starts_with("select must"));
        assert!(post(json!({"slot": "moip", "preset": "A", "side": "L", "ch": 0, "db": 0})).unwrap_err().starts_with("ch must"));
        assert!(post(json!({"slot": "moip", "preset": "A", "side": "L", "ch": 9, "db": 0})).unwrap_err().starts_with("channel must"));
        assert!(post(json!({"slot": "moip", "preset": "E", "side": "L", "ch": 1, "db": 0})).unwrap_err().starts_with("preset must"));
        assert!(post(json!({"slot": "moip", "preset": "A", "side": "X", "ch": 1, "db": 0})).unwrap_err().starts_with("side must"));
        assert!(post(json!({"slot": "moip", "preset": "A", "side": "L", "ch": 1, "db": "loud"})).unwrap_err().starts_with("db must"));
        assert!(post(json!({"slot": "moip"})).unwrap_err().starts_with("give"));
    }

    /// The SDP contract (host/tests/sdp_paths.rs): a receiver's path follows the source put on it and taken off it,
    /// and its AMS-81 fold-down's path follows the selection.
    #[test]
    fn the_path_follows_what_is_added_and_taken() {
        use wbs_plugin::path::Input;
        let slot = crate::slot_named("rx13").unwrap();
        let (flow, fold) = (SLOTS[slot].flow_id, SLOTS[slot].fold_flow_id);
        let words = |h: &wbs_plugin::path::Hop| format!("{:?} {:?}", h.inputs, h.steps);
        assert_eq!(hop("wbs-not-a-receiver"), None);
        let empty = hop(flow).unwrap();
        assert!(empty.inputs.is_empty() && words(&empty).contains("nothing received"), "{}", words(&empty));
        // an MXL flow added (a point that is not started: the real table, no thread)
        crate::lock(crate::active())[slot] = Some(crate::TestPoint::new(slot, "mxl", "wbs-test-src", ""));
        let on = hop(flow).unwrap();
        assert_eq!(on.inputs, vec![Input::Flow("wbs-test-src".into())], "{}", words(&on));
        // … swapped for a sound card input
        crate::lock(crate::active())[slot] = Some(crate::TestPoint::new(slot, "hw", "hw:9,0", "CARD 9"));
        let hw = hop(flow).unwrap();
        assert!(matches!(&hw.inputs[..], [Input::Origin(o)] if o.contains("sound card input CARD 9")), "{}", words(&hw));
        // … and taken
        assert!(crate::stop_in(slot));
        assert_eq!(hop(flow).unwrap(), empty, "taken: nothing received again");
        // the fold-down follows its selection (in memory, not saved)
        ams81::settings()[slot].select(ams81::Select::Pair(1));
        let pair = hop(fold).unwrap();
        assert!(pair.inputs == vec![Input::Flow(flow.into())] && words(&pair).contains("INPUTS 3/4"), "{}", words(&pair));
        ams81::settings()[slot].select(ams81::Select::LoRo);
        let loro = hop(fold).unwrap();
        assert!(words(&loro).contains("Lo/Ro") && loro != pair, "{}", words(&loro));
    }
}
