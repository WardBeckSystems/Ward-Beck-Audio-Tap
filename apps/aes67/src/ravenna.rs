// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Bonjour (RAVENNA (RAVENNA audio-over-IP technology)) and the RTSP (Real Time Streaming Protocol) responder that the Bonjour records point to.
//!
//! Why a separate file: RAVENNA discovery is one job, apart from SAP (Session Announcement Protocol). control.rs registers and removes the record
//! of each transmitter; the tests call the RTSP parser and the replies.

use crate::transmitters::{state, Transmitter};
use crate::{host_ip_version_4, no_bonjour, rtsp_port, MDNS_TYPE};
use mdns_sd::{ServiceDaemon, ServiceInfo};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::Ordering;
use std::sync::OnceLock;
use std::time::Duration;
use wbs_common::limit::{ConnectionLimit, RequestReader, MAXIMUM_CONNECTIONS};

/// The most connections of one address at a time. Why: one machine must not take all the places.
const MOST_OF_ONE_ADDRESS: usize = 8;

/// The longest time that a caller takes to send one request, and to take its answer.
const LONGEST_REQUEST: Duration = Duration::from_secs(10);

/// Gives the mDNS responder. Starts it with the first transmitter. None = a dry run, a quiet profile or no RTSP.
///
/// Why: RAVENNA devices find the streams by Bonjour.
fn mdns() -> Option<&'static ServiceDaemon> {
    static DAEMON: OnceLock<Option<ServiceDaemon>> = OnceLock::new();
    // Quiet (the profile): the function makes nothing yet, so that it can make it when the profile allows it.
    if no_bonjour() && DAEMON.get().is_none() {
        return None;
    }
    DAEMON.get_or_init(|| {
        rtsp_listening()?;
        match wbs_net::service_daemon() {
            Ok(daemon) => Some(daemon),
            Err(error) => {
                wbs_log::warn("AES67", &format!("Bonjour off: mDNS responder: {error}"));
                None
            }
        }
    })
    .as_ref()
}

/// The port of the RTSP responder, when it is bound. Why: the status shows it.
pub(crate) static RTSP: OnceLock<Option<u16>> = OnceLock::new();

/// Gives the port of the RTSP responder. Binds it at the first use. None = a dry run, a quiet profile, or no bind.
///
/// Why: the Bonjour records point to this responder.
fn rtsp_listening() -> Option<u16> {
    // Quiet (the profile, a dry run): do not bind, so that the bind can occur when the profile allows it.
    if no_bonjour() && RTSP.get().is_none() {
        return None;
    }
    *RTSP.get_or_init(|| {
        let port = rtsp_port();
        // every interface only where the profile's firewall opens :9010 (linux/tap-ports.tsv, Tap #83)
        match TcpListener::bind((wbs_common::profile::bind_ip("rtsp-aes67", None), port)) {
            Ok(listener) => {
                wbs_common::spawn_named("aes67-rtsp", move || {
                    let limit = ConnectionLimit::new("AES67", MAXIMUM_CONNECTIONS);
                    for client in listener.incoming().flatten() {
                        // Quiet again (the profile changed live): the port stays bound, but no client gets an answer.
                        if no_bonjour() {
                            continue;
                        }
                        let Ok(address) = client.peer_addr() else { continue };
                        limit.spawn_from(address.ip(), MOST_OF_ONE_ADDRESS, "aes67-rtsp-c", move || rtsp_connection(client));
                    }
                });
                println!("[AES67] RTSP on :{port} (Bonjour {MDNS_TYPE})");
                Some(port)
            }
            Err(error) => {
                wbs_log::warn("AES67", &format!("Bonjour off: RTSP :{port}: {error}"));
                None
            }
        }
    })
}

/// Gives the Bonjour host name of this machine: "<hostname>.local.". Why: each Bonjour record names its host.
fn mdns_host() -> String {
    let raw = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .ok()
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .or_else(|| {
            std::process::Command::new("hostname").output().ok().map(|output| String::from_utf8_lossy(&output.stdout).into_owned())
        })
        .unwrap_or_default();
    let host: String = raw
        .trim()
        .split('.')
        .next()
        .unwrap_or("")
        .chars()
        .map(|character| if character.is_ascii_alphanumeric() { character } else { '-' })
        .collect();
    let host = host.trim_matches('-');
    format!("{}.local.", if host.is_empty() { "ward-beck-tap" } else { host })
}

/// Registers the Bonjour record of a running transmitter (and removes its old record first).
///
/// Why: a start, a rename and an announce-on of the profile make the record.
pub(crate) fn bonjour_register(transmitter: &mut Transmitter) {
    let (Some(daemon), Some(port)) = (mdns(), rtsp_listening()) else { return };
    bonjour_unregister(transmitter);
    let properties = [("id", (transmitter.specification.index + 1).to_string()), ("flow", transmitter.specification.flow.clone()), ("engine", transmitter.specification.engine.name().to_string())];
    match ServiceInfo::new(MDNS_TYPE, &transmitter.name, &mdns_host(), host_ip_version_4().to_string(), port, &properties[..]) {
        Ok(service_information) => {
            let full = service_information.get_fullname().to_string();
            match daemon.register(service_information) {
                Ok(()) => transmitter.mdns = Some(full),
                Err(error) => wbs_log::warn("AES67", &format!("Bonjour {}: {error}", transmitter.name)),
            }
        }
        Err(error) => wbs_log::warn("AES67", &format!("Bonjour {}: {error}", transmitter.name)),
    }
}

/// Removes the Bonjour record of a transmitter. Why: a stop, a rename and an announce-off of the profile.
pub(crate) fn bonjour_unregister(transmitter: &mut Transmitter) {
    // The record first: with no record, no Bonjour daemon is made (it joins 224.0.0.251; Tap #9 local only).
    if let Some((full, daemon)) = transmitter.mdns.take().and_then(|full| mdns().map(|daemon| (full, daemon))) {
        // Wait a short time for the goodbye to go out (stop_all runs at the shutdown).
        if let Ok(goodbye_receiver) = daemon.unregister(&full) {
            let _ = goodbye_receiver.recv_timeout(Duration::from_millis(500));
        }
    }
}

/// What an RTSP URL (Uniform Resource Locator) asks for. Why: a URL names a transmitter by its name or by its id.
#[derive(Debug, PartialEq)]
pub enum RtspTarget {
    ByName(String),
    /// The by-id (1-based, the group index + 1): for example the router's X67-n (1 … 6), the Bit Spitter set,
    /// and the twins at + 100.
    ById(usize),
}

/// One RTSP request: its method, URL and CSeq. Why: the reply needs all three.
#[derive(Debug, PartialEq)]
pub struct RtspRequest {
    pub method: String,
    pub url: String,
    pub cseq: Option<String>,
}

/// Reads the request line and the CSeq of one RTSP request (the headers up to the blank line).
/// Why: `rtsp_reply`.
pub fn parse_rtsp_request(text: &str) -> Option<RtspRequest> {
    let mut lines = text.lines();
    let mut first = lines.next()?.split_whitespace();
    let (method, url, version) = (first.next()?, first.next()?, first.next()?);
    if !version.starts_with("RTSP/") {
        return None;
    }
    let cseq = lines
        .take_while(|line| !line.trim().is_empty())
        .filter_map(|line| line.split_once(':'))
        .find(|(key, _)| key.trim().eq_ignore_ascii_case("cseq"))
        .map(|(_, value)| value.trim().to_string());
    Some(RtspRequest { method: method.to_ascii_uppercase(), url: url.to_string(), cseq })
}

/// Reads the target of rtsp://host:port/by-name/<url-encoded name> or /by-id/<n> (a path alone works too).
/// Why: `rtsp_reply` finds the transmitter.
pub fn rtsp_target(url: &str) -> Option<RtspTarget> {
    let path = match url.split_once("://") {
        Some((_, rest)) => rest.find('/').map(|slash| &rest[slash..]).unwrap_or("/"),
        None => url,
    };
    let path = path.split(['?', '#']).next().unwrap_or("").trim_end_matches('/');
    if let Some(name) = path.strip_prefix("/by-name/") {
        let name = wbs_common::percent_decode(name);
        return (!name.is_empty()).then_some(RtspTarget::ByName(name));
    }
    let id: usize = path.strip_prefix("/by-id/")?.parse().ok()?;
    (id >= 1).then_some(RtspTarget::ById(id))
}

/// Makes an RTSP/1.0 response. `sdp` makes an application/sdp body. Why: `rtsp_reply`.
pub fn rtsp_response(code: u16, reason: &str, cseq: Option<&str>, extra: &str, sdp: Option<&str>) -> String {
    let mut response = format!("RTSP/1.0 {code} {reason}\r\n");
    if let Some(sequence) = cseq {
        response += &format!("CSeq: {sequence}\r\n");
    }
    response += extra;
    match sdp {
        Some(body) => response += &format!("Content-Type: application/sdp\r\nContent-Length: {}\r\n\r\n{body}", body.len()),
        None => response += "Content-Length: 0\r\n\r\n",
    }
    response
}

/// Answers one request: OPTIONS, or DESCRIBE of a transmitter. `lookup` gives the SDP (Session Description Protocol) of a running transmitter.
///
/// Why: a RAVENNA receiver asks for the SDP through RTSP. The tests give their own `lookup`.
pub fn rtsp_reply(text: &str, lookup: impl Fn(&RtspTarget) -> Option<String>) -> String {
    let Some(request) = parse_rtsp_request(text) else {
        return rtsp_response(400, "Bad Request", None, "", None);
    };
    let cseq = request.cseq.as_deref();
    match request.method.as_str() {
        "OPTIONS" => rtsp_response(200, "OK", cseq, "Public: OPTIONS, DESCRIBE\r\n", None),
        "DESCRIBE" => match rtsp_target(&request.url).and_then(|target| lookup(&target)) {
            Some(sdp) => rtsp_response(200, "OK", cseq, &format!("Content-Base: {}/\r\n", request.url.trim_end_matches('/')), Some(&sdp)),
            None => rtsp_response(404, "Not Found", cseq, "", None),
        },
        _ => rtsp_response(404, "Not Found", cseq, "", None),
    }
}

/// Gives the SDP of the running transmitter that an RTSP URL names. Why: the `lookup` of the live responder.
fn rtsp_lookup(target: &RtspTarget) -> Option<String> {
    // The table is held for the copy only: the SDP is made after it (transmitters.rs, `Describer`).
    let describer = {
        let state_table = state().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let transmitter = match target {
            RtspTarget::ById(number) => state_table.transmitters.iter().find(|candidate| candidate.specification.index + 1 == *number),
            RtspTarget::ByName(name) => state_table.transmitters.iter().find(|candidate| &candidate.name == name),
        }?;
        transmitter.running.load(Ordering::Acquire).then(|| transmitter.describer())
    }?;
    Some(describer.sdp())
}

/// Serves one RTSP client: one request after the other, until it disconnects (or sends nothing for 60 s).
/// Why: each client connection has its own thread.
fn rtsp_connection(connection: TcpStream) {
    let _ = connection.set_write_timeout(Some(LONGEST_REQUEST));
    let Ok(mut writer) = connection.try_clone() else { return };
    let mut reader = BufReader::new(RequestReader::new(connection, Duration::from_secs(60), LONGEST_REQUEST));
    loop {
        reader.get_mut().next_request();
        let mut request = String::new();
        loop {
            let mut line = String::new();
            // one byte past the largest request: a line with no end must not grow without limit
            match (&mut reader).take(8193).read_line(&mut line) {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
            if line.trim().is_empty() {
                if request.is_empty() {
                    continue; // A blank line between two requests.
                }
                break;
            }
            request += &line;
            if request.len() > 8192 {
                return;
            }
        }
        // The requests that we answer have no body. Skip a body when a client sends one.
        let body = request
            .lines()
            .filter_map(|line| line.split_once(':'))
            .find(|(key, _)| key.trim().eq_ignore_ascii_case("content-length"))
            .and_then(|(_, value)| value.trim().parse::<usize>().ok())
            .unwrap_or(0);
        if body > 0 {
            let mut skip = vec![0u8; body.min(65536)];
            if std::io::Read::read_exact(&mut reader, &mut skip).is_err() {
                return;
            }
        }
        if writer.write_all(rtsp_reply(&request, rtsp_lookup).as_bytes()).is_err() {
            return;
        }
    }
}
