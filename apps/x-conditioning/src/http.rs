// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The small HTTP client that talks to an MXL media function (the mxl-color-corrector, the mxl-frame-rate-converter) in its own container.
//!
//! Why a separate file: CONDITIONING never links the function's code (MIT, its own process); it only sends JSON over HTTP.
//! A short timeout keeps a key press from waiting on a function that is not there.

use serde_json::Value;
use std::time::Duration;

/// How long a request may take. Why: a face waits on the POST; a missing container must fail fast.
const TIMEOUT: Duration = Duration::from_millis(1500);

/// Sends `method` to `url` with an optional JSON `body`; gives the JSON reply (Null for an empty one).
///
/// Why: the corrector takes PATCH /api/v1/channels/{n}/controls, the converter PUT /api/v1/config; both are read with GET. Errors: the function's own `error` text
/// for a 4xx / 5xx, else the transport error.
pub fn send(method: &str, url: &str, body: Option<&Value>) -> Result<Value, String> {
    let agent = ureq::AgentBuilder::new().timeout(TIMEOUT).build();
    let req = agent.request(method, url).set("Content-Type", "application/json");
    let res = match body {
        Some(b) => req.send_string(&b.to_string()),
        None => req.call(),
    };
    match res {
        Ok(r) => {
            let text = r.into_string().map_err(|e| e.to_string())?;
            Ok(if text.trim().is_empty() { Value::Null } else { serde_json::from_str(&text).unwrap_or(Value::String(text)) })
        }
        Err(ureq::Error::Status(code, r)) => {
            let text = r.into_string().unwrap_or_default();
            let msg = serde_json::from_str::<Value>(&text).ok().and_then(|v| v["error"].as_str().map(String::from)).unwrap_or(text);
            Err(format!("HTTP {code}: {msg}"))
        }
        Err(e) => Err(e.to_string()),
    }
}

/// Joins a base address (`http://host:port`, a trailing / allowed) and a path. Why: the user types the base.
pub fn join(base: &str, path: &str) -> String {
    format!("{}{}", base.trim_end_matches('/'), path)
}
