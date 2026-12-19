// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The HTTP client to the MXL functions, and their NMOS IS-05 connection API.
//!
//! Why a separate file: talking to a container over HTTP is one job, apart from what the modules ask of it (lib.rs).
//! The Tap never links the functions' code (XTM #185: MIT containers, control over HTTP only). Each call has a short
//! timeout, so that a function that is down cannot hold up a POST of the face for long.

use serde_json::{json, Value};
use std::time::Duration;

/// The time to connect to a function. Why: the functions run on this host or the next; longer is a dead function.
const CONNECT: Duration = Duration::from_millis(800);
/// The time for a whole call. Why: a POST of the face waits for it.
const WHOLE: Duration = Duration::from_secs(3);

/// Gives the HTTP agent of the crate. Why: one agent keeps its connections open between the polls.
pub fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout_connect(CONNECT).timeout(WHOLE).user_agent(concat!("ward-beck-audio-tap/", env!("CARGO_PKG_VERSION"))).build()
}

/// Sends `method` to `base` + `path` with the JSON `body` (None: no body) and gives the JSON reply (Null for an empty
/// reply). Errors: the function's own `error` text with the status, or the transport error.
///
/// Why: every control of the bucket is one such call.
pub fn call(a: &ureq::Agent, method: &str, base: &str, path: &str, body: Option<&Value>) -> Result<Value, String> {
    call_with(a, method, base, path, body, &[])
}

/// `call` with extra request headers (`If-Match` of the ST 2110 gateway's config). Why: one function wants them.
pub fn call_with(a: &ureq::Agent, method: &str, base: &str, path: &str, body: Option<&Value>, headers: &[(&str, &str)]) -> Result<Value, String> {
    let url = format!("{}{}", base.trim_end_matches('/'), path);
    let mut rq = a.request(method, &url);
    for (k, v) in headers {
        rq = rq.set(k, v);
    }
    let r = match body {
        Some(b) => rq.set("Content-Type", "application/json").send_string(&b.to_string()),
        None => rq.call(),
    };
    match r {
        Ok(resp) => {
            let text = resp.into_string().map_err(|e| format!("{url}: {e}"))?;
            Ok(if text.trim().is_empty() { Value::Null } else { serde_json::from_str(&text).unwrap_or(Value::String(text)) })
        }
        Err(ureq::Error::Status(code, resp)) => {
            let text = resp.into_string().unwrap_or_default();
            let why = serde_json::from_str::<Value>(&text).ok().and_then(|v| v["error"].as_str().map(String::from)).unwrap_or(text);
            Err(format!("{method} {path}: {code} {why}").trim().to_string())
        }
        Err(e) => Err(format!("{method} {path}: {e}")),
    }
}

/// GET `path`. Why: the polls.
pub fn get(a: &ureq::Agent, base: &str, path: &str) -> Result<Value, String> {
    call(a, "GET", base, path, None)
}

/// Gives the id of the NMOS receiver on node `node` whose label holds `label` (any case) and whose format ends with
/// `kind` ("video" / "audio"); else the first receiver of that kind.
///
/// Why: the functions make their receivers' ids from their own seed (UUIDv5); the Tap finds them by label, as a
/// controller does, instead of working the UUIDs out.
pub fn receiver_id(a: &ureq::Agent, node: &str, label: &str, kind: &str) -> Result<String, String> {
    let list = get(a, node, "/x-nmos/node/v1.3/receivers")?;
    let rx = list.as_array().ok_or("the node lists no receivers")?;
    let of_kind = |r: &&Value| r["format"].as_str().is_some_and(|f| f.ends_with(kind));
    let want = label.to_lowercase();
    rx.iter()
        .filter(of_kind)
        .find(|r| r["label"].as_str().is_some_and(|l| l.to_lowercase().contains(&want)))
        .or_else(|| rx.iter().find(of_kind))
        .and_then(|r| r["id"].as_str().map(String::from))
        .ok_or_else(|| format!("no {kind} receiver on {node}"))
}

/// Stages SDP `sdp` on receiver `rx` of node `node` and activates it at once (IS-05 `transport_file`). Why: the
/// ST 2110 gateway takes its network source this way; it has no SDP field in its REST.
pub fn connect_sdp(a: &ureq::Agent, node: &str, rx: &str, sdp: &str) -> Result<Value, String> {
    let body = json!({
        "sender_id": null, "master_enable": true, "activation": {"mode": "activate_immediate"},
        "transport_file": {"data": sdp, "type": "application/sdp"},
    });
    call(a, "PATCH", node, &format!("/x-nmos/connection/v1.1/single/receivers/{rx}/staged"), Some(&body))
}

/// Connects receiver `rx` of node `node` to MXL flow `flow` of domain `domain` at once (IS-05, BCP-007-03
/// `urn:x-nmos:transport:mxl`). Why: an MXL function takes its source this way, not over its own REST.
pub fn connect_mxl(a: &ureq::Agent, node: &str, rx: &str, domain: &str, flow: &str) -> Result<Value, String> {
    let body = json!({
        "sender_id": null, "master_enable": true, "activation": {"mode": "activate_immediate"},
        "transport_params": [{"mxl_domain_id": domain, "mxl_flow_id": flow}],
    });
    call(a, "PATCH", node, &format!("/x-nmos/connection/v1.1/single/receivers/{rx}/staged"), Some(&body))
}

/// Finds MXL flow `flow` in the Tap's domain scan (`services::mxl().scan_all_domains()`): its domain id, its label
/// and the audio flow beside it (same domain, the label of the video less "video", else the first audio flow).
///
/// Why: an analyzer needs the video and the audio of one source, and the face picks only the video.
pub fn find_flow(scan: &Value, flow: &str) -> Option<(String, String, Option<String>)> {
    let domains = scan.as_object()?;
    for d in domains.values() {
        let Some(flows) = d["flows"].as_array() else { continue };
        let Some(v) = flows.iter().find(|f| f["flow_id"].as_str() == Some(flow)) else { continue };
        let domain = v["domain_id"].as_str().or_else(|| d["id"].as_str()).unwrap_or_default().to_string();
        let label = v["label"].as_str().unwrap_or(flow).to_string();
        let stem = label.to_lowercase().replace("video", "").trim().to_string();
        let audio: Vec<&Value> = flows.iter().filter(|f| f["media_type"].as_str().is_some_and(|m| m.starts_with("audio/"))).collect();
        let pair = audio
            .iter()
            .find(|f| !stem.is_empty() && f["label"].as_str().is_some_and(|l| l.to_lowercase().starts_with(&stem)))
            .or_else(|| audio.first())
            .and_then(|f| f["flow_id"].as_str().map(String::from));
        return Some((domain, label, pair));
    }
    None
}
