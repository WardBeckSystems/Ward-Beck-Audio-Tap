// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The client of the FlowXer vision mixer's HTTP (HyperText Transfer Protocol) API (Application Programming Interface) (github.com/firesh0ot/FlowXer, `/api/v1`).
//!
//! Why a separate file: the network is one job, apart from the keys (engine.rs). FlowXer is controlled over its API
//! only: its licence on GitHub is unclear (#185), so nothing of its code is linked or copied.
//!
//! - The base is FlowXer's public entry, `http://127.0.0.1:9620/api/v1` (nginx, the token added there), or the mixer
//!   itself on :9610 with a token (`Authorization: Bearer …`).
//! - Each request has short time-outs: a mixer that is away must not hold a key's POST.

use crate::engine::{Request, To};
use serde_json::Value;
use std::time::Duration;

/// Where FlowXer is and how to reach it. Why: the link settings (vmix.json) and each request use it.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    /// `http://host:port/api/v1`
    pub base: String,
    /// FLOWXER_API_TOKEN ("" = none: through :9620 nginx adds it)
    pub token: String,
    /// off: the keys change the Tap's state only, nothing is sent
    pub enabled: bool,
}
impl Link {
    /// Sets where FlowXer answers. The token goes when the host is another one. Why: the token of one mixer must not be
    /// sent to another machine. The caller sets a new token after this.
    pub fn set_base(&mut self, base: &str) {
        let host = |address: &str| address.trim_start_matches("http://").split('/').next().unwrap_or_default().to_ascii_lowercase();
        if host(base) != host(&self.base) {
            self.token.clear();
        }
        self.base = base.into();
    }
}
impl Default for Link {
    fn default() -> Link {
        Link { base: "http://127.0.0.1:9620/api/v1".into(), token: String::new(), enabled: true }
    }
}

/// The agent with the time-outs. Why: one agent keeps the connection to FlowXer open between requests.
fn agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| ureq::AgentBuilder::new().timeout_connect(Duration::from_millis(400)).timeout(Duration::from_millis(1500)).build())
}

/// Gives the whole URL of a request. Why: a FlowXer path goes under the base; an IS-05 URL (Uniform Resource Locator) is whole already.
pub fn url(link: &Link, to: &To) -> String {
    match to {
        To::Flowxer(path) => format!("{}{}", link.base.trim_end_matches('/'), path),
        To::Url(address) => address.clone(),
    }
}

/// Reads an answer's body as JSON (JavaScript Object Notation) (an empty or non-JSON body is null).
fn answer(response: ureq::Response) -> Value {
    response.into_string().ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or(Value::Null)
}

/// Sends one request. Gives the answer's JSON, or the error as text ("HTTP 409: …", "connection refused").
///
/// Why: lib.rs sends each request that a key makes. FlowXer's 200 `{"status": "ignored"}` (a T-bar value it did not
/// take) is an answer, not an error.
pub fn send(link: &Link, request: &Request) -> Result<Value, String> {
    let mut call = agent().request(request.method, &url(link, &request.to));
    if !link.token.is_empty() && matches!(request.to, To::Flowxer(_)) {
        call = call.set("Authorization", &format!("Bearer {}", link.token));
    }
    match call.set("Content-Type", "application/json").send_string(&request.body.to_string()) {
        Ok(response) => Ok(answer(response)),
        Err(ureq::Error::Status(code, response)) => {
            let answered = answer(response);
            let why = answered["detail"].as_str().or(answered["error"].as_str()).unwrap_or("").to_string();
            Err(format!("HTTP {code}{}", if why.is_empty() { String::new() } else { format!(": {why}") }))
        }
        Err(error) => Err(error.to_string()),
    }
}

/// Reads GET `path` under the base (`/console`, `/keyers`, `/health`). Why: the readback poll.
pub fn get(link: &Link, path: &str) -> Result<Value, String> {
    let mut call = agent().get(&url(link, &To::Flowxer(path.into())));
    if !link.token.is_empty() {
        call = call.set("Authorization", &format!("Bearer {}", link.token));
    }
    match call.call() {
        Ok(response) => Ok(answer(response)),
        Err(ureq::Error::Status(code, _)) => Err(format!("HTTP {code}")),
        Err(error) => Err(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::sync::mpsc;

    /// One request as the mock FlowXer received it: method, path, Authorization, body.
    type Got = (String, String, String, Value);

    /// Starts a mock FlowXer on a free port that answers `reply` to every request and passes each request on.
    fn mock(count: usize, reply: Value, status: u16) -> (String, mpsc::Receiver<Got>) {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let (sender, receiver) = mpsc::channel();
        std::thread::spawn(move || {
            for mut request in server.incoming_requests().take(count) {
                let mut text = String::new();
                let _ = request.as_reader().read_to_string(&mut text);
                let authorization = request.headers().iter().find(|header| header.field.equiv("Authorization")).map(|header| header.value.to_string()).unwrap_or_default();
                let _ = sender.send((request.method().to_string(), request.url().to_string(), authorization, serde_json::from_str(&text).unwrap_or(Value::Null)));
                let _ = request.respond(tiny_http::Response::from_string(reply.to_string()).with_status_code(status));
            }
        });
        (format!("http://127.0.0.1:{port}/api/v1"), receiver)
    }

    #[test]
    fn the_token_does_not_go_to_another_host() {
        let mut link = Link { base: "http://10.0.0.5:9610/api/v1".into(), token: "secret".into(), enabled: true };
        link.set_base("http://10.0.0.5:9610/api/v2");
        assert_eq!((link.base.as_str(), link.token.as_str()), ("http://10.0.0.5:9610/api/v2", "secret"));
        link.set_base("http://10.0.0.6:9610/api/v1");
        assert_eq!(link.token, "");
    }

    /// The keys' requests arrive at the mock as the README writes them: method, /api/v1 path, JSON body, the token.
    #[test]
    fn requests_reach_the_mock() {
        let (base, receiver) = mock(3, json!({"ok": true}), 200);
        let link = Link { base, token: "t0k".into(), enabled: true };
        let mut mixer = crate::engine::Vmix::default();
        let mut requests = mixer.apply(json!({"pvw": 4}).as_object().unwrap()).unwrap();
        requests.extend(mixer.apply(json!({"cut": true}).as_object().unwrap()).unwrap());
        requests.extend(mixer.apply(json!({"key": 2, "on": true}).as_object().unwrap()).unwrap());
        for request in &requests {
            assert_eq!(send(&link, request).unwrap(), json!({"ok": true}));
        }
        let got: Vec<Got> = receiver.iter().take(3).collect();
        assert_eq!(got[0], ("POST".into(), "/api/v1/mixer/preview".into(), "Bearer t0k".into(), json!({"input_id": "cam-4", "panel_id": "me-1"})));
        assert_eq!(got[1], ("POST".into(), "/api/v1/mixer/cut".into(), "Bearer t0k".into(), json!({"panel_id": "me-1"})));
        assert_eq!(got[2], ("PATCH".into(), "/api/v1/keyers/me-1-key-2".into(), "Bearer t0k".into(), json!({"enabled": true})));
    }

    /// A refusal comes back as its status and FlowXer's `detail`.
    #[test]
    fn errors_carry_the_status() {
        let (base, _receiver) = mock(1, json!({"detail": "pinned"}), 409);
        let link = Link { base, ..Default::default() };
        let request = Request { method: "PATCH", to: To::Flowxer("/panels/me-1/transition".into()), body: json!({}) };
        assert_eq!(send(&link, &request).unwrap_err(), "HTTP 409: pinned");
    }

    /// GET /console through the mock, then the readback takes it.
    #[test]
    fn console_readback_through_the_mock() {
        let (base, receiver) = mock(1, json!({"panels": [{"id": "me-1", "program_input_id": "cam-12"}]}), 200);
        let link = Link { base, ..Default::default() };
        let console = get(&link, "/console").unwrap();
        let mut mixer = crate::engine::Vmix::default();
        assert!(mixer.readback(&console));
        assert_eq!(mixer.program_source, 12);
        assert_eq!(receiver.recv().unwrap().1, "/api/v1/console");
    }

    /// No mixer there: a quick error, not a hang.
    #[test]
    fn away_is_an_error() {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let link = Link { base: format!("http://127.0.0.1:{free}/api/v1"), ..Default::default() };
        let started = std::time::Instant::now();
        assert!(get(&link, "/health").is_err());
        assert!(started.elapsed() < Duration::from_secs(3));
    }
}
