// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The RTSP responder for the wrapped streams on RAVENNA (:9011, WBS_DISCOVERY_RTSP_PORT): OPTIONS and DESCRIBE.
//!
//! Why a separate file: the RTSP server is one job. A RAVENNA receiver gets a wrapped stream's SDP from it.
//! bonjour.rs calls `rtsp_listening`; lib.rs reads `RTSP` for the status and the devices.

use crate::{quiet, rtsp_port, sdp, state};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::OnceLock;
use std::time::Duration;

/// The port of the RTSP responder after the first bind (None: the bind failed).
///
/// Why: the status and the devices show the port with no new bind.
pub(crate) static RTSP: OnceLock<Option<u16>> = OnceLock::new();

/// Gives the RTSP responder's port. The responder binds the first time that announcing is allowed (never while quiet).
///
/// Why: a RAVENNA record needs the port. A Tap that announces nothing opens no port.
pub(crate) fn rtsp_listening() -> Option<u16> {
    if quiet() && RTSP.get().is_none() {
        return None;
    }
    *RTSP.get_or_init(|| {
        let port = rtsp_port();
        // every interface only where the profile's firewall opens :9011 (linux/tap-ports.tsv, Tap #83)
        match TcpListener::bind((wbs_common::profile::bind_ip("rtsp-discovery", Some("WBS_DISCOVERY_LIVE")), port)) {
            Ok(l) => {
                wbs_common::spawn_named("discovery-rtsp", move || {
                    for c in l.incoming().flatten() {
                        // Quiet again (the profile changed while the Tap runs): the port stays bound, and the responder
                        // answers no one.
                        if quiet() {
                            continue;
                        }
                        wbs_common::spawn_named("disc-rtsp-c", move || rtsp_conn(c));
                    }
                });
                wbs_log::info("Discovery", &format!("RTSP on :{port} for wrapped streams"));
                Some(port)
            }
            Err(e) => {
                wbs_log::warn("Discovery", &format!("Check RTSP server port {port} failed: {e}"));
                None
            }
        }
    })
}

/// Gives the SDP for an RTSP URL: /by-name/<name> or /by-id/<id> of a wrapped stream on RAVENNA.
///
/// Why: DESCRIBE answers with it. A stream that is not on RAVENNA gives None (404).
pub fn rtsp_lookup(url: &str) -> Option<String> {
    let path = match url.split_once("://") {
        Some((_, rest)) => rest.find('/').map(|p| &rest[p..]).unwrap_or("/"),
        None => url,
    };
    let path = path.split(['?', '#']).next().unwrap_or("").trim_end_matches('/');
    let st = state();
    let w = if let Some(n) = path.strip_prefix("/by-name/") {
        let n = sdp::pct_decode(n);
        st.wrapped.iter().find(|w| w.name == n)
    } else {
        let id = path.strip_prefix("/by-id/")?;
        st.wrapped.iter().find(|w| w.id == id)
    }?;
    w.ravenna.then(|| w.sdp.clone())
}

/// Answers one RTSP connection: OPTIONS and DESCRIBE, until the client closes it or 60 s pass with no request.
///
/// Why: RAVENNA receivers ask for the SDP by RTSP. A request over 8 KiB closes the connection.
fn rtsp_conn(c: TcpStream) {
    let _ = c.set_read_timeout(Some(Duration::from_secs(60)));
    let Ok(mut out) = c.try_clone() else { return };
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
                    continue;
                }
                break;
            }
            req += &line;
            if req.len() > 8192 {
                return;
            }
        }
        let reply = match sdp::rtsp_request(&req) {
            None => sdp::rtsp_response(400, "Bad Request", None, "", None),
            Some((m, url, cseq)) => match m.as_str() {
                "OPTIONS" => sdp::rtsp_response(200, "OK", cseq.as_deref(), "Public: OPTIONS, DESCRIBE\r\n", None),
                "DESCRIBE" => match rtsp_lookup(&url) {
                    Some(s) => sdp::rtsp_response(200, "OK", cseq.as_deref(), &format!("Content-Base: {}/\r\n", url.trim_end_matches('/')), Some(&s)),
                    None => sdp::rtsp_response(404, "Not Found", cseq.as_deref(), "", None),
                },
                _ => sdp::rtsp_response(404, "Not Found", cseq.as_deref(), "", None),
            },
        };
        if out.write_all(reply.as_bytes()).is_err() {
            return;
        }
    }
}
