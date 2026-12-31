// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The plugin that connects the receivers to the Tap host: /api/testpoint, /api/receiver, /api/ams81, the
//! receivers service and the signal path.
//!
//! Why a separate file: the host contract (routes, services, devices) is one job, apart from the receivers.
//! lib.rs re-exports `plug`, and the host calls it at the start. The MXL (Media eXchange Layer) engine serves the rings and the audio
//! of the receivers with its own flows.

use serde_json::{json, Map, Value};
use wbs_common::PcmChunk;
use wbs_plugin::reply::loads_object;
use wbs_plugin::{json_reply, services, Plugin, RouteResult};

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

    /// Starts, after a short wait, the receivers that were on. Why: the host start.
    fn start(&self) {
        crate::remembered::start_restore_thread();
    }

    /// Serves GET /api/testpoint, /api/receiver and /api/ams81. Why: the XTM (Ward-Beck XTM console) faces read the state.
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
                // `{kind: hw|pw|mxl|aoip, ref, label}` connects the test point. `{stop: true}` disconnects it.
                let data = loads_object(body)?;
                let payload = if data.get("stop").map(wbs_values::is_switched_on).unwrap_or(false) {
                    crate::stop_point();
                    crate::status()
                } else {
                    let text_of = |key: &str| data.get(key).map(wbs_values::text_of).unwrap_or_default();
                    json!({"active": true, "point": crate::set_point(&text_of("kind"), &text_of("ref"), &text_of("label"))})
                };
                Ok(json_reply(&payload))
            })()),
            "/api/receiver" => Some(loads_object(body).and_then(|fields| receivers_post(&fields)).map(|answer| json_reply(&answer))),
            "/api/ams81" => Some(loads_object(body).and_then(|fields| ams81_post(&fields)).map(|answer| json_reply(&answer))),
            _ => None,
        }
    }
}

/// Serves POST /api/receiver. The reply is the status of each receiver.
///
/// `{slot: network|moip|rx1..rx16, kind: aoip (default), ref, label}` starts that receiver. `{slot, stop: true}` stops it.
///
/// Why: the XTM faces start and stop the receivers. The function is apart from `post` so that the tests can call it.
pub(crate) fn receivers_post(data: &Map<String, Value>) -> Result<Value, String> {
    let text_of = |key: &str| data.get(key).map(wbs_values::text_of).unwrap_or_default();
    let slot = receiver_slot(&text_of("slot"))?;
    if data.get("stop").map(wbs_values::is_switched_on).unwrap_or(false) {
        crate::disconnect_in(slot);
    } else {
        let kind = if text_of("kind").is_empty() { "aoip".to_string() } else { text_of("kind") };
        crate::around_receivers(&kind, &text_of("ref"))?;
        crate::connect_in(slot, &kind, &text_of("ref"), &text_of("label"));
    }
    Ok(crate::receivers_status())
}

/// Gives the error for a slot name that the routes refuse: "slot must be network, moip or rx1-rx16, not 'x'".
///
/// Why: the range comes from `SLOTS` (the first and the last receive name), so a new rack needs no change of the text.
fn slot_error(name: &str) -> String {
    let mut receiver_names = SLOTS.iter().map(|slot| slot.name).filter(|name| name.starts_with("rx"));
    let first = receiver_names.next().unwrap_or("rx1");
    let last = receiver_names.next_back().unwrap_or(first);
    format!("slot must be network, moip or {first}-{last}, not '{name}'")
}

/// Gives the index of the receiver slot `name`. The test point is not a receiver.
///
/// Why: POST /api/receiver starts and stops only receivers.
fn receiver_slot(name: &str) -> Result<usize, String> {
    match crate::slot_named(name) {
        Some(index) if index != TEST_POINT => Ok(index),
        _ => Err(slot_error(name)),
    }
}

/// Gives the index of the slot `name` that has an AMS-81 fold-down. The test point has none.
///
/// Why: POST /api/ams81 sets only the fold-downs of the receivers.
fn fold_slot(name: &str) -> Result<usize, String> {
    match crate::slot_named(name) {
        Some(index) if !SLOTS[index].fold_flow_id.is_empty() => Ok(index),
        _ => Err(slot_error(name)),
    }
}

/// Serves POST /api/ams81. Saves ams81.json after each change. The reply is the fold-down of each receiver.
///
/// - `{slot, select: "1/2".."7/8" | "A".."D" | "LoRo"}` selects what the fold-down plays.
/// - `{slot, preset, side: L|R, ch: 1-8, db: number | null}` sets one gain (null = off): in the live mix of the
///   selected preset, or in the own mix of a pair.
/// - `{slot, store: "A".."D"}` stores what plays into a preset (the held preset key) and selects it. The preset
///   keeps `stream` (the receiver's reference).
///
/// Why: the keys and faders of the AMS-81 face. The function is apart from `post` so that the tests can call it.
fn ams81_post(data: &Map<String, Value>) -> Result<Value, String> {
    let text_of = |key: &str| data.get(key).map(wbs_values::text_of).unwrap_or_default();
    let slot = fold_slot(&text_of("slot"))?;
    {
        let mut all = ams81::settings();
        if data.contains_key("store") {
            let stream = data.get("stream").and_then(Value::as_str).filter(|text| !text.is_empty()).map(String::from);
            all[slot].store(&text_of("store"), stream)?;
        } else if data.contains_key("select") {
            let choice = ams81::Ams81::parse_select(&text_of("select"))
                .ok_or_else(|| format!("select must be 1/2, 3/4, 5/6, 7/8, A-D or LoRo, not '{}'", text_of("select")))?;
            all[slot].select(choice);
        } else if data.contains_key("preset") {
            let channel_number = data.get("ch").and_then(Value::as_f64).filter(|number| number.fract() == 0.0 && *number >= 1.0);
            let channel = channel_number.ok_or("ch must be 1 to 8")? as usize - 1;
            let decibels = match data.get("db") {
                None | Some(Value::Null) => None,
                Some(value) => Some(value.as_f64().filter(|number| number.is_finite()).ok_or("db must be a number or null")?),
            };
            all[slot].set_gain(&text_of("preset"), &text_of("side"), channel, decibels)?;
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
        let receivers = (1..SLOTS.len()).filter_map(|slot| crate::ring_snapshot_in(slot, bins));
        let folds = (1..SLOTS.len()).filter_map(|slot| crate::fold_snapshot_in(slot, bins));
        let others = receivers.chain(folds).collect();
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
    fn pcm(&self, flow_id: &str, since: i64, maximum_frames: usize) -> Option<Option<PcmChunk>> {
        crate::slot_of_flow(flow_id)
            .map(|slot| crate::pcm_since_in(slot, since, maximum_frames))
            .or_else(|| crate::slot_of_fold(flow_id).map(|slot| crate::fold_pcm_since_in(slot, since, maximum_frames)))
    }
    /// Gives the multicast group of a receiver's flow or fold flow. Why: the MXL engine shows it.
    fn source_group(&self, flow_id: &str) -> Option<String> {
        crate::slot_of_flow(flow_id).or_else(|| crate::slot_of_fold(flow_id)).and_then(crate::source_group_in)
    }
    /// Starts receiver `slot` on the stream `reference` (kind aoip), or stops it. Why: the NMOS (Networked Media Open Specifications) IS-05 node connects
    /// a receiver as POST /api/receiver does.
    fn connect(&self, slot: &str, reference: Option<&str>, label: &str) -> Result<(), String> {
        let index = receiver_slot(slot)?;
        match reference {
            Some(reference_text) => {
                crate::connect_in(index, "aoip", reference_text, label);
            }
            None => {
                crate::disconnect_in(index);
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

/// The receivers, as they declare themselves (plugin/src/shape.rs): the test point, NETWORK receive, MOIP (Media over Internet Protocol) receive and the
/// sixteen S482 audio monitors (receive 1 … 16), each with its AMS-81 fold-down.
///
/// Why: each application that makes MXL flows declares its name, model and domain (the SDP (Session Description Protocol) contract).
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
        for slot in crate::SLOTS.iter() {
            for flow in [slot.flow_id, slot.fold_flow_id].into_iter().filter(|candidate| !candidate.is_empty()) {
                let app = wbs_plugin::shape::app_of(flow).unwrap_or_else(|| panic!("{flow}"));
                assert_eq!((app.name, app.domain), ("RECEIVERS", wbs_plugin::shape::Domain::Inputs), "{flow}");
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
        (Some(index), _) => (index, false),
        (_, Some(index)) => (index, true),
        _ => return None,
    };
    let slot_entry = &crate::SLOTS[slot];
    if fold {
        let choice = crate::ams81::settings()[slot].select_name();
        let what = match choice.as_str() {
            "Lo/Ro" => "Lo/Ro: the received 5.1 passed as it is (readers fold it to stereo at their edge)".to_string(),
            pair if pair.contains('/') => format!("INPUTS {pair}: that pair's own mix (level and pan per channel) onto L / R"),
            preset => format!("PRESET {preset}: the stored L / R mix of every channel"),
        };
        return Some(Hop::new().flow(slot_entry.flow_id).step(format!("{} AMS-81 fold-down, {what}", slot_entry.title)));
    }
    let status = crate::status_in(slot);
    let point = &status["point"];
    if point.is_null() {
        return Some(Hop::new().step(format!("{}: nothing received", slot_entry.title)));
    }
    let label = point["label"].as_str().filter(|text| !text.is_empty()).or_else(|| point["ref"].as_str()).unwrap_or("");
    let format = format!("{} ch {} Hz", point["channel_count"], point["sample_rate"]);
    let origin = match point["kind"].as_str().unwrap_or("") {
        "aoip" | "gst" => {
            let group = crate::source_group_in(slot).map(|group_text| format!(" at {group_text}")).unwrap_or_default();
            format!("AES67 / RTP stream \"{label}\"{group} ({format})")
        }
        "hw" => format!("sound card input {label} ({format})"),
        "pw" => format!("PipeWire source {label} ({format})"),
        "mxl" => return Some(Hop::new().flow(point["ref"].as_str().unwrap_or("")).step(format!("{} receives it", slot_entry.title))),
        kind => format!("{kind} {label} ({format})"),
    };
    Some(Hop::new().origin(origin).step(format!("{} receiver: jitter buffer into its MXL ring", slot_entry.title)))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Posts `body` to `ams81_post`. Why: a short form for the tests.
    fn post(body: Value) -> Result<Value, String> {
        ams81_post(body.as_object().unwrap())
    }

    /// The IS-05 connect of the service takes only receive and the router receivers; a stop of an idle slot is fine.
    #[test]
    fn connect_takes_only_receivers() {
        use services::Receivers as _;
        assert!(Receivers.connect("rx17", None, "").unwrap_err().contains("rx1-rx16"));
        assert!(Receivers.connect("testpoint", None, "").is_err());
        assert_eq!(Receivers.connect("rx16", None, ""), Ok(()));
    }

    #[test]
    fn devices_list_every_slot() {
        let device_list = Receivers.devices();
        let ids: Vec<&str> = device_list.iter().map(|device| device.id.as_str()).collect();
        let mut want = vec!["testpoint".to_string(), "network".into(), "moip".into()];
        want.extend((1..=16).map(|number| format!("rx{number}")));
        assert_eq!(ids, want);
        let receiver_3 = &device_list[5];
        assert_eq!((receiver_3.label.as_str(), receiver_3.kind.as_str(), receiver_3.on), ("RX 3", "receiver", false));
        assert!(receiver_3.writes.is_empty() && receiver_3.reads.is_empty());
        assert_eq!(receiver_3.extra["flow_id"], "wbs-rx3");
        assert_eq!(receiver_3.endpoints[0], "/api/receiver#rx3");
    }

    /// The slot errors give the whole receive range (rx1-rx16), and rx16 is a slot of both routes.
    #[test]
    fn slot_errors_give_the_whole_range() {
        let error = Receivers.post("/api/receiver", r#"{"slot": "rx17"}"#).unwrap().err().unwrap();
        assert_eq!(error, "slot must be network, moip or rx1-rx16, not 'rx17'");
        assert_eq!(post(json!({"slot": "rx17", "select": "A"})).unwrap_err(), error);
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
        // the running points are one table for the whole process, and the remembered test uses rx13 too
        let _serial_guard = wbs_common::profile::serial();
        let slot = crate::slot_named("rx13").unwrap();
        let (flow, fold) = (SLOTS[slot].flow_id, SLOTS[slot].fold_flow_id);
        let words = |hop: &wbs_plugin::path::Hop| format!("{:?} {:?}", hop.inputs, hop.steps);
        assert_eq!(hop("wbs-not-a-receiver"), None);
        let empty = hop(flow).unwrap();
        assert!(empty.inputs.is_empty() && words(&empty).contains("nothing received"), "{}", words(&empty));
        // an MXL flow added (a point that is not started: the real table, no thread)
        crate::lock(crate::active())[slot] = Some(crate::TestPoint::new(slot, "mxl", "wbs-test-src", ""));
        let on = hop(flow).unwrap();
        assert_eq!(on.inputs, vec![Input::Flow("wbs-test-src".into())], "{}", words(&on));
        // … swapped for a sound card input
        crate::lock(crate::active())[slot] = Some(crate::TestPoint::new(slot, "hw", "hw:9,0", "CARD 9"));
        let sound_card = hop(flow).unwrap();
        assert!(matches!(&sound_card.inputs[..], [Input::Origin(origin)] if origin.contains("sound card input CARD 9")), "{}", words(&sound_card));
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
