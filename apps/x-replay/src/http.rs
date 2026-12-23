// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The HTTP client of a far process: JSON in, JSON out, short timeouts.
//!
//! Why: every module of this crate drives a separate process (mxl-replay) over its REST API, never its code
//! (mxl-replay is GPL-3.0; the Tap is Apache-2.0: an HTTP call joins two programs, a link would join their code). A
//! far end that is down must not hold a Tap thread: 400 ms to connect, 2 s for the answer.

use serde_json::Value;
use std::time::Duration;

/// One far process at `base` ("http://127.0.0.1:8150"). Why: the modules call it with paths only.
pub struct Far {
    pub base: String,
    agent: ureq::Agent,
}

impl Far {
    /// Makes the client of `base` (a trailing slash is dropped).
    pub fn new(base: &str) -> Far {
        let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_millis(400)).timeout(Duration::from_secs(2)).build();
        Far { base: base.trim_end_matches('/').to_string(), agent }
    }

    /// GET `path`. Why: the status, the clips, the playlists.
    pub fn get(&self, path: &str) -> Result<Value, String> {
        self.call("GET", path, None)
    }

    /// GET `path` as plain text. Why: the replay's write rate is only in its Prometheus `/metrics`.
    pub fn get_text(&self, path: &str) -> Result<String, String> {
        let reply = self.agent.get(&format!("{}{}", self.base, path)).call().map_err(|error| format!("GET {path}: {error}"))?;
        reply.into_string().map_err(|error| format!("GET {path}: {error}"))
    }

    /// POST `path` with the JSON `body`. Why: every command of the replay is a POST.
    pub fn post(&self, path: &str, body: &Value) -> Result<Value, String> {
        self.call("POST", path, Some(body))
    }

    /// Sends `method` `path` with an optional JSON body. Gives the JSON answer (null for an empty one), or the error
    /// in words: "<method> <path>: <status> <its error>" or "<base> not reachable: …".
    ///
    /// Why: the face shows the far end's own error text on its dot screen.
    pub fn call(&self, method: &str, path: &str, body: Option<&Value>) -> Result<Value, String> {
        let url = format!("{}{}", self.base, path);
        let rq = self.agent.request(method, &url).set("Accept", "application/json");
        let r = match body {
            Some(b) => rq.set("Content-Type", "application/json").send_string(&b.to_string()),
            None => rq.call(),
        };
        match r {
            Ok(resp) => {
                let t = resp.into_string().map_err(|e| format!("{method} {path}: {e}"))?;
                if t.trim().is_empty() {
                    return Ok(Value::Null);
                }
                serde_json::from_str(&t).map_err(|e| format!("{method} {path}: not JSON ({e})"))
            }
            Err(ureq::Error::Status(code, resp)) => {
                let t = resp.into_string().unwrap_or_default();
                let msg = serde_json::from_str::<Value>(&t).ok().and_then(|v| v["error"].as_str().map(String::from)).unwrap_or(t);
                Err(format!("{method} {path}: {code} {}", msg.trim()))
            }
            Err(e) => Err(format!("{} not reachable: {e}", self.base)),
        }
    }
}

/// Gives a list from `v`: `v` itself when it is an array, else the array at `key`. Why: `GET /clips` may answer
/// `[…]` or `{"clips": […]}`.
pub fn list<'a>(v: &'a Value, key: &str) -> &'a [Value] {
    v.as_array().or_else(|| v[key].as_array()).map(|a| a.as_slice()).unwrap_or(&[])
}

/// Gives an id as text (a number or a string). Why: clip and playlist ids go into paths.
pub fn id_text(v: &Value) -> Option<String> {
    match v {
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

#[cfg(test)]
pub mod mock {
    //! A far end for the tests: a tiny_http server on a free port that answers each request from a table and keeps
    //! what it was sent. Why: the tests never reach a real replay (or the live Tap).

    use serde_json::Value;
    use std::sync::{Arc, Mutex};

    /// What the mock was sent: (method, path, body).
    pub type Seen = Arc<Mutex<Vec<(String, String, Value)>>>;

    /// Starts a server whose answer to (method, path) is `answer`. Gives its base URL and the log of requests.
    pub fn serve(answer: impl Fn(&str, &str, &Value) -> (u16, Value) + Send + 'static) -> (String, Seen) {
        let server = tiny_http::Server::http("127.0.0.1:0").expect("a free port");
        let base = format!("http://{}", server.server_addr().to_ip().expect("ip"));
        let seen: Seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for mut rq in server.incoming_requests() {
                let mut text = String::new();
                let _ = rq.as_reader().read_to_string(&mut text);
                let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                let method = rq.method().as_str().to_string();
                let path = rq.url().to_string();
                let (code, out) = answer(&method, &path, &body);
                log.lock().unwrap().push((method, path, body));
                // A JSON string is sent as plain text (the replay's `/metrics`).
                let sent = out.as_str().map_or_else(|| out.to_string(), String::from);
                let resp = tiny_http::Response::from_string(sent).with_status_code(code);
                let _ = rq.respond(resp);
            }
        });
        (base, seen)
    }
}
