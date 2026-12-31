// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The wrapped streams (pseudo devices): make, rename, remove, and put each one on the wire as wanted, with no
//! doubles.
//!
//! Why a separate file: the wrapped streams are one job, apart from the lists and the API (Application Programming Interface) (lib.rs) and the
//! protocols (sap.rs, bonjour.rs, nmos.rs). lib.rs (`control`, `profile_changed`), owned.rs and announcer.rs use it.

use crate::bonjour::{bonjour_register, bonjour_unregister};
use crate::sap::send_sap;
use crate::{event, nmos, quiet, sdp, State, Wild, Wrapped};
use wbs_common::now_seconds;

/// Gives `want`, or "`want` (2)", "`want` (3)" … when another wrapped stream (not `except`) has the name.
///
/// Why: two wrapped streams with one name would be a double on RAVENNA (RAVENNA audio-over-IP technology).
pub(crate) fn unique_name(st: &State, want: &str, except: Option<&str>) -> String {
    let taken = |name: &str| st.wrapped.iter().any(|wrapped_entry| wrapped_entry.name == name && Some(wrapped_entry.id.as_str()) != except);
    if !taken(want) {
        return want.to_string();
    }
    (2..).map(|number| format!("{want} ({number})")).find(|name| !taken(name)).unwrap()
}

/// Gives a name with no control characters, trimmed, at most 64 characters. An empty name gives None.
///
/// Why: a name goes into the SDP (Session Description Protocol)'s s= line and into a Bonjour record.
pub(crate) fn clean_name(raw: &str) -> Option<String> {
    let name: String = raw.chars().filter(|character| !character.is_control()).collect::<String>().trim().chars().take(64).collect();
    (!name.is_empty()).then_some(name)
}

/// Makes a new pseudo device from an SDP and gives its id. The SDP is homogenized and gets the device's name.
///
/// Why: POST {wrap}, {import} and AUTO make the wrapped streams this way. An SDP with no c= address or m= port gives
/// an error.
pub(crate) fn add_wrapped(st: &mut State, text: &str, name: Option<String>, from: String, rtsp_source: Option<String>, sap: bool, ravenna: bool, auto: bool) -> Result<String, String> {
    let homogenized = sdp::homogenize(text);
    let facts = sdp::facts(&homogenized);
    if facts.group.is_none() || facts.port.is_none() {
        return Err("SDP has no c= address or m= port".into());
    }
    let base = name.or_else(|| sdp::field(&homogenized, "s").and_then(clean_name)).unwrap_or_else(|| "Wrapped stream".into());
    let name = unique_name(st, &base, None);
    let id = format!("w{}", st.next_id);
    st.next_id += 1;
    let wrapped = Wrapped { id: id.clone(), sdp: sdp::rename(&homogenized, &name), name, from, rtsp_source, sap: false, ravenna: false, nmos: false, nmos_at: now_seconds(), auto, version: 0, mdns: None, sap_sent: false, double: None, error: None, distribution_owner: None };
    event(st, format!("wrapped {} as {} ({})", wrapped.from, wrapped.name, wrapped.id));
    st.wrapped.push(wrapped);
    let index = st.wrapped.len() - 1;
    set_announce(st, index, Some(sap), Some(ravenna));
    Ok(id)
}

/// Gives where the same stream is already announced on the other side of `wild_entry`: on SAP (Session Announcement Protocol) for a RAVENNA session, on
/// RAVENNA for a SAP session ("on RAVENNA from 10.0.0.9"). None: the other side does not have it.
///
/// Why: a stream that is already on both sides must not be wrapped, because the wrap would be a double.
pub fn other_side(wild_entry: &Wild, wild: &[Wild]) -> Option<String> {
    let other = match wild_entry.protocol {
        "sap" => "ravenna",
        "ravenna" => "sap",
        _ => return None,
    };
    let stream = wild_entry.stream()?;
    wild.iter()
        .find(|candidate| candidate.protocol == other && (candidate.stream().as_deref() == Some(stream.as_str()) || candidate.name == wild_entry.name))
        .map(|candidate| format!("on {} from {}", if other == "sap" { "SAP" } else { "RAVENNA" }, candidate.origin_ip))
}

/// Tells if another device already announces a wrapped stream: (on SAP, on RAVENNA). A match is the same stream, or
/// on RAVENNA also the same name.
///
/// Why: a double must not go on the wire. On Bonjour, a second record of a name takes the name from its owner.
/// A DA's output is the same stream on purpose, so for a DA's output only a taken name counts.
pub fn doubles(wrapped: &Wrapped, wild: &[Wild]) -> (Option<String>, Option<String>) {
    let facts = sdp::facts(&wrapped.sdp);
    let group_and_port = facts.group.zip(facts.port).map(|(group, port)| format!("{group}:{port}")).filter(|_| wrapped.distribution_owner.is_none());
    let on = |protocol: &str, by_name: bool| {
        wild.iter()
            .find(|candidate| candidate.protocol == protocol && ((group_and_port.is_some() && candidate.stream() == group_and_port) || (by_name && candidate.name == wrapped.name)))
            .map(|candidate| format!("already on {} from {} ({})", if protocol == "sap" { "SAP" } else { "RAVENNA" }, candidate.origin_ip, candidate.name))
    };
    (on("sap", false), on("ravenna", true))
}

/// Puts wrapped stream `index` on the wire as wanted, but not on a side where it is a double: it announces or withdraws.
///
/// Why: the wanted state (SAP, RAVENNA) and the wild list change at different times. This one function makes the
/// wire agree with both, and the stream tells why a side is off.
pub(crate) fn reconcile(st: &mut State, index: usize) {
    let (sap_double, ravenna_double) = doubles(&st.wrapped[index], &st.wild);
    // TEST MODE off holds every wrap (Tap #10): the wanted sides stay saved, nothing is on the wire.
    let held = crate::held();
    let want_sap = st.wrapped[index].sap && sap_double.is_none() && !held;
    let want_ravenna = st.wrapped[index].ravenna && ravenna_double.is_none() && !held;
    let wrapped = st.wrapped[index].clone();
    let mut messages = Vec::new();
    if want_sap && !wrapped.sap_sent {
        send_sap(&wrapped, false);
        st.wrapped[index].sap_sent = true;
        messages.push(format!("{} announced on SAP", wrapped.name));
    } else if !want_sap && wrapped.sap_sent {
        send_sap(&wrapped, true);
        st.wrapped[index].sap_sent = false;
        messages.push(format!("{} withdrawn from SAP{}", wrapped.name, sap_double.as_ref().filter(|_| wrapped.sap).map(|double| format!(": {double}")).unwrap_or_default()));
    }
    if want_ravenna && wrapped.mdns.is_none() {
        bonjour_register(&mut st.wrapped[index]);
        if st.wrapped[index].mdns.is_some() {
            messages.push(format!("{} announced on RAVENNA", wrapped.name));
        }
    } else if !want_ravenna && wrapped.mdns.is_some() {
        bonjour_unregister(&mut st.wrapped[index]);
        messages.push(format!("{} withdrawn from RAVENNA{}", wrapped.name, ravenna_double.as_ref().filter(|_| wrapped.ravenna).map(|double| format!(": {double}")).unwrap_or_default()));
    }
    let duplicates = [sap_double.filter(|_| wrapped.sap), ravenna_double.filter(|_| wrapped.ravenna)].into_iter().flatten().collect::<Vec<_>>();
    st.wrapped[index].double = (!duplicates.is_empty()).then(|| duplicates.join("; "));
    for message in messages {
        event(st, message);
    }
    sync_nmos(st);
}

/// Starts the NMOS (Networked Media Open Specifications) node when a wrapped stream is on NMOS and announcing is allowed.
///
/// Why: the node (and its registrar) starts at start-up (plugin.rs, for the console) or with the first wrapped stream
/// on NMOS. The registrar registers the node or advertises it.
fn sync_nmos(st: &State) {
    if st.wrapped.iter().any(|wrapped_entry| wrapped_entry.nmos) && !quiet() {
        nmos::serving();
    }
}

/// Puts wrapped stream `index` on NMOS or takes it off.
///
/// Why: POST {nmos} and the DA outputs set it. When the NMOS port cannot open, the stream shows the error.
pub(crate) fn set_nmos(st: &mut State, index: usize, on: bool) {
    if st.wrapped[index].nmos == on {
        return;
    }
    st.wrapped[index].nmos = on;
    st.wrapped[index].nmos_at = now_seconds();
    let name = st.wrapped[index].name.clone();
    if on && nmos::serving().is_none() && !quiet() {
        st.wrapped[index].error = Some(format!("NMOS off: port {} could not be opened", nmos::port()));
    }
    event(st, format!("{name} {} NMOS", if on { "announced on" } else { "withdrawn from" }));
    sync_nmos(st);
}

/// Sets whether wrapped stream `index` wants SAP and RAVENNA (None: no change), then puts the wire right.
///
/// Why: POST, a rename and a DA's change all set the wanted sides through this one function.
pub(crate) fn set_announce(st: &mut State, index: usize, sap: Option<bool>, ravenna: Option<bool>) {
    if let Some(on) = sap {
        st.wrapped[index].sap = on;
    }
    if let Some(on) = ravenna {
        st.wrapped[index].ravenna = on;
    }
    reconcile(st, index);
}

/// Withdraws wrapped stream `index` from NMOS, SAP and RAVENNA and removes it.
///
/// Why: POST {remove}, AUTO and a DA that drops an output remove a stream. The withdrawal comes first, so that no
/// announcement stays on the network.
pub(crate) fn remove_wrapped(st: &mut State, index: usize) {
    set_nmos(st, index, false);
    set_announce(st, index, Some(false), Some(false));
    let wrapped = st.wrapped.remove(index);
    event(st, format!("removed {} ({})", wrapped.name, wrapped.id));
}

/// Renames wrapped stream `index`: it withdraws the stream, sets the new name in the SDP and a new version, and announces
/// it again.
///
/// Why: a new name is a new announcement. The old announcement must go first.
pub(crate) fn rename_wrapped(st: &mut State, index: usize, name: &str) {
    let name = unique_name(st, name, Some(&st.wrapped[index].id.clone()));
    if name == st.wrapped[index].name {
        return;
    }
    let (sap, ravenna) = (st.wrapped[index].sap, st.wrapped[index].ravenna);
    set_announce(st, index, Some(false), Some(false));
    let wrapped = &mut st.wrapped[index];
    wrapped.name = name;
    wrapped.sdp = sdp::rename(&wrapped.sdp, &wrapped.name);
    wrapped.version = wrapped.version.wrapping_add(1);
    wrapped.nmos_at = now_seconds();
    set_announce(st, index, Some(sap), Some(ravenna));
}
