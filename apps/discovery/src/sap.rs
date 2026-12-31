// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! SAP (Session Announcement Protocol): the listener on 239.255.255.255 and 224.2.127.254 (:9875) that fills the wild list, and the announcements of
//! the wrapped streams. Each heard session is also an `.sdp` file in the SDP (Session Description Protocol) folder (`sdp_folder`), for VLC (VideoLAN Client) and the like.
//!
//! Why a separate file: SAP is one protocol and one job, apart from Bonjour (bonjour.rs) and RTSP (Real Time Streaming Protocol) (rtsp.rs).
//! lib.rs starts `sap_listener` and reads `LISTENING`; wrap.rs, owned.rs, announcer.rs and lib.rs call `send_sap`.

use crate::{event, quiet, sdp, state, State, Wild, Wrapped, GOODBYE, SAP_GROUP, SAP_GROUPS, SAP_PORT, SAP_TIMEOUT};
use crate::{SAP_MAXIMUM_SESSIONS, SAP_MAXIMUM_SESSIONS_PER_ORIGIN, SAP_SOURCE_BURST, SAP_SOURCE_PER_SECOND};
use sdp::limit::SourceLimiter;
use socket2::{Domain, Protocol, SockAddr, Socket, Type};
use std::net::{Ipv4Addr, SocketAddrV4};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::time::Duration;
use wbs_common::now_seconds;
use wbs_plugin::services;

/// Tells if the SAP listener joined the group (unset until it tried). Why: GET /api/discovery shows `listening`.
pub(crate) static LISTENING: OnceLock<bool> = OnceLock::new();

/// Gives the SDP folder: WBS_SDP_DIR, else `sdp/` beside the log; WBS_SDP_DIR set empty switches the files off.
///
/// Why: each heard SAP session is an `.sdp` file there, which VLC / ffplay / GStreamer open (wbs_sdp::files).
pub fn sdp_folder() -> Option<PathBuf> {
    match std::env::var("WBS_SDP_DIR") {
        Ok(folder) if folder.trim().is_empty() => None,
        Ok(folder) => Some(folder.into()),
        Err(_) => Some(wbs_log::log_path().with_file_name("sdp")),
    }
}

/// Writes or removes a session's `.sdp` file (an error is a warning in the log). Why: heard_sap and prune keep the
/// folder in step with the wild list.
fn sdp_file(key: &str, name_sdp: Option<(&str, &str)>) {
    let Some(folder) = sdp_folder() else { return };
    let tag = sdp::files::tag(key);
    match name_sdp {
        Some((name, text)) => {
            if let Err(error) = sdp::files::write(&folder, &tag, name, text) {
                wbs_log::warn("Discovery", &format!("SDP file {}: {error}", folder.display()));
            }
        }
        None => sdp::files::remove(&folder, &tag),
    }
}

/// Makes the socket for SAP announcements: TTL (Time To Live) from WBS_AES67_TTL (default 16), loopback on, the host's interface.
///
/// Why: the announcements must leave by the interface of the host address, and this Tap must hear its own (UPSTREAM).
fn sap_socket_out() -> std::io::Result<wbs_net::GatedSocket> {
    Ok(wbs_net::GatedSocket::multicast(std::env::var("WBS_AES67_TTL").ok().and_then(|value| value.trim().parse().ok()).unwrap_or(16))?.for_module("sap", wbs_net::Traffic::Announcement))
}

/// Sends one SAP announcement (or deletion) of a wrapped stream. While quiet, it sends nothing, except the deletions
/// of the goodbyes.
///
/// Why: the wrapped streams must be on SAP, and each withdrawal must send a deletion. An error goes into the log.
pub(crate) fn send_sap(wrapped: &Wrapped, delete: bool) {
    if quiet() && !(delete && GOODBYE.load(std::sync::atomic::Ordering::SeqCst)) {
        return;
    }
    match sap_socket_out() {
        Ok(socket) => {
            let packet = sdp::sap_packet(wrapped.hash(), wbs_net::host_ip_version_4(), &wrapped.sdp, delete);
            if let Err(error) = socket.send_to(&packet, SocketAddrV4::new(SAP_GROUP, SAP_PORT)) {
                if error.kind() == std::io::ErrorKind::Unsupported {
                    // a local only adapter refuses each announcement: one line for all of them
                    wbs_log::log_limited(wbs_log::Level::Warn, "Discovery", "sap-refused", Duration::from_secs(300), &format!("SAP: {error}"));
                } else {
                    wbs_log::warn("Discovery", &format!("SAP {}: {error}", wrapped.name));
                }
            }
        }
        Err(error) => wbs_log::warn("Discovery", &format!("SAP socket: {error}")),
    }
}

/// Runs the SAP listener until shutdown. It shares the port with the AoIP listener and joins both SAP groups (global
/// 239.255.255.255 and the old 224.2.127.254, as the AoIP listener does) on each interface. Last run's SAP `.sdp`
/// files are cleared first. Each second, it removes the old sessions. A sender that sends too fast loses packets (before
/// they are unpacked).
///
/// Why: the wild list must show each SAP session on the network. A failed start goes into the events.
pub(crate) fn sap_listener() {
    let socket = (|| -> std::io::Result<std::net::UdpSocket> {
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        socket.set_reuse_address(true)?;
        wbs_sys::reuse_port(&socket);
        socket.bind(&SockAddr::from(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, SAP_PORT)))?;
        for group in SAP_GROUPS {
            let mut joined = 0;
            for (interface_index, _) in wbs_sys::interfaces() {
                if wbs_net::join_multicast_version_4(&socket, &group, socket2::InterfaceIndexOrAddress::Index(interface_index)).is_ok() {
                    joined += 1;
                }
            }
            if joined == 0 {
                // the first group must be joined; the old one is a bonus
                if let Err(error) = wbs_net::join_multicast_version_4(&socket, &group, socket2::InterfaceIndexOrAddress::Address(Ipv4Addr::UNSPECIFIED)) {
                    if group == SAP_GROUP {
                        return Err(error);
                    }
                }
            }
        }
        socket.set_read_timeout(Some(Duration::from_secs(1)))?;
        Ok(socket.into())
    })();
    let socket = match socket {
        Ok(socket) => socket,
        Err(error) => {
            let _ = LISTENING.set(false);
            let mut st = state();
            event(&mut st, format!("Start SAP listening failed: {error}"));
            return;
        }
    };
    let _ = LISTENING.set(true);
    if let Some(folder) = sdp_folder() {
        sdp::files::clear(&folder, "sap-");
    }
    let mut buffer = vec![0u8; 65536];
    let mut limiter = SourceLimiter::new(SAP_SOURCE_BURST, SAP_SOURCE_PER_SECOND);
    let mut pruned_at = now_seconds();
    // A live switch to the profile `local` stops the listener (and leaves the groups) within 1 s.
    while !wbs_common::is_shutting_down() && wbs_common::profile::receive() {
        let received = socket.recv_from(&mut buffer);
        // Also with a packet: a steady stream of packets must not keep the old sessions.
        if (now_seconds() - pruned_at).abs() >= 1.0 {
            pruned_at = now_seconds();
            prune();
        }
        let Ok((byte_count, source)) = received else { continue };
        if !limiter.admit(&source.ip().to_string(), now_seconds()) {
            continue;
        }
        if let Some((origin, hash, delete, text)) = sdp::parse_sap(&buffer[..byte_count]) {
            heard_sap(&origin, hash, delete, &text, now_seconds());
        }
    }
    if !wbs_common::is_shutting_down() {
        event(&mut state(), "SAP listening stopped: local only (a restart starts it again)".into());
    }
}

/// Takes one SAP announcement or deletion that the listener heard, and puts it in the wild list or removes it.
///
/// Why: the listener and the tests call it. An announcement of this Tap (a wrapped stream or a transmitter) does not
/// go into the wild list: it lights the UPSTREAM lamp.
pub fn heard_sap(origin: &str, hash: u16, delete: bool, text: &str, now: f64) {
    let host = wbs_net::host_ip_version_4().to_string();
    let mut st = state();
    // Our own wrapped streams and our own transmitters are not wild. When the Tap hears them, they light UPSTREAM.
    if origin == host {
        if st.wrapped.iter().any(|wild_entry| wild_entry.hash() == hash) {
            if !delete {
                wbs_common::profile::heard_self("sap");
            }
            return;
        }
        let group = sdp::facts(text).group.unwrap_or_default();
        if services::aes67().groups().contains(&group) {
            if !delete {
                wbs_common::profile::heard_self("sap");
            }
            return;
        }
    }
    let key = format!("sap:{origin}#{hash:04x}");
    let position = st.wild.iter().position(|wild_entry| wild_entry.key == key);
    if delete {
        // by origin and hash; else (a deletion sent with another hash) by the SDP's o= line from that origin
        let origin_field = sdp::field(text, "o").map(str::trim).filter(|origin_field| !origin_field.is_empty());
        let position = position.or_else(|| {
            let origin_field = origin_field?;
            st.wild.iter().position(|wild_entry| {
                wild_entry.protocol == "sap" && wild_entry.origin_ip == origin && wild_entry.sdp.as_deref().and_then(|sdp_text| sdp::field(sdp_text, "o")).map(str::trim) == Some(origin_field)
            })
        });
        if let Some(index) = position {
            let wild_entry = st.wild.remove(index);
            sdp_file(&wild_entry.key, None);
            event(&mut st, format!("SAP deleted: {} ({origin})", wild_entry.name));
        }
        return;
    }
    if position.is_none() && !has_room(&st, origin) {
        remove_old(&mut st, now);
        if !has_room(&st, origin) {
            return;
        }
    }
    // The removal of old sessions can move the entry.
    let position = st.wild.iter().position(|wild_entry| wild_entry.key == key);
    let name_for_file = sdp::field(text, "s").unwrap_or("").trim().to_string();
    sdp_file(&key, Some((&name_for_file, text)));
    let name = sdp::field(text, "s").unwrap_or("").trim().to_string();
    match position {
        Some(index) => {
            let wild_entry = &mut st.wild[index];
            wild_entry.last_seen = now;
            wild_entry.sdp = Some(text.to_string());
            wild_entry.name = name;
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

/// Tells if the wild list can take one more SAP session of `origin`. Why: `heard_sap` keeps the list bounded.
fn has_room(st: &State, origin: &str) -> bool {
    let sessions = || st.wild.iter().filter(|wild_entry| wild_entry.protocol == "sap");
    sessions().count() < SAP_MAXIMUM_SESSIONS && sessions().filter(|wild_entry| wild_entry.origin_ip == origin).count() < SAP_MAXIMUM_SESSIONS_PER_ORIGIN
}

/// Removes the old SAP sessions now. Why: the listener calls it each second.
fn prune() {
    remove_old(&mut state(), now_seconds());
}

/// Removes the SAP sessions that were not heard for SAP_TIMEOUT (300 s) at the time `now`.
///
/// Why: a device that stops without a deletion must leave the wild list (RFC 2974).
fn remove_old(st: &mut State, now: f64) {
    let before = st.wild.len();
    st.wild.retain(|wild_entry| {
        let keep = wild_entry.protocol != "sap" || now - wild_entry.last_seen < SAP_TIMEOUT;
        if !keep {
            sdp_file(&wild_entry.key, None);
        }
        keep
    });
    if st.wild.len() != before {
        let message = format!("{} SAP session(s) timed out", before - st.wild.len());
        event(st, message);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The tests share one session list, and hearing a late announcement removes the old ones: one test at a time.
    static SESSION_LIST_TURN: std::sync::Mutex<()> = std::sync::Mutex::new(());

    #[test]
    fn the_wild_list_has_a_maximum() {
        let _turn = SESSION_LIST_TURN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let origin = "10.77.0.1";
        let count = || state().wild.iter().filter(|wild_entry| wild_entry.origin_ip == origin).count();
        for hash in 0..SAP_MAXIMUM_SESSIONS_PER_ORIGIN as u16 + 20 {
            heard_sap(origin, hash, false, "v=0\r\ns=Flood\r\n", 1000.0);
        }
        assert_eq!(count(), SAP_MAXIMUM_SESSIONS_PER_ORIGIN);
        // When the old sessions are past their time, a new one gets a place.
        heard_sap(origin, 9999, false, "v=0\r\ns=Later\r\n", 1000.0 + SAP_TIMEOUT);
        assert_eq!(count(), 1);
        heard_sap(origin, 9999, true, "v=0\r\n", 1000.0 + SAP_TIMEOUT);
        assert_eq!(count(), 0);
    }

    #[test]
    fn heard_written_and_deleted_by_its_origin_line() {
        let _turn = SESSION_LIST_TURN.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let folder = std::env::temp_dir().join(format!("wbs-disc-sdp-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::env::set_var("WBS_SDP_DIR", &folder);
        let sdp = "v=0\r\no=- 77 1 IN IP4 10.9.8.7\r\ns=Booth\r\nc=IN IP4 239.9.9.9/32\r\nt=0 0\r\nm=audio 5004 RTP/AVP 97\r\na=rtpmap:97 L24/48000/2\r\n";
        heard_sap("10.9.8.7", 0x1111, false, sdp, 1.0);
        let file = folder.join("Booth--sap-10.9.8.7-1111.sdp");
        assert!(file.exists(), "written for VLC");
        assert!(crate::sdp_of("sap-10.9.8.7-1111").is_some());
        // the deletion comes with another hash: found by its o= line all the same
        heard_sap("10.9.8.7", 0x2222, true, "v=0\r\no=- 77 1 IN IP4 10.9.8.7\r\n", 2.0);
        assert!(!file.exists(), "removed with the session");
        assert!(state().wild.iter().all(|wild_entry| wild_entry.key != "sap:10.9.8.7#1111"));
        std::env::remove_var("WBS_SDP_DIR");
        let _ = std::fs::remove_dir_all(&folder);
    }
}
