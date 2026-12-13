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
use wbs_common::now_f64;

/// A wrapped stream that another plugin wants announced: its id ("DA.2/3"), the name that it wants, and the SDP with
/// that name.
///
/// Why: DISTRIBUTION gives its DA outputs in this form. Discovery keeps the last list of each owner.
#[derive(Clone, Debug, PartialEq)]
pub struct Owned {
    pub owner: String,
    pub id: String,
    pub name: String,
    /// The stream that it is a copy of (a wild key, "mine:<flow>"). `src` is that stream's name (for the log).
    pub from: String,
    pub src: String,
    pub sdp: String,
    pub sap: bool,
    pub ravenna: bool,
    pub nmos: bool,
}

impl Owned {
    /// Reads one output from the owner's JSON. Why: the service takes JSON; an output with no id or SDP is skipped.
    fn from_json(owner: &str, v: &Value) -> Option<Owned> {
        let s = |k: &str| v[k].as_str().unwrap_or_default().to_string();
        let b = |k: &str| v[k].as_bool().unwrap_or(false);
        Some(Owned { owner: owner.to_string(), id: v["id"].as_str()?.to_string(), name: s("name"), from: s("from"), src: s("src"), sdp: v["sdp"].as_str()?.to_string(), sap: b("sap"), ravenna: b("ravenna"), nmos: b("nmos") })
    }
}

/// Gives the streams heard with an SDP, sorted by name.
///
/// Why: a DA can take one of these streams as its source.
pub fn sources() -> Vec<Value> {
    let st = state();
    let mut v: Vec<&Wild> = st.wild.iter().filter(|w| w.sdp.is_some()).collect();
    v.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()).then(a.protocol.cmp(b.protocol)));
    v.into_iter().map(|w| json!({"key": w.key, "name": w.name, "protocol": w.protocol, "sdp": w.sdp})).collect()
}

/// Sets the streams of `owner` to `outs`: new streams are made, changed ones are renamed or announced again, and
/// streams that are not in `outs` are withdrawn.
///
/// Why: DISTRIBUTION gives its whole list each time. Nothing goes on the wire before SAP_WAIT after the start.
pub fn put_owned(owner: &str, outs: &[Value]) {
    let mut st = state();
    st.owned.retain(|o| o.owner != owner);
    let new: Vec<Owned> = outs.iter().filter_map(|v| Owned::from_json(owner, v)).collect();
    st.owned.extend(new);
    let ready = started().is_some_and(|t| now_f64() - t >= SAP_WAIT);
    sync_owned(&mut st, ready);
}

/// Gives the state on the wire of each stream of `owner`, by id.
///
/// Why: the DISTRIBUTION tab shows each DA output's state (SAP, RAVENNA, NMOS, double, error).
pub fn owned_status(owner: &str) -> Value {
    let st = state();
    Value::Object(
        st.wrapped
            .iter()
            .filter(|w| w.dist.as_deref() == Some(owner))
            .map(|w| {
                (w.id.clone(), json!({
                    "name": w.name, "on_sap": w.sap_sent, "on_ravenna": w.mdns.is_some(), "on_nmos": w.nmos && nmos::live(),
                    "double": w.dup, "error": w.error, "sdp": w.sdp,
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
        .filter(|(_, w)| w.dist.as_ref().is_some_and(|o| !st.owned.iter().any(|x| &x.owner == o && x.id == w.id)))
        .map(|(i, _)| i)
        .rev()
        .collect();
    for i in gone {
        remove_wrapped(st, i);
    }
    let want = st.owned.clone();
    for o in want {
        let name = unique_name(st, &o.name, Some(&o.id));
        let sdp_now = if name == o.name { o.sdp.clone() } else { sdp::rename(&o.sdp, &name) };
        let i = match st.wrapped.iter().position(|w| w.id == o.id) {
            Some(i) => i,
            None => {
                st.wrapped.push(Wrapped {
                    id: o.id.clone(), name: name.clone(), from: o.from.clone(), rtsp_source: None, sdp: sdp_now.clone(),
                    sap: false, ravenna: false, nmos: false, nmos_at: now_f64(), auto: false, version: 0, mdns: None,
                    sap_sent: false, dup: None, error: None, dist: Some(o.owner.clone()),
                });
                event(st, format!("{}: {name} (the stream of {})", o.id.replace('/', " OUT "), o.src));
                st.wrapped.len() - 1
            }
        };
        if st.wrapped[i].name != name {
            // A new name is a new announcement. Withdraw the old announcement first.
            set_announce(st, i, Some(false), Some(false));
            st.wrapped[i].name = name.clone();
            st.wrapped[i].version = st.wrapped[i].version.wrapping_add(1);
            st.wrapped[i].nmos_at = now_f64();
        }
        if st.wrapped[i].sdp != sdp_now {
            // The source changed. Send the SAP announcement again with a new version (RTSP gives the new SDP).
            if st.wrapped[i].sap_sent {
                let w = st.wrapped[i].clone();
                send_sap(&w, true);
                st.wrapped[i].sap_sent = false;
            }
            st.wrapped[i].sdp = sdp_now;
            st.wrapped[i].version = st.wrapped[i].version.wrapping_add(1);
            st.wrapped[i].nmos_at = now_f64();
            st.wrapped[i].from = o.from.clone();
        }
        st.wrapped[i].sap = o.sap;
        st.wrapped[i].ravenna = o.ravenna;
        if ready {
            reconcile(st, i);
            set_nmos(st, i, o.nmos);
        }
    }
}
