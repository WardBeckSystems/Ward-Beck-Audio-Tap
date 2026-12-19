// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The HTTP client of the bucket: JSON to and from an MXL function (the mxl-browser-source) with short time-outs.
//!
//! Why a separate file: talking to the far function is one job. The Tap never links the function's code (MXL VIDEO
//! umbrella, XTM.WBSps.ca#185): it drives it over its own REST API only. A far function that does not answer must
//! not hold up a route of the Tap, so every call gives up after `TIMEOUT`.

use serde_json::Value;
use std::time::Duration;

/// How long one call may take. Why: a POST of the face waits for it; the face polls every 200 ms.
const TIMEOUT: Duration = Duration::from_millis(1500);

/// Gives the one agent (its connection pool). Why: the refresher calls the functions every second.
fn agent() -> &'static ureq::Agent {
    static A: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    A.get_or_init(|| ureq::AgentBuilder::new().timeout(TIMEOUT).build())
}

/// Joins a base address and a path ("http://h:8160/" + "/api/v1/status"). Why: the user types the base with or
/// without its last slash.
pub fn url(base: &str, path: &str) -> String {
    format!("{}{}", base.trim_end_matches('/'), path)
}

/// Sends `method` to `url` with an optional JSON body. Gives the JSON answer (Null for an empty one), or the error
/// text: the function's own `error` / `detail` (OGraf answers RFC 7807) when it gave one.
///
/// Why: every call of the bucket goes through here, so the time-out and the error words are the same everywhere.
pub fn call(method: &str, url: &str, body: Option<&Value>) -> Result<Value, String> {
    let rq = agent().request(method, url);
    let res = match body {
        Some(b) => rq.set("Content-Type", "application/json").send_string(&b.to_string()),
        None => rq.call(),
    };
    match res {
        Ok(r) => {
            let text = r.into_string().map_err(|e| e.to_string())?;
            if text.trim().is_empty() {
                return Ok(Value::Null);
            }
            serde_json::from_str(&text).map_err(|e| format!("{url}: not JSON ({e})"))
        }
        Err(ureq::Error::Status(code, r)) => {
            let v: Value = r.into_string().ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
            let why = v["error"].as_str().or(v["detail"].as_str()).or(v["title"].as_str()).unwrap_or("");
            Err(format!("HTTP {code}{}{why}", if why.is_empty() { "" } else { ": " }))
        }
        Err(e) => Err(format!("no answer ({})", short(&e.to_string()))),
    }
}

/// Gives the first words of a transport error. Why: the dot alarm holds a few words, not ureq's whole sentence.
fn short(e: &str) -> String {
    e.rsplit(": ").next().unwrap_or(e).chars().take(40).collect()
}

/// GETs JSON. Why: the reads of the refresher.
pub fn get(url: &str) -> Result<Value, String> {
    call("GET", url, None)
}

/// POSTs JSON. Why: the OGraf actions and the page navigation.
pub fn post(url: &str, body: &Value) -> Result<Value, String> {
    call("POST", url, Some(body))
}
