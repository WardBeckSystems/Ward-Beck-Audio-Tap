// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The HTTP client of the CBC test set: GET, POST and the call to a CBC service API.
//!
//! Why a separate file: the HTTP calls and the Python-compatible error text are one job. lib.rs (the generator poll),
//! plugin.rs (the routes) and the CBC service use these functions.

use serde_json::{json, Value};
use std::io::Read;
use std::time::Duration;

use wbs_pyshim as py;

use crate::CBC_SERVICES;

/// Builds an HTTP agent with a time limit in seconds. Why: each call to a CBC service must stop when the service
/// does not answer.
fn agent(timeout: f64) -> ureq::Agent {
    ureq::AgentBuilder::new().timeout(Duration::from_secs_f64(timeout)).build()
}

/// Reads the body of an answer, max. 64 MiB. Why: a service must not fill the memory of the Tap.
fn read_body(resp: ureq::Response) -> Vec<u8> {
    let mut b = Vec::new();
    let _ = resp.into_reader().take(64 * 1024 * 1024).read_to_end(&mut b);
    b
}

/// Gives the text `str(e)` of the urllib exception that the Python Tap gave for this ureq error.
///
/// Why: the Rust port keeps the error text of ward-beck-audio-tab.py, so that the pages show the same errors.
pub fn error_str(e: &ureq::Error) -> String {
    match e {
        ureq::Error::Status(code, resp) => format!("HTTP Error {}: {}", code, resp.status_text()),
        ureq::Error::Transport(t) => {
            let mut src: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(t);
            while let Some(s) = src {
                if let Some(io) = s.downcast_ref::<std::io::Error>() {
                    if matches!(io.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) {
                        return "timed out".into();
                    }
                    if let Some(n) = io.raw_os_error() {
                        let msg = std::io::Error::from_raw_os_error(n).to_string();
                        let msg = msg.split(" (os error").next().unwrap_or(&msg).to_string();
                        return format!("<urlopen error [Errno {n}] {msg}>");
                    }
                    return format!("<urlopen error {io}>");
                }
                src = s.source();
            }
            format!("<urlopen error {t}>")
        }
    }
}

/// Sends a GET. Gives `Ok(body)` for a 2xx or 3xx answer (as urllib.urlopen), else `Err(str(e))`.
///
/// Why: `poll_cbc_generator` and the CBC service of the other plugins use it.
pub fn get(url: &str, headers: &[(&str, &str)], timeout: f64) -> Result<Vec<u8>, String> {
    let mut rq = agent(timeout).get(url);
    for (k, v) in headers {
        rq = rq.set(k, v);
    }
    rq.call().map(read_body).map_err(|e| error_str(&e))
}

/// Sends a POST of raw bytes as application/json. Gives `Ok(body)`, else `Err(str(e))`.
///
/// Why: the pattern and level routes and the CBC service of the other plugins use it.
pub fn post_raw(url: &str, body: &[u8], timeout: f64) -> Result<Vec<u8>, String> {
    agent(timeout)
        .post(url)
        .set("Content-Type", "application/json")
        .send_bytes(body)
        .map(read_body)
        .map_err(|e| error_str(&e))
}

/// Calls the JSON API of a CBC service on localhost. Gives (status, body bytes). An unknown service gives 404; a
/// transport error gives 502.
///
/// Why: the /api/cbc/svc/ pass-through and the pipeline routes use it. The site can reach only the Tap, not the
/// services.
pub fn cbc_request(service: &str, path: &str, payload: Option<&Value>, timeout: f64) -> (u16, Vec<u8>) {
    let Some(&(_, port, _)) = CBC_SERVICES.iter().find(|s| s.0 == service) else {
        let msg = json!({"error": format!("unknown CBC service '{service}'")});
        return (404, py::dumps(&msg).into_bytes());
    };
    let url = format!("http://127.0.0.1:{}/{}", port, path.trim_start_matches('/'));
    let a = agent(timeout);
    let res = match payload {
        None => a.get(&url).set("Content-Type", "application/json").set("Accept", "application/json").call(),
        Some(p) => a
            .post(&url)
            .set("Content-Type", "application/json")
            .set("Accept", "application/json")
            .send_bytes(py::dumps(p).as_bytes()),
    };
    match res {
        Ok(r) => (r.status(), read_body(r)),
        Err(ureq::Error::Status(code, r)) => (code, read_body(r)),
        Err(e) => (502, py::dumps(&json!({"error": error_str(&e)})).into_bytes()),
    }
}
