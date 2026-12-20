// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The HTTP (HyperText Transfer Protocol) client of the CBC (Canadian Broadcasting Corporation) test set: GET, POST and
//! the call to a CBC service API (Application Programming Interface).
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

/// Reads the body of an answer, at most 64 mebibytes. Why: a service must not fill the memory of the Tap.
fn read_body(response: ureq::Response) -> Vec<u8> {
    let mut body = Vec::new();
    let _ = response.into_reader().take(64 * 1024 * 1024).read_to_end(&mut body);
    body
}

/// Gives the text `str(error)` of the urllib exception that the Python Tap gave for this ureq error.
///
/// Why: the Rust port keeps the error text of ward-beck-audio-tab.py, so that the pages show the same errors.
pub fn error_text(error: &ureq::Error) -> String {
    match error {
        ureq::Error::Status(code, response) => format!("HTTP Error {}: {}", code, response.status_text()),
        ureq::Error::Transport(transport) => {
            let mut source: Option<&(dyn std::error::Error + 'static)> = std::error::Error::source(transport);
            while let Some(cause) = source {
                if let Some(io) = cause.downcast_ref::<std::io::Error>() {
                    if matches!(io.kind(), std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock) {
                        return "timed out".into();
                    }
                    if let Some(error_number) = io.raw_os_error() {
                        let message = std::io::Error::from_raw_os_error(error_number).to_string();
                        let message = message.split(" (os error").next().unwrap_or(&message).to_string();
                        return format!("<urlopen error [Errno {error_number}] {message}>");
                    }
                    return format!("<urlopen error {io}>");
                }
                source = cause.source();
            }
            format!("<urlopen error {transport}>")
        }
    }
}

/// Sends a GET. Gives `Ok(body)` for a 2xx or 3xx answer (as urllib.urlopen), else `Err(str(error))`.
///
/// Why: `poll_cbc_generator` and the CBC service of the other plugins use it.
pub fn get(url: &str, headers: &[(&str, &str)], timeout: f64) -> Result<Vec<u8>, String> {
    let mut request = agent(timeout).get(url);
    for (key, value) in headers {
        request = request.set(key, value);
    }
    request.call().map(read_body).map_err(|error| error_text(&error))
}

/// Sends a POST of raw bytes as application/json. Gives `Ok(body)`, else `Err(str(error))`.
///
/// Why: the pattern and level routes and the CBC service of the other plugins use it.
pub fn post_raw(url: &str, body: &[u8], timeout: f64) -> Result<Vec<u8>, String> {
    agent(timeout)
        .post(url)
        .set("Content-Type", "application/json")
        .send_bytes(body)
        .map(read_body)
        .map_err(|error| error_text(&error))
}

/// Calls the JSON (JavaScript Object Notation) API of a CBC service on localhost. Gives (status, body bytes). An unknown service gives 404; a
/// transport error gives 502.
///
/// Why: the /api/cbc/svc/ (service) pass-through and the pipeline routes use it. The site can reach only the Tap, not the
/// services.
pub fn cbc_request(service: &str, path: &str, payload: Option<&Value>, timeout: f64) -> (u16, Vec<u8>) {
    let Some(&(_, port, _)) = CBC_SERVICES.iter().find(|entry| entry.0 == service) else {
        let message = json!({"error": format!("unknown CBC service '{service}'")});
        return (404, py::dumps(&message).into_bytes());
    };
    let url = format!("http://127.0.0.1:{}/{}", port, path.trim_start_matches('/'));
    let service_agent = agent(timeout);
    let result = match payload {
        None => service_agent.get(&url).set("Content-Type", "application/json").set("Accept", "application/json").call(),
        Some(body) => service_agent
            .post(&url)
            .set("Content-Type", "application/json")
            .set("Accept", "application/json")
            .send_bytes(py::dumps(body).as_bytes()),
    };
    match result {
        Ok(response) => (response.status(), read_body(response)),
        Err(ureq::Error::Status(code, response)) => (code, read_body(response)),
        Err(error) => (502, py::dumps(&json!({"error": error_text(&error)})).into_bytes()),
    }
}
