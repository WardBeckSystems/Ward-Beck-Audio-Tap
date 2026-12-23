// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The HTTP (HyperText Transfer Protocol) client of the bucket: JSON (JavaScript Object Notation) to and from an MXL (Media eXchange Layer) function (the mxl-scopes) with short time-outs.
//!
//! Why a separate file: talking to the far function is one job. The Tap never links the function's code (MXL VIDEO
//! umbrella, XTM.WBSps.ca#185): it drives it over its own REST API (Application Programming Interface) only. A far function that does not answer must
//! not hold up a route of the Tap, so every call gives up after `TIMEOUT`.

use serde_json::Value;
use std::time::Duration;

/// How long one call may take. Why: a POST of the face waits for it; the meter reads every 200 milliseconds.
const TIMEOUT: Duration = Duration::from_millis(1500);

/// Gives the one agent (its connection pool). Why: the refresher calls the functions every second.
fn agent() -> &'static ureq::Agent {
    static AGENT: std::sync::OnceLock<ureq::Agent> = std::sync::OnceLock::new();
    AGENT.get_or_init(|| ureq::AgentBuilder::new().timeout(TIMEOUT).build())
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
    let request = agent().request(method, url);
    let outcome = match body {
        Some(json_body) => request.set("Content-Type", "application/json").send_string(&json_body.to_string()),
        None => request.call(),
    };
    match outcome {
        Ok(response) => {
            let text = response.into_string().map_err(|error| error.to_string())?;
            if text.trim().is_empty() {
                return Ok(Value::Null);
            }
            serde_json::from_str(&text).map_err(|error| format!("{url}: not JSON ({error})"))
        }
        Err(ureq::Error::Status(code, r)) => {
            let answer: Value = r.into_string().ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or(Value::Null);
            let why = answer["error"].as_str().or(answer["detail"].as_str()).or(answer["title"].as_str()).unwrap_or("");
            Err(format!("HTTP {code}{}{why}", if why.is_empty() { "" } else { ": " }))
        }
        Err(error) => Err(format!("no answer ({})", short(&error.to_string()))),
    }
}

/// Gives the first words of a transport error. Why: the dot alarm holds a few words, not ureq's whole sentence.
fn short(error: &str) -> String {
    error.rsplit(": ").next().unwrap_or(error).chars().take(40).collect()
}

/// GETs JSON. Why: the reads of the refresher.
pub fn get(url: &str) -> Result<Value, String> {
    call("GET", url, None)
}

/// GETs a text answer (the Prometheus exposition of `/metrics`). Why: the meter reads the metrics, not JSON.
pub fn get_text(url: &str) -> Result<String, String> {
    match agent().get(url).call() {
        Ok(response) => response.into_string().map_err(|error| error.to_string()),
        Err(ureq::Error::Status(code, _)) => Err(format!("HTTP {code}")),
        Err(error) => Err(format!("no answer ({})", short(&error.to_string()))),
    }
}

/// Gives the host of a base address ("http://10.0.0.5:8170" → "10.0.0.5"). Why: the NMOS (Networked Media Open Specifications) Connection API of the same
/// function is on the same host, on the port its /api/v1/info names.
pub fn host(base: &str) -> &str {
    let rest = base.split_once("://").map_or(base, |(_, remainder)| remainder);
    let hostport = rest.split('/').next().unwrap_or(rest);
    if let Some(version_six) = hostport.strip_prefix('[') {
        return version_six.split(']').next().unwrap_or(version_six);
    }
    hostport.rsplit_once(':').map_or(hostport, |(name, _)| name)
}
