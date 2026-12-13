// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The wrapped streams (pseudo devices): make, rename, remove, and put each one on the wire as wanted, with no
//! doubles.
//!
//! Why a separate file: the wrapped streams are one job, apart from the lists and the API (lib.rs) and the
//! protocols (sap.rs, bonjour.rs, nmos.rs). lib.rs (`control`, `profile_changed`), owned.rs and announcer.rs use it.

use crate::bonjour::{bonjour_register, bonjour_unregister};
use crate::sap::send_sap;
use crate::{event, nmos, quiet, sdp, State, Wild, Wrapped};
use wbs_common::now_f64;

/// Gives `want`, or "`want` (2)", "`want` (3)" … when another wrapped stream (not `except`) has the name.
///
/// Why: two wrapped streams with one name would be a double on RAVENNA.
pub(crate) fn unique_name(st: &State, want: &str, except: Option<&str>) -> String {
    let taken = |n: &str| st.wrapped.iter().any(|w| w.name == n && Some(w.id.as_str()) != except);
    if !taken(want) {
        return want.to_string();
    }
    (2..).map(|i| format!("{want} ({i})")).find(|n| !taken(n)).unwrap()
}

/// Gives a name with no control characters, trimmed, max. 64 characters. An empty name gives None.
///
/// Why: a name goes into the SDP's s= line and into a Bonjour record.
pub(crate) fn clean_name(raw: &str) -> Option<String> {
    let n: String = raw.chars().filter(|c| !c.is_control()).collect::<String>().trim().chars().take(64).collect();
    (!n.is_empty()).then_some(n)
}

/// Makes a new pseudo device from an SDP and gives its id. The SDP is homogenized and gets the device's name.
///
/// Why: POST {wrap}, {import} and AUTO make the wrapped streams this way. An SDP with no c= address or m= port gives
/// an error.
pub(crate) fn add_wrapped(st: &mut State, text: &str, name: Option<String>, from: String, rtsp_source: Option<String>, sap: bool, ravenna: bool, auto: bool) -> Result<String, String> {
    let h = sdp::homogenize(text);
    let f = sdp::facts(&h);
    if f.group.is_none() || f.port.is_none() {
        return Err("SDP has no c= address or m= port".into());
    }
    let base = name.or_else(|| sdp::field(&h, "s").and_then(clean_name)).unwrap_or_else(|| "Wrapped stream".into());
    let name = unique_name(st, &base, None);
    let id = format!("w{}", st.next_id);
    st.next_id += 1;
    let w = Wrapped { id: id.clone(), sdp: sdp::rename(&h, &name), name, from, rtsp_source, sap: false, ravenna: false, nmos: false, nmos_at: now_f64(), auto, version: 0, mdns: None, sap_sent: false, dup: None, error: None, dist: None };
    event(st, format!("wrapped {} as {} ({})", w.from, w.name, w.id));
    st.wrapped.push(w);
    let i = st.wrapped.len() - 1;
    set_announce(st, i, Some(sap), Some(ravenna));
    Ok(id)
}

/// Gives where the same stream is already announced on the other side of `w`: on SAP for a RAVENNA session, on
/// RAVENNA for a SAP session ("on RAVENNA from 10.0.0.9"). None: the other side does not have it.
///
/// Why: a stream that is already on both sides must not be wrapped, because the wrap would be a double.
pub fn other_side(w: &Wild, wild: &[Wild]) -> Option<String> {
    let other = match w.protocol {
        "sap" => "ravenna",
        "ravenna" => "sap",
        _ => return None,
    };
    let s = w.stream()?;
    wild.iter()
        .find(|x| x.protocol == other && (x.stream().as_deref() == Some(s.as_str()) || x.name == w.name))
        .map(|x| format!("on {} from {}", if other == "sap" { "SAP" } else { "RAVENNA" }, x.origin_ip))
}

/// Tells if another device already announces a wrapped stream: (on SAP, on RAVENNA). A match is the same stream, or
/// on RAVENNA also the same name.
///
/// Why: a double must not go on the wire. On Bonjour, a second record of a name takes the name from its owner.
/// A DA's output is the same stream on purpose, so for a DA's output only a taken name counts.
pub fn doubles(w: &Wrapped, wild: &[Wild]) -> (Option<String>, Option<String>) {
    let f = sdp::facts(&w.sdp);
    let s = f.group.zip(f.port).map(|(g, p)| format!("{g}:{p}")).filter(|_| w.dist.is_none());
    let on = |proto: &str, by_name: bool| {
        wild.iter()
            .find(|x| x.protocol == proto && ((s.is_some() && x.stream() == s) || (by_name && x.name == w.name)))
            .map(|x| format!("already on {} from {} ({})", if proto == "sap" { "SAP" } else { "RAVENNA" }, x.origin_ip, x.name))
    };
    (on("sap", false), on("ravenna", true))
}

/// Puts wrapped stream `i` on the wire as wanted, but not on a side where it is a double: it announces or withdraws.
///
/// Why: the wanted state (SAP, RAVENNA) and the wild list change at different times. This one function makes the
/// wire agree with both, and the stream tells why a side is off.
pub(crate) fn reconcile(st: &mut State, i: usize) {
    let (sd, rd) = doubles(&st.wrapped[i], &st.wild);
    // TEST MODE off holds every wrap (Tap #10): the wanted sides stay saved, nothing is on the wire.
    let held = crate::held();
    let want_sap = st.wrapped[i].sap && sd.is_none() && !held;
    let want_rav = st.wrapped[i].ravenna && rd.is_none() && !held;
    let w = st.wrapped[i].clone();
    let mut msgs = Vec::new();
    if want_sap && !w.sap_sent {
        send_sap(&w, false);
        st.wrapped[i].sap_sent = true;
        msgs.push(format!("{} announced on SAP", w.name));
    } else if !want_sap && w.sap_sent {
        send_sap(&w, true);
        st.wrapped[i].sap_sent = false;
        msgs.push(format!("{} withdrawn from SAP{}", w.name, sd.as_ref().filter(|_| w.sap).map(|d| format!(": {d}")).unwrap_or_default()));
    }
    if want_rav && w.mdns.is_none() {
        bonjour_register(&mut st.wrapped[i]);
        if st.wrapped[i].mdns.is_some() {
            msgs.push(format!("{} announced on RAVENNA", w.name));
        }
    } else if !want_rav && w.mdns.is_some() {
        bonjour_unregister(&mut st.wrapped[i]);
        msgs.push(format!("{} withdrawn from RAVENNA{}", w.name, rd.as_ref().filter(|_| w.ravenna).map(|d| format!(": {d}")).unwrap_or_default()));
    }
    let dup = [sd.filter(|_| w.sap), rd.filter(|_| w.ravenna)].into_iter().flatten().collect::<Vec<_>>();
    st.wrapped[i].dup = (!dup.is_empty()).then(|| dup.join("; "));
    for m in msgs {
        event(st, m);
    }
    sync_nmos(st);
}

/// Starts the NMOS node when a wrapped stream is on NMOS and announcing is allowed.
///
/// Why: the node (and its registrar) starts at start-up (plugin.rs, for the console) or with the first wrapped stream
/// on NMOS. The registrar registers the node or advertises it.
fn sync_nmos(st: &State) {
    if st.wrapped.iter().any(|w| w.nmos) && !quiet() {
        nmos::serving();
    }
}

/// Puts wrapped stream `i` on NMOS or takes it off.
///
/// Why: POST {nmos} and the DA outputs set it. When the NMOS port cannot open, the stream shows the error.
pub(crate) fn set_nmos(st: &mut State, i: usize, on: bool) {
    if st.wrapped[i].nmos == on {
        return;
    }
    st.wrapped[i].nmos = on;
    st.wrapped[i].nmos_at = now_f64();
    let n = st.wrapped[i].name.clone();
    if on && nmos::serving().is_none() && !quiet() {
        st.wrapped[i].error = Some(format!("NMOS off: port {} could not be opened", nmos::port()));
    }
    event(st, format!("{n} {} NMOS", if on { "announced on" } else { "withdrawn from" }));
    sync_nmos(st);
}

/// Sets whether wrapped stream `i` wants SAP and RAVENNA (None: no change), then puts the wire right.
///
/// Why: POST, a rename and a DA's change all set the wanted sides through this one function.
pub(crate) fn set_announce(st: &mut State, i: usize, sap: Option<bool>, ravenna: Option<bool>) {
    if let Some(on) = sap {
        st.wrapped[i].sap = on;
    }
    if let Some(on) = ravenna {
        st.wrapped[i].ravenna = on;
    }
    reconcile(st, i);
}

/// Withdraws wrapped stream `i` from NMOS, SAP and RAVENNA and removes it.
///
/// Why: POST {remove}, AUTO and a DA that drops an output remove a stream. The withdrawal comes first, so that no
/// announcement stays on the network.
pub(crate) fn remove_wrapped(st: &mut State, i: usize) {
    set_nmos(st, i, false);
    set_announce(st, i, Some(false), Some(false));
    let w = st.wrapped.remove(i);
    event(st, format!("removed {} ({})", w.name, w.id));
}

/// Renames wrapped stream `i`: it withdraws the stream, sets the new name in the SDP and a new version, and announces
/// it again.
///
/// Why: a new name is a new announcement. The old announcement must go first.
pub(crate) fn rename_wrapped(st: &mut State, i: usize, name: &str) {
    let name = unique_name(st, name, Some(&st.wrapped[i].id.clone()));
    if name == st.wrapped[i].name {
        return;
    }
    let (sap, rav) = (st.wrapped[i].sap, st.wrapped[i].ravenna);
    set_announce(st, i, Some(false), Some(false));
    let w = &mut st.wrapped[i];
    w.name = name;
    w.sdp = sdp::rename(&w.sdp, &w.name);
    w.version = w.version.wrapping_add(1);
    w.nmos_at = now_f64();
    set_announce(st, i, Some(sap), Some(rav));
}
