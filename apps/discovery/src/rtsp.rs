// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The RTSP (Real Time Streaming Protocol) responder for the wrapped streams on RAVENNA (RAVENNA audio-over-IP technology) (:9011, WBS_DISCOVERY_RTSP_PORT): OPTIONS and DESCRIBE.
//!
//! Why a separate file: the RTSP server is one job. A RAVENNA receiver gets a wrapped stream's SDP (Session Description Protocol) from it.
//! bonjour.rs calls `rtsp_listening`; lib.rs reads `RTSP` for the status and the devices.

use crate::{quiet, rtsp_port, sdp, state};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::OnceLock;
use std::time::Duration;
use wbs_common::limit::{ConnectionLimit, RequestReader, MAXIMUM_CONNECTIONS};

/// The most connections of one address at a time. Why: one machine must not take all the places.
const MOST_OF_ONE_ADDRESS: usize = 8;

/// The longest time that a caller takes to send one request, and to take its answer.
const LONGEST_REQUEST: Duration = Duration::from_secs(10);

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
            Ok(listener) => {
                wbs_common::spawn_named("discovery-rtsp", move || {
                    let limit = ConnectionLimit::new("Discovery", MAXIMUM_CONNECTIONS);
                    for connection in listener.incoming().flatten() {
                        // Quiet again (the profile changed while the Tap runs): the port stays bound, and the responder
                        // answers no one.
                        if quiet() {
                            continue;
                        }
                        let Ok(address) = connection.peer_addr() else { continue };
                        limit.spawn_from(address.ip(), MOST_OF_ONE_ADDRESS, "disc-rtsp-c", move || rtsp_connection(connection));
                    }
                });
                wbs_log::information("Discovery", &format!("RTSP on :{port} for wrapped streams"));
                Some(port)
            }
            Err(error) => {
                wbs_log::warn("Discovery", &format!("Check RTSP server port {port} failed: {error}"));
                None
            }
        }
    })
}

/// Gives the SDP for an RTSP URL (Uniform Resource Locator): /by-name/<name> or /by-id/<id> of a wrapped stream on RAVENNA.
///
/// Why: DESCRIBE answers with it. A stream that is not on RAVENNA gives None (404).
pub fn rtsp_lookup(url: &str) -> Option<String> {
    let path = match url.split_once("://") {
        Some((_, rest)) => rest.find('/').map(|slash| &rest[slash..]).unwrap_or("/"),
        None => url,
    };
    let path = path.split(['?', '#']).next().unwrap_or("").trim_end_matches('/');
    let st = state();
    let wrapped_entry = if let Some(name) = path.strip_prefix("/by-name/") {
        let name = sdp::percent_decode(name);
        st.wrapped.iter().find(|wrapped_entry| wrapped_entry.name == name)
    } else {
        let id = path.strip_prefix("/by-id/")?;
        st.wrapped.iter().find(|wrapped_entry| wrapped_entry.id == id)
    }?;
    wrapped_entry.ravenna.then(|| wrapped_entry.sdp.clone())
}

/// Answers one RTSP connection: OPTIONS and DESCRIBE, until the client closes it or 60 s pass with no request.
///
/// Why: RAVENNA receivers ask for the SDP by RTSP. A request over 8 KiB closes the connection.
fn rtsp_connection(connection: TcpStream) {
    let _ = connection.set_write_timeout(Some(LONGEST_REQUEST));
    let Ok(mut out) = connection.try_clone() else { return };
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
                    continue;
                }
                break;
            }
            request += &line;
            if request.len() > 8192 {
                return;
            }
        }
        let reply = match sdp::rtsp_request(&request) {
            None => sdp::rtsp_response(400, "Bad Request", None, "", None),
            Some((m, url, cseq)) => match m.as_str() {
                "OPTIONS" => sdp::rtsp_response(200, "OK", cseq.as_deref(), "Public: OPTIONS, DESCRIBE\r\n", None),
                "DESCRIBE" => match rtsp_lookup(&url) {
                    Some(sdp_text) => sdp::rtsp_response(200, "OK", cseq.as_deref(), &format!("Content-Base: {}/\r\n", url.trim_end_matches('/')), Some(&sdp_text)),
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

#[cfg(test)]
mod tests {
    use super::*;

    /// A request line with no end closes the connection; it is not collected for ever.
    #[test]
    fn a_line_with_no_end_closes_the_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        let server = listener.accept().unwrap().0;
        let thread = std::thread::spawn(move || rtsp_connection(server));
        client.write_all(&[b'a'; 8193]).unwrap();
        thread.join().unwrap();
    }
}
