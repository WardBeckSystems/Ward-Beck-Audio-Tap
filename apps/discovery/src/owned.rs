// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The streams that other plugins own (DISTRIBUTION's DA outputs): Discovery announces them as wrapped streams.
//!
//! Why a separate file: the owned streams are one job, the service that other plugins call (plugin.rs:
//! `services::Discovery`). announcer.rs calls `sync_owned` each 1 s.

use crate::announcer::started;
use crate::sap::send_sap;
use crate::wrap::{reconcile, remove_wrapped, set_announce, set_nmos, unique_name};
use crate::{event, nmos, sdp, state, State, Wild, Wrapped, SAP_WAIT};
use serde_json::{json, Value};
use wbs_common::now_seconds;

/// A wrapped stream that another plugin wants announced: its id ("DA.2/3"), the name that it wants, and the SDP (Session Description Protocol) with
/// that name.
///
/// Why: DISTRIBUTION gives its DA outputs in this form. Discovery keeps the last list of each owner.
#[derive(Clone, Debug, PartialEq)]
pub struct Owned {
    pub owner: String,
    pub id: String,
    pub name: String,
    /// The stream that it is a copy of (a wild key, "mine:<flow>"). `source_name` is that stream's name (for the log; the JSON (JavaScript Object Notation) key `src`).
    pub from: String,
    pub source_name: String,
    pub sdp: String,
    pub sap: bool,
    pub ravenna: bool,
    pub nmos: bool,
}

impl Owned {
    /// Reads one output from the owner's JSON. Why: the service takes JSON; an output with no id or SDP is skipped.
    fn from_json(owner: &str, output: &Value) -> Option<Owned> {
        let text = |key: &str| output[key].as_str().unwrap_or_default().to_string();
        let flag = |key: &str| output[key].as_bool().unwrap_or(false);
        Some(Owned { owner: owner.to_string(), id: output["id"].as_str()?.to_string(), name: text("name"), from: text("from"), source_name: text("src"), sdp: output["sdp"].as_str()?.to_string(), sap: flag("sap"), ravenna: flag("ravenna"), nmos: flag("nmos") })
    }
}

/// Gives the streams heard with an SDP, sorted by name.
///
/// Why: a DA can take one of these streams as its source.
pub fn sources() -> Vec<Value> {
    let st = state();
    let mut streams: Vec<&Wild> = st.wild.iter().filter(|wild| wild.sdp.is_some()).collect();
    streams.sort_by(|first, second| first.name.to_lowercase().cmp(&second.name.to_lowercase()).then(first.protocol.cmp(second.protocol)));
    streams.into_iter().map(|wild| json!({"key": wild.key, "name": wild.name, "protocol": wild.protocol, "sdp": wild.sdp})).collect()
}

/// Sets the streams of `owner` to `outs`: new streams are made, changed ones are renamed or announced again, and
/// streams that are not in `outs` are withdrawn.
///
/// Why: DISTRIBUTION gives its whole list each time. Nothing goes on the wire before SAP_WAIT after the start.
pub fn put_owned(owner: &str, outputs: &[Value]) {
    let mut st = state();
    st.owned.retain(|owned| owned.owner != owner);
    let new: Vec<Owned> = outputs.iter().filter_map(|output| Owned::from_json(owner, output)).collect();
    st.owned.extend(new);
    let ready = started().is_some_and(|start_time| now_seconds() - start_time >= SAP_WAIT);
    sync_owned(&mut st, ready);
}

/// Gives the state on the wire of each stream of `owner`, by id.
///
/// Why: the DISTRIBUTION tab shows each DA output's state (SAP (Session Announcement Protocol), RAVENNA (RAVENNA audio-over-IP technology), NMOS (Networked Media Open Specifications), double, error).
pub fn owned_status(owner: &str) -> Value {
    let st = state();
    Value::Object(
        st.wrapped
            .iter()
            .filter(|wrapped_entry| wrapped_entry.distribution_owner.as_deref() == Some(owner))
            .map(|wrapped_entry| {
                (wrapped_entry.id.clone(), json!({
                    "name": wrapped_entry.name, "on_sap": wrapped_entry.sap_sent, "on_ravenna": wrapped_entry.mdns.is_some(), "on_nmos": wrapped_entry.nmos && nmos::live(),
                    "double": wrapped_entry.double, "error": wrapped_entry.error, "sdp": wrapped_entry.sdp,
                }))
            })
            .collect(),
    )
}

/// Makes the owned wrapped streams agree with what their owners asked. With `ready` (after the SAP wait of the
/// start), it also puts them on the wire.
///
/// Why: `put_owned` and the announcer call it. An owned stream is never a double of its own source (see `doubles`).
pub(crate) fn sync_owned(st: &mut State, ready: bool) {
    let gone: Vec<usize> = st
        .wrapped
        .iter()
        .enumerate()
        .filter(|(_, wrapped_entry)| wrapped_entry.distribution_owner.as_ref().is_some_and(|owned| !st.owned.iter().any(|owned_output| &owned_output.owner == owned && owned_output.id == wrapped_entry.id)))
        .map(|(index, _)| index)
        .rev()
        .collect();
    for index in gone {
        remove_wrapped(st, index);
    }
    let want = st.owned.clone();
    for owned in want {
        let name = unique_name(st, &owned.name, Some(&owned.id));
        let sdp_now = if name == owned.name { owned.sdp.clone() } else { sdp::rename(&owned.sdp, &name) };
        let index = match st.wrapped.iter().position(|wrapped_entry| wrapped_entry.id == owned.id) {
            Some(index) => index,
            None => {
                st.wrapped.push(Wrapped {
                    id: owned.id.clone(), name: name.clone(), from: owned.from.clone(), rtsp_source: None, sdp: sdp_now.clone(),
                    sap: false, ravenna: false, nmos: false, nmos_at: now_seconds(), auto: false, version: 0, mdns: None,
                    sap_sent: false, double: None, error: None, distribution_owner: Some(owned.owner.clone()),
                });
                event(st, format!("{}: {name} (the stream of {})", owned.id.replace('/', " OUT "), owned.source_name));
                st.wrapped.len() - 1
            }
        };
        if st.wrapped[index].name != name {
            // A new name is a new announcement. Withdraw the old announcement first.
            set_announce(st, index, Some(false), Some(false));
            st.wrapped[index].name = name.clone();
            st.wrapped[index].version = st.wrapped[index].version.wrapping_add(1);
            st.wrapped[index].nmos_at = now_seconds();
        }
        if st.wrapped[index].sdp != sdp_now {
            // The source changed. Send the SAP announcement again with a new version (RTSP (Real Time Streaming Protocol) gives the new SDP).
            if st.wrapped[index].sap_sent {
                let wrapped_entry = st.wrapped[index].clone();
                send_sap(&wrapped_entry, true);
                st.wrapped[index].sap_sent = false;
            }
            st.wrapped[index].sdp = sdp_now;
            st.wrapped[index].version = st.wrapped[index].version.wrapping_add(1);
            st.wrapped[index].nmos_at = now_seconds();
            st.wrapped[index].from = owned.from.clone();
        }
        st.wrapped[index].sap = owned.sap;
        st.wrapped[index].ravenna = owned.ravenna;
        if ready {
            reconcile(st, index);
            set_nmos(st, index, owned.nmos);
        }
    }
}
