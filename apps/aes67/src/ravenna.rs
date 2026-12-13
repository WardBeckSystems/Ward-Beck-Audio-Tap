// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Bonjour (RAVENNA) and the RTSP responder that the Bonjour records point to.
//!
//! Why a separate file: RAVENNA discovery is one job, apart from SAP. control.rs registers and removes the record
//! of each transmitter; the tests call the RTSP parser and the replies.

use crate::tx::{state, Tx};
use crate::{host_v4, no_bonjour, rtsp_port, MDNS_TYPE};
use mdns_sd::{ServiceDaemon, ServiceInfo};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::Ordering;
use std::sync::OnceLock;
use std::time::Duration;

/// Gives the mDNS responder. Starts it with the first transmitter. None = a dry run, a quiet profile or no RTSP.
///
/// Why: RAVENNA devices find the streams by Bonjour.
fn mdns() -> Option<&'static ServiceDaemon> {
    static D: OnceLock<Option<ServiceDaemon>> = OnceLock::new();
    // Quiet (the profile): the function makes nothing yet, so that it can make it when the profile allows it.
    if no_bonjour() && D.get().is_none() {
        return None;
    }
    D.get_or_init(|| {
        rtsp_listening()?;
        match ServiceDaemon::new() {
            Ok(d) => Some(d),
            Err(e) => {
                wbs_log::warn("AES67", &format!("Bonjour off: mDNS responder: {e}"));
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
        match TcpListener::bind(("0.0.0.0", port)) {
            Ok(l) => {
                wbs_common::spawn_named("aes67-rtsp", move || {
                    for c in l.incoming().flatten() {
                        // Quiet again (the profile changed live): the port stays bound, but no client gets an answer.
                        if no_bonjour() {
                            continue;
                        }
                        wbs_common::spawn_named("aes67-rtsp-c", move || rtsp_conn(c));
                    }
                });
                println!("[AES67] RTSP on :{port} (Bonjour {MDNS_TYPE})");
                Some(port)
            }
            Err(e) => {
                wbs_log::warn("AES67", &format!("Bonjour off: RTSP :{port}: {e}"));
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
            std::process::Command::new("hostname").output().ok().map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        })
        .unwrap_or_default();
    let h: String = raw
        .trim()
        .split('.')
        .next()
        .unwrap_or("")
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    let h = h.trim_matches('-');
    format!("{}.local.", if h.is_empty() { "ward-beck-tap" } else { h })
}

/// Registers the Bonjour record of a running transmitter (and removes its old record first).
///
/// Why: a start, a rename and an announce-on of the profile make the record.
pub(crate) fn bonjour_register(t: &mut Tx) {
    let (Some(d), Some(port)) = (mdns(), rtsp_listening()) else { return };
    bonjour_unregister(t);
    let props = [("id", (t.spec.index + 1).to_string()), ("flow", t.spec.flow.clone()), ("engine", t.spec.engine.name().to_string())];
    match ServiceInfo::new(MDNS_TYPE, &t.name, &mdns_host(), host_v4().to_string(), port, &props[..]) {
        Ok(info) => {
            let full = info.get_fullname().to_string();
            match d.register(info) {
                Ok(()) => t.mdns = Some(full),
                Err(e) => wbs_log::warn("AES67", &format!("Bonjour {}: {e}", t.name)),
            }
        }
        Err(e) => wbs_log::warn("AES67", &format!("Bonjour {}: {e}", t.name)),
    }
}

/// Removes the Bonjour record of a transmitter. Why: a stop, a rename and an announce-off of the profile.
pub(crate) fn bonjour_unregister(t: &mut Tx) {
    // The record first: with no record, no Bonjour daemon is made (it joins 224.0.0.251; Tap #9 local only).
    if let Some((full, d)) = t.mdns.take().and_then(|full| mdns().map(|d| (full, d))) {
        // Wait a short time for the goodbye to go out (stop_all runs at the shutdown).
        if let Ok(rx) = d.unregister(&full) {
            let _ = rx.recv_timeout(Duration::from_millis(500));
        }
    }
}

/// What an RTSP URL asks for. Why: a URL names a transmitter by its name or by its id.
#[derive(Debug, PartialEq)]
pub enum RtspTarget {
    ByName(String),
    /// The by-id (1-based, the group index + 1): for example the router's MXL67-n (1 … 6), the Bit Spitter set,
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
    let (method, url, ver) = (first.next()?, first.next()?, first.next()?);
    if !ver.starts_with("RTSP/") {
        return None;
    }
    let cseq = lines
        .take_while(|l| !l.trim().is_empty())
        .filter_map(|l| l.split_once(':'))
        .find(|(k, _)| k.trim().eq_ignore_ascii_case("cseq"))
        .map(|(_, v)| v.trim().to_string());
    Some(RtspRequest { method: method.to_ascii_uppercase(), url: url.to_string(), cseq })
}

/// Decodes the %XX escapes of a URL part. Why: a /by-name/ URL encodes the name.
fn pct_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = |c: u8| (c as char).to_digit(16);
        if b[i] == b'%' && i + 2 < b.len() {
            if let (Some(h), Some(l)) = (hex(b[i + 1]), hex(b[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Reads the target of rtsp://host:port/by-name/<url-encoded name> or /by-id/<n> (a path alone works too).
/// Why: `rtsp_reply` finds the transmitter.
pub fn rtsp_target(url: &str) -> Option<RtspTarget> {
    let path = match url.split_once("://") {
        Some((_, rest)) => rest.find('/').map(|p| &rest[p..]).unwrap_or("/"),
        None => url,
    };
    let path = path.split(['?', '#']).next().unwrap_or("").trim_end_matches('/');
    if let Some(n) = path.strip_prefix("/by-name/") {
        let n = pct_decode(n);
        return (!n.is_empty()).then_some(RtspTarget::ByName(n));
    }
    let id: usize = path.strip_prefix("/by-id/")?.parse().ok()?;
    (id >= 1).then_some(RtspTarget::ById(id))
}

/// Makes an RTSP/1.0 response. `sdp` makes an application/sdp body. Why: `rtsp_reply`.
pub fn rtsp_response(code: u16, reason: &str, cseq: Option<&str>, extra: &str, sdp: Option<&str>) -> String {
    let mut r = format!("RTSP/1.0 {code} {reason}\r\n");
    if let Some(c) = cseq {
        r += &format!("CSeq: {c}\r\n");
    }
    r += extra;
    match sdp {
        Some(b) => r += &format!("Content-Type: application/sdp\r\nContent-Length: {}\r\n\r\n{b}", b.len()),
        None => r += "Content-Length: 0\r\n\r\n",
    }
    r
}

/// Answers one request: OPTIONS, or DESCRIBE of a transmitter. `lookup` gives the SDP of a running transmitter.
///
/// Why: a RAVENNA receiver asks for the SDP through RTSP. The tests give their own `lookup`.
pub fn rtsp_reply(text: &str, lookup: impl Fn(&RtspTarget) -> Option<String>) -> String {
    let Some(req) = parse_rtsp_request(text) else {
        return rtsp_response(400, "Bad Request", None, "", None);
    };
    let cseq = req.cseq.as_deref();
    match req.method.as_str() {
        "OPTIONS" => rtsp_response(200, "OK", cseq, "Public: OPTIONS, DESCRIBE\r\n", None),
        "DESCRIBE" => match rtsp_target(&req.url).and_then(|t| lookup(&t)) {
            Some(sdp) => rtsp_response(200, "OK", cseq, &format!("Content-Base: {}/\r\n", req.url.trim_end_matches('/')), Some(&sdp)),
            None => rtsp_response(404, "Not Found", cseq, "", None),
        },
        _ => rtsp_response(404, "Not Found", cseq, "", None),
    }
}

/// Gives the SDP of the running transmitter that an RTSP URL names. Why: the `lookup` of the live responder.
fn rtsp_lookup(t: &RtspTarget) -> Option<String> {
    let st = state().lock().unwrap();
    let tx = match t {
        RtspTarget::ById(n) => st.txs.iter().find(|x| x.spec.index + 1 == *n),
        RtspTarget::ByName(name) => st.txs.iter().find(|x| &x.name == name),
    }?;
    tx.running.load(Ordering::Acquire).then(|| tx.sdp())
}

/// Serves one RTSP client: one request after the other, until it disconnects (or sends nothing for 60 s).
/// Why: each client connection has its own thread.
fn rtsp_conn(c: TcpStream) {
    let _ = c.set_read_timeout(Some(Duration::from_secs(60)));
    let Ok(mut w) = c.try_clone() else { return };
    let mut r = BufReader::new(c);
    loop {
        let mut req = String::new();
        loop {
            let mut line = String::new();
            match r.read_line(&mut line) {
                Ok(0) | Err(_) => return,
                Ok(_) => {}
            }
            if line.trim().is_empty() {
                if req.is_empty() {
                    continue; // A blank line between two requests.
                }
                break;
            }
            req += &line;
            if req.len() > 8192 {
                return;
            }
        }
        // The requests that we answer have no body. Skip a body when a client sends one.
        let body = req
            .lines()
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| k.trim().eq_ignore_ascii_case("content-length"))
            .and_then(|(_, v)| v.trim().parse::<usize>().ok())
            .unwrap_or(0);
        if body > 0 {
            let mut skip = vec![0u8; body.min(65536)];
            if std::io::Read::read_exact(&mut r, &mut skip).is_err() {
                return;
            }
        }
        if w.write_all(rtsp_reply(&req, rtsp_lookup).as_bytes()).is_err() {
            return;
        }
    }
}
