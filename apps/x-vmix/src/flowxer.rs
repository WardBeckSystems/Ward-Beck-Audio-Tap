// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The client of the FlowXer vision mixer's HTTP API (github.com/firesh0ot/FlowXer, `/api/v1`).
//!
//! Why a separate file: the network is one job, apart from the keys (engine.rs). FlowXer is controlled over its API
//! only: its licence on GitHub is unclear (#185), so nothing of its code is linked or copied.
//!
//! - The base is FlowXer's public entry, `http://127.0.0.1:9620/api/v1` (nginx, the token added there), or the mixer
//!   itself on :9610 with a token (`Authorization: Bearer …`).
//! - Each request has short time-outs: a mixer that is away must not hold a key's POST.

use crate::engine::{Req, To};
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
impl Default for Link {
    fn default() -> Link {
        Link { base: "http://127.0.0.1:9620/api/v1".into(), token: String::new(), enabled: true }
    }
}

/// The agent with the time-outs. Why: one agent keeps the connection to FlowXer open between requests.
fn agent() -> &'static ureq::Agent {
    static A: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    A.get_or_init(|| ureq::AgentBuilder::new().timeout_connect(Duration::from_millis(400)).timeout(Duration::from_millis(1500)).build())
}

/// Gives the whole URL of a request. Why: a FlowXer path goes under the base; an IS-05 URL is whole already.
pub fn url(link: &Link, to: &To) -> String {
    match to {
        To::Flowxer(p) => format!("{}{}", link.base.trim_end_matches('/'), p),
        To::Url(u) => u.clone(),
    }
}

/// Reads an answer's body as JSON (an empty or non-JSON body is null).
fn answer(r: ureq::Response) -> Value {
    r.into_string().ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or(Value::Null)
}

/// Sends one request. Gives the answer's JSON, or the error as text ("HTTP 409: …", "connection refused").
///
/// Why: lib.rs sends each request that a key makes. FlowXer's 200 `{"status": "ignored"}` (a T-bar value it did not
/// take) is an answer, not an error.
pub fn send(link: &Link, r: &Req) -> Result<Value, String> {
    let mut q = agent().request(r.method, &url(link, &r.to));
    if !link.token.is_empty() && matches!(r.to, To::Flowxer(_)) {
        q = q.set("Authorization", &format!("Bearer {}", link.token));
    }
    match q.set("Content-Type", "application/json").send_string(&r.body.to_string()) {
        Ok(a) => Ok(answer(a)),
        Err(ureq::Error::Status(code, a)) => {
            let b = answer(a);
            let why = b["detail"].as_str().or(b["error"].as_str()).unwrap_or("").to_string();
            Err(format!("HTTP {code}{}", if why.is_empty() { String::new() } else { format!(": {why}") }))
        }
        Err(e) => Err(e.to_string()),
    }
}

/// Reads GET `path` under the base (`/console`, `/keyers`, `/health`). Why: the readback poll.
pub fn get(link: &Link, path: &str) -> Result<Value, String> {
    let mut q = agent().get(&url(link, &To::Flowxer(path.into())));
    if !link.token.is_empty() {
        q = q.set("Authorization", &format!("Bearer {}", link.token));
    }
    match q.call() {
        Ok(a) => Ok(answer(a)),
        Err(ureq::Error::Status(code, _)) => Err(format!("HTTP {code}")),
        Err(e) => Err(e.to_string()),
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
    fn mock(n: usize, reply: Value, status: u16) -> (String, mpsc::Receiver<Got>) {
        let server = tiny_http::Server::http("127.0.0.1:0").unwrap();
        let port = server.server_addr().to_ip().unwrap().port();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            for mut rq in server.incoming_requests().take(n) {
                let mut b = String::new();
                let _ = rq.as_reader().read_to_string(&mut b);
                let auth = rq.headers().iter().find(|h| h.field.equiv("Authorization")).map(|h| h.value.to_string()).unwrap_or_default();
                let _ = tx.send((rq.method().to_string(), rq.url().to_string(), auth, serde_json::from_str(&b).unwrap_or(Value::Null)));
                let _ = rq.respond(tiny_http::Response::from_string(reply.to_string()).with_status_code(status));
            }
        });
        (format!("http://127.0.0.1:{port}/api/v1"), rx)
    }

    /// The keys' requests arrive at the mock as the README writes them: method, /api/v1 path, JSON body, the token.
    #[test]
    fn requests_reach_the_mock() {
        let (base, rx) = mock(3, json!({"ok": true}), 200);
        let link = Link { base, token: "t0k".into(), enabled: true };
        let mut m = crate::engine::Vmix::default();
        let mut reqs = m.apply(json!({"pvw": 4}).as_object().unwrap()).unwrap();
        reqs.extend(m.apply(json!({"cut": true}).as_object().unwrap()).unwrap());
        reqs.extend(m.apply(json!({"key": 2, "on": true}).as_object().unwrap()).unwrap());
        for r in &reqs {
            assert_eq!(send(&link, r).unwrap(), json!({"ok": true}));
        }
        let got: Vec<Got> = rx.iter().take(3).collect();
        assert_eq!(got[0], ("POST".into(), "/api/v1/mixer/preview".into(), "Bearer t0k".into(), json!({"input_id": "cam-4", "panel_id": "me-1"})));
        assert_eq!(got[1], ("POST".into(), "/api/v1/mixer/cut".into(), "Bearer t0k".into(), json!({"panel_id": "me-1"})));
        assert_eq!(got[2], ("PATCH".into(), "/api/v1/keyers/me-1-key-2".into(), "Bearer t0k".into(), json!({"enabled": true})));
    }

    /// A refusal comes back as its status and FlowXer's `detail`.
    #[test]
    fn errors_carry_the_status() {
        let (base, _rx) = mock(1, json!({"detail": "pinned"}), 409);
        let link = Link { base, ..Default::default() };
        let r = Req { method: "PATCH", to: To::Flowxer("/panels/me-1/transition".into()), body: json!({}) };
        assert_eq!(send(&link, &r).unwrap_err(), "HTTP 409: pinned");
    }

    /// GET /console through the mock, then the readback takes it.
    #[test]
    fn console_readback_through_the_mock() {
        let (base, rx) = mock(1, json!({"panels": [{"id": "me-1", "program_input_id": "cam-12"}]}), 200);
        let link = Link { base, ..Default::default() };
        let c = get(&link, "/console").unwrap();
        let mut m = crate::engine::Vmix::default();
        assert!(m.readback(&c));
        assert_eq!(m.pgm, 12);
        assert_eq!(rx.recv().unwrap().1, "/api/v1/console");
    }

    /// No mixer there: a quick error, not a hang.
    #[test]
    fn away_is_an_error() {
        let free = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let link = Link { base: format!("http://127.0.0.1:{free}/api/v1"), ..Default::default() };
        let t = std::time::Instant::now();
        assert!(get(&link, "/health").is_err());
        assert!(t.elapsed() < Duration::from_secs(3));
    }
}
