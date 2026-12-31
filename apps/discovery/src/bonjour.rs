// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Bonjour (mDNS): the browsers for RAVENNA (RAVENNA audio-over-IP technology), NMOS (Networked Media Open Specifications) and Dante that fill the wild list, and the RAVENNA records of the
//! wrapped streams.
//!
//! Why a separate file: Bonjour is one protocol and one job, apart from SAP (Session Announcement Protocol) (sap.rs) and RTSP (Real Time Streaming Protocol) (rtsp.rs).
//! lib.rs starts `browser`; wrap.rs and lib.rs call `bonjour_register` / `bonjour_unregister`; nmos.rs calls `mdns`.

use crate::rtsp::rtsp_listening;
use crate::store::save;
use crate::{aes67_rtsp_port, event, nmos, quiet, rtsp_port, sdp, state, Wild, Wrapped, BONJOUR_MAXIMUM_SERVICES, RAVENNA};
use mdns_sd::{DaemonEvent, ServiceDaemon, ServiceEvent, ServiceInfo};
use std::sync::OnceLock;
use std::time::Duration;
use wbs_common::now_seconds;

/// Gives the one mDNS daemon of the crate (made on first use), or None when Bonjour cannot start.
///
/// Why: the browsers, the RAVENNA records and the NMOS node share one daemon. A thread watches its name changes.
pub(crate) fn mdns() -> Option<&'static ServiceDaemon> {
    static DAEMON: OnceLock<Option<ServiceDaemon>> = OnceLock::new();
    DAEMON.get_or_init(|| {
        match wbs_net::service_daemon() {
            Ok(daemon) => {
                if let Ok(events) = daemon.monitor() {
                    std::thread::Builder::new().name("disc-mdns-names".into()).spawn(move || name_watch(events)).ok();
                }
                Some(daemon)
            }
            Err(error) => {
                wbs_log::warn("Discovery", &format!("Bonjour off: {error}"));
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
fn name_watch(events: mdns_sd::Receiver<DaemonEvent>) {
    while let Ok(daemon_event) = events.recv() {
        let DaemonEvent::NameChange(conflict) = daemon_event else { continue };
        let mut st = state();
        let Some(index) = st.wrapped.iter().position(|wrapped_entry| wrapped_entry.mdns.as_deref() == Some(conflict.original.as_str())) else { continue };
        if let Some(daemon) = mdns() {
            for name in [&conflict.original, &conflict.new_name] {
                if let Ok(events) = daemon.unregister(name) {
                    let _ = events.recv_timeout(Duration::from_millis(500));
                }
            }
        }
        st.wrapped[index].mdns = None;
        st.wrapped[index].ravenna = false;
        let why = format!("the name {} is taken on RAVENNA by another device", st.wrapped[index].name);
        st.wrapped[index].double = Some(why.clone());
        let name = st.wrapped[index].name.clone();
        event(&mut st, format!("{name} withdrawn from RAVENNA: {why} (Bonjour offered {})", instance_of(&conflict.new_name)));
        save(&st);
    }
}

/// Gives the instance name of a Bonjour full name: "Stage A._rtsp._tcp.local." -> "Stage A".
///
/// Why: the wild list shows the instance name, with the escapes (`\032`, `\.`) decoded.
pub fn instance_of(fullname: &str) -> String {
    let instance = fullname.split("._").next().unwrap_or(fullname);
    instance.replace("\\032", " ").replace("\\.", ".")
}

/// What `keep` did with a service.
#[derive(Debug, PartialEq)]
enum Kept {
    New,
    Known,
    /// The list has BONJOUR_MAXIMUM_SERVICES of this protocol.
    Full,
}

/// Puts a service that Bonjour resolved into the wild list, or brings the one of that key up to date.
///
/// Why: a service that is known keeps its SDP and the time it was first seen, and the list has a limit.
fn keep(wild: &mut Vec<Wild>, found: Wild) -> Kept {
    if let Some(known) = wild.iter_mut().find(|known| known.key == found.key) {
        known.last_seen = found.last_seen;
        known.origin_ip = found.origin_ip;
        known.port = found.port;
        known.rtsp = found.rtsp;
        return Kept::Known;
    }
    if wild.iter().filter(|known| known.protocol == found.protocol).count() >= BONJOUR_MAXIMUM_SERVICES {
        return Kept::Full;
    }
    wild.push(found);
    Kept::New
}

/// Browses one service type until shutdown and keeps the wild list in step: found, updated, gone. A RAVENNA session
/// gets its SDP (Session Description Protocol) by RTSP DESCRIBE in its own thread.
///
/// Why: the wild list must show each RAVENNA session, NMOS node and Dante device. Our own records do not go into the
/// list: they light the UPSTREAM lamp.
pub(crate) fn browser(service_type: &'static str, protocol: &'static str) {
    // Local only: no browse, and no Bonjour daemon for it (Tap #9).
    if !wbs_common::profile::receive() {
        return;
    }
    let Some(daemon) = mdns() else { return };
    let events = match daemon.browse(service_type) {
        Ok(events) => events,
        Err(error) => {
            wbs_log::warn("Discovery", &format!("browse {service_type}: {error}"));
            return;
        }
    };
    let host = wbs_net::host_ip_version_4();
    while !wbs_common::is_shutting_down() {
        if !wbs_common::profile::receive() {
            // A live switch to the profile `local`: stop browsing.
            let _ = daemon.stop_browse(service_type);
            return;
        }
        let Ok(service_event) = events.recv_timeout(Duration::from_secs(1)) else { continue };
        match service_event {
            ServiceEvent::ServiceResolved(info) => {
                let full = info.get_fullname().to_string();
                let addresses = info.get_addresses_v4();
                let port = info.get_port();
                // Our own RAVENNA records (transmitters and wrapped streams) are not wild. They have our ports, at
                // our address or on loopback (mdns-sd also lists them on `lo`).
                let ours = addresses.iter().any(|address| address.is_loopback() || *address == host);
                if protocol == "ravenna" && ours && (port == aes67_rtsp_port() || port == rtsp_port()) {
                    wbs_common::profile::heard_self("ravenna");
                    continue;
                }
                if protocol == "nmos" && ours && port == nmos::port() {
                    wbs_common::profile::heard_self("nmos");
                    continue;
                }
                // Use the LAN (Local Area Network) address first (not loopback).
                let ip = addresses.iter().filter(|address| !address.is_loopback()).chain(addresses.iter()).next().map(|address| address.to_string()).unwrap_or_default();
                let name = instance_of(&full);
                let key = format!("{protocol}:{full}");
                let rtsp = (protocol == "ravenna").then(|| format!("rtsp://{ip}:{port}/by-name/{}", sdp::percent_encode(&name)));
                let now = now_seconds();
                {
                    let mut st = state();
                    match keep(&mut st.wild, Wild { key: key.clone(), protocol, name: name.clone(), origin_ip: ip.clone(), port: Some(port), sdp: None, rtsp: rtsp.clone(), first_seen: now, last_seen: now, error: None }) {
                        Kept::New => event(&mut st, format!("{} found: {name} ({ip}:{port})", protocol.to_uppercase())),
                        Kept::Known => {}
                        Kept::Full => {
                            drop(st);
                            wbs_log::log_limited(wbs_log::Level::Warn, "Discovery", &format!("bonjour-full-{protocol}"), Duration::from_secs(300), &format!("{BONJOUR_MAXIMUM_SERVICES} {} services are listed already: {name} ({ip}:{port}) is not", protocol.to_uppercase()));
                            continue;
                        }
                    }
                }
                // Get a RAVENNA session's SDP by RTSP DESCRIBE, outside the lock.
                if let Some(url) = rtsp {
                    wbs_common::spawn_named("disc-describe", move || {
                        let described = sdp::describe(&url, Duration::from_secs(3));
                        let mut st = state();
                        let message = match (&described, st.wild.iter_mut().find(|wild_entry| wild_entry.key == key)) {
                            (Ok(text), Some(wild_entry)) => {
                                wild_entry.sdp = Some(text.clone());
                                wild_entry.error = None;
                                None
                            }
                            (Err(error), Some(wild_entry)) => {
                                wild_entry.error = Some(error.clone());
                                Some(format!("Get SDP for {url} failed, {error}"))
                            }
                            _ => None,
                        };
                        if let Some(message_text) = message {
                            event(&mut st, message_text);
                        }
                    });
                }
            }
            ServiceEvent::ServiceRemoved(_, full) => {
                let key = format!("{protocol}:{full}");
                let mut st = state();
                if let Some(index) = st.wild.iter().position(|wild_entry| wild_entry.key == key) {
                    let wild_entry = st.wild.remove(index);
                    event(&mut st, format!("{} gone: {}", protocol.to_uppercase(), wild_entry.name));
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
pub(crate) fn bonjour_register(wrapped: &mut Wrapped) {
    if quiet() {
        return;
    }
    let (Some(d), Some(port)) = (mdns(), rtsp_listening()) else {
        wrapped.error = Some("RAVENNA off: no Bonjour or no RTSP port".into());
        return;
    };
    bonjour_unregister(wrapped);
    let properties = [("id", wrapped.id.clone()), ("wrapped", wrapped.from.clone())];
    match ServiceInfo::new(RAVENNA, &wrapped.name, &mdns_host(), wbs_net::host_ip_version_4().to_string(), port, &properties[..]) {
        Ok(service_information) => {
            let full = service_information.get_fullname().to_string();
            match d.register(service_information) {
                Ok(()) => {
                    wrapped.mdns = Some(full);
                    wrapped.error = None;
                }
                Err(error) => wrapped.error = Some(format!("Bonjour: {error}")),
            }
        }
        Err(error) => wrapped.error = Some(format!("Bonjour: {error}")),
    }
}

/// Removes a wrapped stream's RAVENNA record (waits at most 500 milliseconds for the goodbye).
///
/// Why: a withdrawal, a rename and the shutdown must take the record off the network.
pub(crate) fn bonjour_unregister(wrapped: &mut Wrapped) {
    // The record first: with no record, no Bonjour daemon is made (it joins 224.0.0.251; Tap #9 local only).
    if let Some((full, daemon)) = wrapped.mdns.take().and_then(|full| mdns().map(|daemon| (full, daemon))) {
        if let Ok(unregistered) = daemon.unregister(&full) {
            let _ = unregistered.recv_timeout(Duration::from_millis(500));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A host that announces services without end fills its own protocol only, and the ones known stay up to date.
    #[test]
    fn the_services_of_a_protocol_have_a_maximum() {
        let service = |protocol: &'static str, number: usize, port: u16| Wild { key: format!("{protocol}:{number}"), protocol, name: number.to_string(), origin_ip: "192.0.2.1".into(), port: Some(port), sdp: None, rtsp: None, first_seen: 1.0, last_seen: 1.0, error: None };
        let mut wild = Vec::new();
        for number in 0..BONJOUR_MAXIMUM_SERVICES + 20 {
            keep(&mut wild, service("ravenna", number, 554));
        }
        assert_eq!(wild.len(), BONJOUR_MAXIMUM_SERVICES);
        assert_eq!(keep(&mut wild, service("ravenna", 3, 555)), Kept::Known);
        assert_eq!(wild[3].port, Some(555));
        assert_eq!(keep(&mut wild, service("nmos", 0, 80)), Kept::New);
    }
}
