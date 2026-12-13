// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! SAP: the listener on 239.255.255.255:9875 that fills the wild list, and the announcements of the wrapped streams.
//!
//! Why a separate file: SAP is one protocol and one job, apart from Bonjour (bonjour.rs) and RTSP (rtsp.rs).
//! lib.rs starts `sap_listener` and reads `LISTENING`; wrap.rs, owned.rs, announcer.rs and lib.rs call `send_sap`.

use crate::{event, quiet, sdp, state, Wild, Wrapped, GOODBYE, SAP_GROUP, SAP_PORT, SAP_TIMEOUT};
use socket2::{Domain, Protocol, SockAddr, Socket, Type};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::OnceLock;
use std::time::Duration;
use wbs_common::now_f64;
use wbs_plugin::services;

/// Tells if the SAP listener joined the group (unset until it tried). Why: GET /api/discovery shows `listening`.
pub(crate) static LISTENING: OnceLock<bool> = OnceLock::new();

/// Makes the socket for SAP announcements: TTL from WBS_AES67_TTL (default 16), loopback on, the host's interface.
///
/// Why: the announcements must leave by the interface of the host address, and this Tap must hear its own (UPSTREAM).
fn sap_socket_out() -> std::io::Result<Socket> {
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_multicast_ttl_v4(std::env::var("WBS_AES67_TTL").ok().and_then(|v| v.trim().parse().ok()).unwrap_or(16))?;
    s.set_multicast_loop_v4(true)?;
    let host = wbs_net::host_v4();
    if !host.is_loopback() {
        let _ = s.set_multicast_if_v4(&host);
    }
    Ok(s)
}

/// Sends one SAP announcement (or deletion) of a wrapped stream. While quiet, it sends nothing, except the deletions
/// of the goodbyes.
///
/// Why: the wrapped streams must be on SAP, and each withdrawal must send a deletion. An error goes into the log.
pub(crate) fn send_sap(w: &Wrapped, delete: bool) {
    if quiet() && !(delete && GOODBYE.load(std::sync::atomic::Ordering::SeqCst)) {
        return;
    }
    match sap_socket_out() {
        Ok(s) => {
            let p = sdp::sap_packet(w.hash(), wbs_net::host_v4(), &w.sdp, delete);
            if let Err(e) = s.send_to(&p, &SockAddr::from(SocketAddrV4::new(SAP_GROUP, SAP_PORT))) {
                wbs_log::warn("Discovery", &format!("SAP {}: {e}", w.name));
            }
        }
        Err(e) => wbs_log::warn("Discovery", &format!("SAP socket: {e}")),
    }
}

/// Runs the SAP listener until shutdown. It shares the port with the AoIP listener and joins the group on each
/// interface. Each 1 s with no packet, it removes the old sessions.
///
/// Why: the wild list must show each SAP session on the network. A failed start goes into the events.
pub(crate) fn sap_listener() {
    let sock = (|| -> std::io::Result<std::net::UdpSocket> {
        let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        s.set_reuse_address(true)?;
        wbs_sys::reuse_port(&s);
        s.bind(&SockAddr::from(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, SAP_PORT)))?;
        let mut joined = 0;
        for (idx, _) in wbs_sys::interfaces() {
            if s.join_multicast_v4_n(&SAP_GROUP, &socket2::InterfaceIndexOrAddress::Index(idx)).is_ok() {
                joined += 1;
            }
        }
        if joined == 0 {
            s.join_multicast_v4(&SAP_GROUP, &Ipv4Addr::UNSPECIFIED)?;
        }
        s.set_read_timeout(Some(Duration::from_secs(1)))?;
        Ok(s.into())
    })();
    let sock = match sock {
        Ok(s) => s,
        Err(e) => {
            let _ = LISTENING.set(false);
            let mut st = state();
            event(&mut st, format!("Start SAP listening failed: {e}"));
            return;
        }
    };
    let _ = LISTENING.set(true);
    let mut buf = vec![0u8; 65536];
    while !wbs_common::is_shutting_down() {
        let n = match sock.recv(&mut buf) {
            Ok(n) => n,
            Err(_) => {
                prune();
                continue;
            }
        };
        if let Some((origin, hash, delete, text)) = sdp::parse_sap(&buf[..n]) {
            heard_sap(&origin, hash, delete, &text, now_f64());
        }
    }
}

/// Takes one SAP announcement or deletion that the listener heard, and puts it in the wild list or removes it.
///
/// Why: the listener and the tests call it. An announcement of this Tap (a wrapped stream or a transmitter) does not
/// go into the wild list: it lights the UPSTREAM lamp.
pub fn heard_sap(origin: &str, hash: u16, delete: bool, text: &str, now: f64) {
    let host = wbs_net::host_v4().to_string();
    let mut st = state();
    // Our own wrapped streams and our own transmitters are not wild. When the Tap hears them, they light UPSTREAM.
    if origin == host {
        if st.wrapped.iter().any(|w| w.hash() == hash) {
            if !delete {
                wbs_common::profile::heard_self("sap");
            }
            return;
        }
        let g = sdp::facts(text).group.unwrap_or_default();
        if services::aes67().groups().contains(&g) {
            if !delete {
                wbs_common::profile::heard_self("sap");
            }
            return;
        }
    }
    let key = format!("sap:{origin}#{hash:04x}");
    let pos = st.wild.iter().position(|w| w.key == key);
    if delete {
        if let Some(i) = pos {
            let w = st.wild.remove(i);
            event(&mut st, format!("SAP deleted: {} ({origin})", w.name));
        }
        return;
    }
    let name = sdp::field(text, "s").unwrap_or("").trim().to_string();
    match pos {
        Some(i) => {
            let w = &mut st.wild[i];
            w.last_seen = now;
            w.sdp = Some(text.to_string());
            w.name = name;
        }
        None => {
            st.wild.push(Wild {
                key,
                protocol: "sap",
                name: name.clone(),
                origin_ip: origin.to_string(),
                port: None,
                sdp: Some(text.to_string()),
                rtsp: None,
                first_seen: now,
                last_seen: now,
                error: None,
            });
            event(&mut st, format!("SAP heard: {name} from {origin}"));
        }
    }
}

/// Removes the SAP sessions that were not heard for SAP_TIMEOUT (300 s).
///
/// Why: a device that stops without a deletion must leave the wild list (RFC 2974).
fn prune() {
    let now = now_f64();
    let mut st = state();
    let before = st.wild.len();
    st.wild.retain(|w| w.protocol != "sap" || now - w.last_seen < SAP_TIMEOUT);
    if st.wild.len() != before {
        let msg = format!("{} SAP session(s) timed out", before - st.wild.len());
        event(&mut st, msg);
    }
}
