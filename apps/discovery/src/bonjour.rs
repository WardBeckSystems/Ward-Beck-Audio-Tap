// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Bonjour (mDNS): the browsers for RAVENNA, NMOS and Dante that fill the wild list, and the RAVENNA records of the
//! wrapped streams.
//!
//! Why a separate file: Bonjour is one protocol and one job, apart from SAP (sap.rs) and RTSP (rtsp.rs).
//! lib.rs starts `browser`; wrap.rs and lib.rs call `bonjour_register` / `bonjour_unregister`; nmos.rs calls `mdns`.

use crate::rtsp::rtsp_listening;
use crate::store::save;
use crate::{aes67_rtsp_port, event, nmos, quiet, rtsp_port, sdp, state, Wild, Wrapped, RAVENNA};
use mdns_sd::{DaemonEvent, ServiceDaemon, ServiceEvent, ServiceInfo};
use std::sync::OnceLock;
use std::time::Duration;
use wbs_common::now_f64;

/// Gives the one mDNS daemon of the crate (made on first use), or None when Bonjour cannot start.
///
/// Why: the browsers, the RAVENNA records and the NMOS node share one daemon. A thread watches its name changes.
pub(crate) fn mdns() -> Option<&'static ServiceDaemon> {
    static D: OnceLock<Option<ServiceDaemon>> = OnceLock::new();
    D.get_or_init(|| {
        match ServiceDaemon::new() {
            Ok(d) => {
                if let Ok(rx) = d.monitor() {
                    std::thread::Builder::new().name("disc-mdns-names".into()).spawn(move || name_watch(rx)).ok();
                }
                Some(d)
            }
            Err(e) => {
                wbs_log::warn("Discovery", &format!("Bonjour off: {e}"));
                None
            }
        }
    })
    .as_ref()
}

/// Watches the daemon's name changes. When Bonjour renames one of our records ("Stage" -> "Stage (2)"), another
/// device owns the name: the watch removes both records and the wrapped stream tells why.
///
/// Why: a second record of a name is a double, and it takes the name from its owner.
fn name_watch(rx: mdns_sd::Receiver<DaemonEvent>) {
    while let Ok(ev) = rx.recv() {
        let DaemonEvent::NameChange(c) = ev else { continue };
        let mut st = state();
        let Some(i) = st.wrapped.iter().position(|w| w.mdns.as_deref() == Some(c.original.as_str())) else { continue };
        if let Some(d) = mdns() {
            for n in [&c.original, &c.new_name] {
                if let Ok(rx) = d.unregister(n) {
                    let _ = rx.recv_timeout(Duration::from_millis(500));
                }
            }
        }
        st.wrapped[i].mdns = None;
        st.wrapped[i].ravenna = false;
        let why = format!("the name {} is taken on RAVENNA by another device", st.wrapped[i].name);
        st.wrapped[i].dup = Some(why.clone());
        let n = st.wrapped[i].name.clone();
        event(&mut st, format!("{n} withdrawn from RAVENNA: {why} (Bonjour offered {})", instance_of(&c.new_name)));
        save(&st);
    }
}

/// Gives the instance name of a Bonjour full name: "Stage A._rtsp._tcp.local." -> "Stage A".
///
/// Why: the wild list shows the instance name, with the escapes (`\032`, `\.`) decoded.
pub fn instance_of(fullname: &str) -> String {
    let n = fullname.split("._").next().unwrap_or(fullname);
    n.replace("\\032", " ").replace("\\.", ".")
}

/// Browses one service type until shutdown and keeps the wild list in step: found, updated, gone. A RAVENNA session
/// gets its SDP by RTSP DESCRIBE in its own thread.
///
/// Why: the wild list must show each RAVENNA session, NMOS node and Dante device. Our own records do not go into the
/// list: they light the UPSTREAM lamp.
pub(crate) fn browser(ty: &'static str, protocol: &'static str) {
    // Local only: no browse, and no Bonjour daemon for it (Tap #9).
    if !wbs_common::profile::receive() {
        return;
    }
    let Some(d) = mdns() else { return };
    let rx = match d.browse(ty) {
        Ok(rx) => rx,
        Err(e) => {
            wbs_log::warn("Discovery", &format!("browse {ty}: {e}"));
            return;
        }
    };
    let host = wbs_net::host_v4();
    while !wbs_common::is_shutting_down() {
        if !wbs_common::profile::receive() {
            // A live switch to the profile `local`: stop browsing.
            let _ = d.stop_browse(ty);
            return;
        }
        let Ok(ev) = rx.recv_timeout(Duration::from_secs(1)) else { continue };
        match ev {
            ServiceEvent::ServiceResolved(info) => {
                let full = info.get_fullname().to_string();
                let addrs = info.get_addresses_v4();
                let port = info.get_port();
                // Our own RAVENNA records (transmitters and wrapped streams) are not wild. They have our ports, at
                // our address or on loopback (mdns-sd also lists them on lo).
                let ours = addrs.iter().any(|a| a.is_loopback() || *a == host);
                if protocol == "ravenna" && ours && (port == aes67_rtsp_port() || port == rtsp_port()) {
                    wbs_common::profile::heard_self("ravenna");
                    continue;
                }
                if protocol == "nmos" && ours && port == nmos::port() {
                    wbs_common::profile::heard_self("nmos");
                    continue;
                }
                // Use the LAN address first (not loopback).
                let ip = addrs.iter().filter(|a| !a.is_loopback()).chain(addrs.iter()).next().map(|a| a.to_string()).unwrap_or_default();
                let name = instance_of(&full);
                let key = format!("{protocol}:{full}");
                let rtsp = (protocol == "ravenna").then(|| format!("rtsp://{ip}:{port}/by-name/{}", sdp::percent_encode(&name)));
                let now = now_f64();
                {
                    let mut st = state();
                    if let Some(w) = st.wild.iter_mut().find(|w| w.key == key) {
                        w.last_seen = now;
                        w.origin_ip = ip.clone();
                        w.port = Some(port);
                        w.rtsp = rtsp.clone();
                    } else {
                        st.wild.push(Wild { key: key.clone(), protocol, name: name.clone(), origin_ip: ip.clone(), port: Some(port), sdp: None, rtsp: rtsp.clone(), first_seen: now, last_seen: now, error: None });
                        event(&mut st, format!("{} found: {name} ({ip}:{port})", protocol.to_uppercase()));
                    }
                }
                // Get a RAVENNA session's SDP by RTSP DESCRIBE, outside the lock.
                if let Some(url) = rtsp {
                    wbs_common::spawn_named("disc-describe", move || {
                        let r = sdp::describe(&url, Duration::from_secs(3));
                        let mut st = state();
                        let msg = match (&r, st.wild.iter_mut().find(|w| w.key == key)) {
                            (Ok(text), Some(w)) => {
                                w.sdp = Some(text.clone());
                                w.error = None;
                                None
                            }
                            (Err(e), Some(w)) => {
                                w.error = Some(e.clone());
                                Some(format!("Get SDP for {url} failed, {e}"))
                            }
                            _ => None,
                        };
                        if let Some(m) = msg {
                            event(&mut st, m);
                        }
                    });
                }
            }
            ServiceEvent::ServiceRemoved(_, full) => {
                let key = format!("{protocol}:{full}");
                let mut st = state();
                if let Some(i) = st.wild.iter().position(|w| w.key == key) {
                    let w = st.wild.remove(i);
                    event(&mut st, format!("{} gone: {}", protocol.to_uppercase(), w.name));
                }
            }
            _ => {}
        }
    }
}

/// Gives this machine's mDNS host name. Why: the RAVENNA records and the NMOS node give it as their host.
pub(crate) fn mdns_host() -> String {
    sdp::mdns_host()
}

/// Registers a wrapped stream on RAVENNA: a Bonjour record that points at this Tap's RTSP responder. While quiet, it
/// does nothing.
///
/// Why: a RAVENNA receiver finds the stream by the record and gets the SDP by RTSP. An error goes into the stream.
pub(crate) fn bonjour_register(w: &mut Wrapped) {
    if quiet() {
        return;
    }
    let (Some(d), Some(port)) = (mdns(), rtsp_listening()) else {
        w.error = Some("RAVENNA off: no Bonjour or no RTSP port".into());
        return;
    };
    bonjour_unregister(w);
    let props = [("id", w.id.clone()), ("wrapped", w.from.clone())];
    match ServiceInfo::new(RAVENNA, &w.name, &mdns_host(), wbs_net::host_v4().to_string(), port, &props[..]) {
        Ok(info) => {
            let full = info.get_fullname().to_string();
            match d.register(info) {
                Ok(()) => {
                    w.mdns = Some(full);
                    w.error = None;
                }
                Err(e) => w.error = Some(format!("Bonjour: {e}")),
            }
        }
        Err(e) => w.error = Some(format!("Bonjour: {e}")),
    }
}

/// Removes a wrapped stream's RAVENNA record (waits max. 500 ms for the goodbye).
///
/// Why: a withdrawal, a rename and the shutdown must take the record off the network.
pub(crate) fn bonjour_unregister(w: &mut Wrapped) {
    // The record first: with no record, no Bonjour daemon is made (it joins 224.0.0.251; Tap #9 local only).
    if let Some((full, d)) = w.mdns.take().and_then(|full| mdns().map(|d| (full, d))) {
        if let Ok(rx) = d.unregister(&full) {
            let _ = rx.recv_timeout(Duration::from_millis(500));
        }
    }
}
