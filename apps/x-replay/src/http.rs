// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The HTTP (HyperText Transfer Protocol) client of a far process: JSON (JavaScript Object Notation) in, JSON out, short timeouts.
//!
//! Why: every module of this crate drives a separate process (mxl-replay) over its REST API (Application Programming Interface), never its code
//! (mxl-replay is GPL-3.0; the Tap is Apache-2.0: an HTTP call joins two programs, a link would join their code). A
//! far end that is down must not hold a Tap thread: 400 milliseconds to connect, 2 s for the answer.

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
        let request = self.agent.request(method, &url).set("Accept", "application/json");
        let answer = match body {
            Some(sent_body) => request.set("Content-Type", "application/json").send_string(&sent_body.to_string()),
            None => request.call(),
        };
        match answer {
            Ok(response) => {
                let text = response.into_string().map_err(|error| format!("{method} {path}: {error}"))?;
                if text.trim().is_empty() {
                    return Ok(Value::Null);
                }
                serde_json::from_str(&text).map_err(|error| format!("{method} {path}: not JSON ({error})"))
            }
            Err(ureq::Error::Status(code, response)) => {
                let text = response.into_string().unwrap_or_default();
                let message = serde_json::from_str::<Value>(&text).ok().and_then(|parsed| parsed["error"].as_str().map(String::from)).unwrap_or(text);
                Err(format!("{method} {path}: {code} {}", message.trim()))
            }
            Err(error) => Err(format!("{} not reachable: {error}", self.base)),
        }
    }
}

/// Gives a list from `v`: `v` itself when it is an array, else the array at `key`. Why: `GET /clips` may answer
/// `[…]` or `{"clips": […]}`.
pub fn list<'a>(document: &'a Value, key: &str) -> &'a [Value] {
    document.as_array().or_else(|| document[key].as_array()).map(|array| array.as_slice()).unwrap_or(&[])
}

/// Gives an id as text (a number or a string). Why: clip and playlist ids go into paths.
pub fn id_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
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

    /// Starts a server whose answer to (method, path) is `answer`. Gives its base URL (Uniform Resource Locator) and the log of requests.
    pub fn serve(answer: impl Fn(&str, &str, &Value) -> (u16, Value) + Send + 'static) -> (String, Seen) {
        let server = tiny_http::Server::http("127.0.0.1:0").expect("a free port");
        let base = format!("http://{}", server.server_addr().to_ip().expect("ip"));
        let seen: Seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        std::thread::spawn(move || {
            for mut request in server.incoming_requests() {
                let mut text = String::new();
                let _ = request.as_reader().read_to_string(&mut text);
                let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
                let method = request.method().as_str().to_string();
                let path = request.url().to_string();
                let (code, reply_body) = answer(&method, &path, &body);
                log.lock().unwrap().push((method, path, body));
                // A JSON string is sent as plain text (the replay's `/metrics`).
                let sent = reply_body.as_str().map_or_else(|| reply_body.to_string(), String::from);
                let response = tiny_http::Response::from_string(sent).with_status_code(code);
                let _ = request.respond(response);
            }
        });
        (base, seen)
    }
}
