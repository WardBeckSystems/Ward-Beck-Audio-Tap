// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The network receivers on NMOS (Networked Media Open Specifications) (Tap #12): a third device, "Receivers". Each receiver rx1-rx16 of the receivers
//! service is an IS-04 receiver (rtp.mcast, audio/L24). An IS-05 controller (the AMWA (Advanced Media Workflow Association) nmos-js, the NVIDIA controller
//! UI (User Interface)) connects it with a PATCH of its `staged` endpoint.
//!
//! Why: the user's lab commissions the Tap from an NMOS controller (docs/INSTALL-PROFILES.md item 13). The console's
//! receivers (nmos/console.rs) are MXL (Media eXchange Layer) router destinations, which a controller cannot connect to an RTP (Real-time Transport Protocol) stream.
//! Why a separate file: the writable receivers are one job, apart from the read-only resources (nmos.rs).
//!
//! The rules:
//! - Only `activate_immediate` connects. A PATCH with no activation only stages. A scheduled activation gives 501.
//! - The stream is the SDP (Session Description Protocol) of `transport_file` (as POST /api/receiver with that SDP), else "multicast_ip:port" from
//!   `transport_params`. `master_enable: false` stops the receiver.
//! - The server (nmos.rs) takes a PATCH only in the `full` and `lab` profiles, and logs each PATCH with the peer.
//! - `active` gives what was applied. When the receiver was changed on the XTM (Ward-Beck XTM console) after that, `active` gives the
//!   receiver as it is, with no sender.
//! - The receiver's version changes with its subscription (`stamped`), so the registrar posts it again.

use super::console::stamped;
use super::{base, interface_and_mac_cached, node_id, uuid, version};
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::sync::{Mutex, MutexGuard, OnceLock};
use wbs_plugin::services::Receivers;
use wbs_plugin::Reply;

/// The NMOS transport of the receivers. Why: they take RTP multicast (AES67, ST 2110-30).
pub(super) const RTP: &str = "urn:x-nmos:transport:rtp.mcast";

/// One receiver as NMOS sees it: its slot name (rx1 …), its state and the stream that it takes now.
///
/// Why: the resources and the IS-05 answers are made from it.
pub(crate) struct ReceiverSlot {
    pub(super) name: String,
    pub(super) active: bool,
    pub(super) reference: String,
}

/// The receivers now, in slot order (rx1 … rx16). Why: `answer` and the registrar read them in one value.
pub(crate) struct ReceiverDevice {
    pub(super) slots: Vec<ReceiverSlot>,
}

/// Gives the receivers rx1-rx16 of the receivers service now (none when the service is not in the build).
///
/// Why: NMOS must show the receivers as they are at this time.
pub(crate) fn receivers(receivers_service: &dyn Receivers) -> ReceiverDevice {
    let st = receivers_service.receivers_status();
    let mut slots: Vec<ReceiverSlot> = st
        .as_object()
        .into_iter()
        .flatten()
        .filter(|(key, _)| key.starts_with("rx"))
        .map(|(key, value)| ReceiverSlot {
            name: key.clone(),
            active: value["active"].as_bool().unwrap_or(false),
            reference: value["point"]["ref"].as_str().unwrap_or("").to_string(),
        })
        .collect();
    slots.sort_by_key(|slot| slot.number().parse::<u32>().unwrap_or(u32::MAX));
    ReceiverDevice { slots }
}

impl ReceiverSlot {
    /// Gives the number of the slot ("rx12" → "12"). Why: the label and the sort by slot number.
    fn number(&self) -> &str {
        self.name.get(2..).unwrap_or("")
    }
}

/// The staged and active IS-05 parameters of one receiver. Why: the PATCH writes them, the GETs read them.
#[derive(Clone)]
struct Connection {
    staged: Value,
    active: Value,
}

/// Locks the IS-05 parameters of each receiver (by slot name). Why: the server's thread and the tests share them.
fn connections() -> MutexGuard<'static, HashMap<String, Connection>> {
    static CONNECTIONS: OnceLock<Mutex<HashMap<String, Connection>>> = OnceLock::new();
    CONNECTIONS.get_or_init(Default::default).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Gives the IS-05 parameters of a receiver that nothing has set: no sender, off, no transport file.
///
/// Why: the first GET of a receiver and the base of a PATCH.
fn blank() -> Value {
    json!({
        "sender_id": null, "master_enable": false,
        "activation": {"mode": null, "requested_time": null, "activation_time": null},
        "transport_file": {"data": null, "type": null},
        "transport_params": [{"source_ip": null, "multicast_ip": null, "interface_ip": "auto", "destination_port": "auto", "rtp_enabled": true}],
    })
}

/// Gives the stable id of a receiver from its slot name. Why: the ids must stay after a restart.
pub(super) fn receiver_id(slot: &str) -> String {
    uuid(&format!("wbs-rx-receiver:{}:{slot}", crate::host_name()))
}

/// Gives the id of the "Receivers" device. Why: each receiver points at it.
fn device_id() -> String {
    uuid(&format!("wbs-tap-receivers:{}", crate::host_name()))
}

/// Gives the active parameters of a receiver: what was applied while the receiver still takes that stream, else the
/// receiver as it is (with no sender).
///
/// Why: a change on the XTM after the PATCH must not leave a false subscription on NMOS.
fn active_of(slot: &ReceiverSlot) -> Value {
    if let Some(connection) = connections().get(&slot.name) {
        if connection.active["urn:x-wbs:reference"].as_str() == Some(slot.reference.as_str()) && connection.active["master_enable"] == json!(slot.active) {
            let mut active = connection.active.clone();
            if let Some(object) = active.as_object_mut() {
                object.remove("urn:x-wbs:reference");
            }
            return active;
        }
    }
    let mut active = blank();
    active["master_enable"] = json!(slot.active);
    if slot.reference.starts_with("v=") {
        active["transport_file"] = json!({"data": slot.reference, "type": "application/sdp"});
    }
    active
}

impl ReceiverDevice {
    /// Tells if the build has no receivers. Why: no receivers gives no device.
    pub(super) fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    /// Gives the receiver with the id `id`. Why: the IS-05 paths name a receiver by its id.
    fn find(&self, id: &str) -> Option<&ReceiverSlot> {
        self.slots.iter().find(|slot| receiver_id(&slot.name) == id)
    }

    /// Gives the "Receivers" device with its receivers. Why: IS-04 needs a device for each receiver.
    pub(super) fn device(&self) -> Value {
        stamped(json!({
            "id": device_id(), "label": "Receivers", "description": "The network receivers RX 1-16: connect them from an IS-05 controller",
            "tags": {}, "type": "urn:x-nmos:device:generic", "node_id": node_id(), "senders": [],
            "receivers": self.slots.iter().map(|slot| receiver_id(&slot.name)).collect::<Vec<_>>(),
            "controls": [{"type": "urn:x-nmos:control:sr-ctrl/v1.1", "href": format!("{}/x-nmos/connection/v1.1/", base()), "authorization": false}],
        }))
    }

    /// Gives the IS-04 receiver of a slot, with its subscription from the active parameters.
    ///
    /// Why: a controller lists it and draws its connection.
    pub(super) fn receiver(&self, slot: &ReceiverSlot) -> Value {
        let active = active_of(slot);
        stamped(json!({
            "id": receiver_id(&slot.name), "label": format!("RX {}", slot.number()), "description": format!("network receiver {}", slot.name),
            "tags": {"urn:x-wbs:slot": [slot.name]}, "format": "urn:x-nmos:format:audio",
            "caps": {"media_types": ["audio/L24", "audio/L16"]}, "device_id": device_id(), "transport": RTP,
            "interface_bindings": interface_and_mac_cached().map(|(name, _)| vec![name]).unwrap_or_default(),
            "subscription": {"sender_id": active["sender_id"], "active": active["master_enable"]},
        }))
    }

    /// Gives the IS-05 GET answer of a receiver of this device: its paths, constraints, staged or active. None: not
    /// a receiver of this device (or an unknown path).
    ///
    /// Why: nmos.rs `answer` asks this device first.
    pub(super) fn answer(&self, id: &str, what: &str) -> Option<Value> {
        let slot = self.find(id)?;
        let blank_parameters = json!({});
        Some(match what {
            "" => json!(["constraints/", "staged/", "active/", "transporttype/"]),
            "transporttype" => json!(RTP),
            "constraints" => json!([{"source_ip": blank_parameters, "multicast_ip": blank_parameters, "interface_ip": blank_parameters, "destination_port": blank_parameters, "rtp_enabled": blank_parameters}]),
            "staged" => connections().get(&slot.name).map(|connection| connection.staged.clone()).unwrap_or_else(blank),
            "active" => active_of(slot),
            _ => return None,
        })
    }
}

/// Merges a PATCH body into staged parameters: each given key replaces, and each leg of `transport_params` merges.
///
/// Why: IS-05 PATCH sends only what changes.
fn merge(staged: &mut Value, body: &Map<String, Value>) -> Result<(), String> {
    for (key, value) in body {
        match key.as_str() {
            "sender_id" | "master_enable" => staged[key] = value.clone(),
            "activation" | "transport_file" => {
                let object = value.as_object().ok_or_else(|| format!("{key} must be an object"))?;
                for (inner_key, inner_value) in object {
                    staged[key][inner_key] = inner_value.clone();
                }
            }
            "transport_params" => {
                let legs = value.as_array().ok_or("transport_params must be an array")?;
                for (index, leg) in legs.iter().enumerate() {
                    let object = leg.as_object().ok_or("each transport_params leg must be an object")?;
                    let Some(have) = staged["transport_params"].get_mut(index) else { return Err("one leg only".into()) };
                    for (inner_key, inner_value) in object {
                        have[inner_key] = inner_value.clone();
                    }
                }
            }
            _ => return Err(format!("unknown key {key}")),
        }
    }
    Ok(())
}

/// Gives the stream to connect from staged parameters: the SDP, else "multicast_ip:destination_port".
///
/// Why: the receivers service takes either (apps/receivers rtp.rs `manual_stream`).
fn stream_of(staged: &Value) -> Option<String> {
    if let Some(sdp) = staged["transport_file"]["data"].as_str().filter(|data| data.trim_start().starts_with("v=")) {
        return Some(sdp.to_string());
    }
    let leg = &staged["transport_params"][0];
    let ip = leg["multicast_ip"].as_str()?;
    let port = leg["destination_port"].as_u64()?;
    Some(format!("{ip}:{port}"))
}

/// Connects (or stops, with no `stream`) the receiver `slot`, as the command POST /api/receiver that does the same.
///
/// Why: the service is no POST, so the command journal would not hear what an IS-05 controller changes.
fn connect(receivers_service: &dyn Receivers, slot: &str, stream: Option<&str>, label: &str) -> Result<(), String> {
    let command = match stream {
        Some(reference) => json!({"slot": slot, "kind": "aoip", "ref": reference, "label": label}),
        None => json!({"slot": slot, "stop": true}),
    };
    let act = || Some(receivers_service.connect(slot, stream, label).map(|()| Reply::Empty(200)));
    wbs_plugin::command::run("/api/receiver", &command.to_string(), act).unwrap_or(Ok(Reply::Empty(200))).map(|_| ())
}

/// Serves PATCH `/x-nmos/connection/v1.1/single/receivers/{id}/staged`: stages the body, and with
/// `activate_immediate` connects (or stops) the receiver through `receivers_service`. Gives the staged answer, or (status, error).
///
/// Why: an IS-05 controller connects a receiver with it. The service is a parameter, so that a test gives a mock.
pub(super) fn patch(device_receivers: &ReceiverDevice, path: &str, body: &str, receivers_service: &dyn Receivers) -> Result<Value, (u16, String)> {
    let path_only = path.split('?').next().unwrap_or("").trim_end_matches('/');
    let rest = path_only.strip_prefix("/x-nmos/connection/v1.1/single/receivers/").ok_or((405, "only a receiver's staged takes a PATCH".to_string()))?;
    let (id, what) = rest.split_once('/').ok_or((405, "only staged takes a PATCH".to_string()))?;
    if what != "staged" {
        return Err((405, "only staged takes a PATCH".into()));
    }
    let slot = device_receivers.find(id).ok_or((404, "no such receiver (only RX 1-16 can be connected)".to_string()))?;
    let request: Value = serde_json::from_str(body).map_err(|error| (400, format!("bad JSON: {error}")))?;
    let body = request.as_object().ok_or((400, "the body must be an object".to_string()))?;
    let mut staged = connections().get(&slot.name).map(|connection| connection.staged.clone()).unwrap_or_else(blank);
    merge(&mut staged, body).map_err(|error| (400, error))?;
    match staged["activation"]["mode"].as_str() {
        None => {
            connections().entry(slot.name.clone()).or_insert_with(|| Connection { staged: blank(), active: blank() }).staged = staged.clone();
            return Ok(staged);
        }
        Some("activate_immediate") => {}
        Some("activate_scheduled_absolute" | "activate_scheduled_relative") => return Err((501, "only activate_immediate".into())),
        Some(mode) => return Err((400, format!("unknown activation mode {mode}"))),
    }
    let on = staged["master_enable"].as_bool().unwrap_or(false);
    let stream = if on { Some(stream_of(&staged).ok_or((400, "no SDP in transport_file and no multicast_ip + destination_port".to_string()))?) } else { None };
    let label = stream.as_deref().and_then(|sdp_text| crate::sdp::field(sdp_text, "s")).map(|name| format!("NMOS {}", name.trim())).unwrap_or_else(|| "NMOS".into());
    connect(receivers_service, &slot.name, stream.as_deref(), &label).map_err(|error| (500, error))?;
    staged["activation"]["activation_time"] = json!(version(wbs_common::now_seconds()));
    let mut active = staged.clone();
    // The reference that the receiver takes now, to see a later change on the XTM ("ip:port" has no transport file).
    active["urn:x-wbs:reference"] = json!(stream.clone().unwrap_or_default());
    if stream.as_deref().is_some_and(|sdp_text| sdp_text.starts_with("v=")) {
        active["transport_file"]["type"] = json!("application/sdp");
    }
    // After an immediate activation, staged keeps its parameters but no activation.
    let mut kept = staged.clone();
    kept["activation"] = blank()["activation"].clone();
    connections().insert(slot.name.clone(), Connection { staged: kept, active });
    Ok(staged)
}

/// Tells if the profile lets the network change the receivers (PATCH): `full` and `lab` only.
///
/// Why: a writable IS-05 is a control path from the network (user's decision: only in full and lab, with the log).
pub(super) fn writable(profile: wbs_common::profile::Profile) -> bool {
    matches!(profile, wbs_common::profile::Profile::Full | wbs_common::profile::Profile::Lab)
}
