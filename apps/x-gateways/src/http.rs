// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The HTTP (HyperText Transfer Protocol) client to the MXL (Media eXchange Layer) functions, and their NMOS (Networked Media Open Specifications) IS-05 connection API (Application Programming Interface).
//!
//! Why a separate file: talking to a container over HTTP is one job, apart from what the modules ask of it (lib.rs).
//! The Tap never links the functions' code (XTM (Ward-Beck XTM console) #185: MIT containers, control over HTTP only). Each call has a short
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

/// Sends `method` to `base` + `path` with the JSON (JavaScript Object Notation) `body` (None: no body) and gives the JSON reply (Null for an empty
/// reply). Errors: the function's own `error` text with the status, or the transport error.
///
/// Why: every control of the bucket is one such call.
pub fn call(agent: &ureq::Agent, method: &str, base: &str, path: &str, body: Option<&Value>) -> Result<Value, String> {
    call_with(agent, method, base, path, body, &[])
}

/// `call` with extra request headers (`If-Match` of the ST 2110 gateway's configuration). Why: one function wants them.
pub fn call_with(agent: &ureq::Agent, method: &str, base: &str, path: &str, body: Option<&Value>, headers: &[(&str, &str)]) -> Result<Value, String> {
    let url = format!("{}{}", base.trim_end_matches('/'), path);
    let mut request = agent.request(method, &url);
    for (key, value) in headers {
        request = request.set(key, value);
    }
    let response = match body {
        Some(body_value) => request.set("Content-Type", "application/json").send_string(&body_value.to_string()),
        None => request.call(),
    };
    match response {
        Ok(ok_response) => {
            let text = ok_response.into_string().map_err(|error| format!("{url}: {error}"))?;
            Ok(if text.trim().is_empty() { Value::Null } else { serde_json::from_str(&text).unwrap_or(Value::String(text)) })
        }
        Err(ureq::Error::Status(code, resp)) => {
            let text = resp.into_string().unwrap_or_default();
            let why = serde_json::from_str::<Value>(&text).ok().and_then(|value| reason(&value)).unwrap_or(text);
            Err(format!("{method} {path}: {code} {why}").trim().to_string())
        }
        Err(error) => Err(format!("{method} {path}: {error}")),
    }
}

/// GET `path`. Why: the polls.
pub fn get(agent: &ureq::Agent, base: &str, path: &str) -> Result<Value, String> {
    call(agent, "GET", base, path, None)
}

/// Gives the id of the NMOS receiver on node `node` whose label holds `label` (any case) and whose format ends with
/// `kind` ("video" / "audio"); else the first receiver of that kind.
///
/// Why: the functions make their receivers' ids from their own seed (UUIDv5); the Tap finds them by label, as a
/// controller does, instead of working the UUIDs out.
pub fn receiver_id(agent: &ureq::Agent, node: &str, label: &str, kind: &str) -> Result<String, String> {
    let list = get(agent, node, "/x-nmos/node/v1.3/receivers")?;
    let receivers = list.as_array().ok_or("the node lists no receivers")?;
    let of_kind = |receiver: &&Value| receiver["format"].as_str().is_some_and(|format| format.ends_with(kind));
    let want = label.to_lowercase();
    receivers.iter()
        .filter(of_kind)
        .find(|receiver| receiver["label"].as_str().is_some_and(|label| label.to_lowercase().contains(&want)))
        .or_else(|| receivers.iter().find(of_kind))
        .and_then(|receiver| receiver["id"].as_str().map(String::from))
        .ok_or_else(|| format!("no {kind} receiver on {node}"))
}

/// Stages SDP (Session Description Protocol) `sdp` on receiver `receiver` of node `node` and activates it at once (IS-05 `transport_file`). Why: the
/// ST 2110 gateway takes its network source this way; it has no SDP field in its REST.
pub fn connect_sdp(agent: &ureq::Agent, node: &str, receiver: &str, sdp: &str) -> Result<Value, String> {
    let body = json!({
        "sender_id": null, "master_enable": true, "activation": {"mode": "activate_immediate"},
        "transport_file": {"data": sdp, "type": "application/sdp"},
    });
    call(agent, "PATCH", node, &format!("/x-nmos/connection/v1.1/single/receivers/{receiver}/staged"), Some(&body))
}

/// Connects receiver `receiver` of node `node` to MXL flow `flow` of domain `domain` at once (IS-05, BCP-007-03
/// `urn:x-nmos:transport:mxl`). Why: an MXL function takes its source this way, not over its own REST.
pub fn connect_mxl(agent: &ureq::Agent, node: &str, receiver: &str, domain: &str, flow: &str) -> Result<Value, String> {
    let body = json!({
        "sender_id": null, "master_enable": true, "activation": {"mode": "activate_immediate"},
        "transport_params": [{"mxl_domain_id": domain, "mxl_flow_id": flow}],
    });
    call(agent, "PATCH", node, &format!("/x-nmos/connection/v1.2/single/receivers/{receiver}/staged"), Some(&body))
}

/// Gives the most telling words of an error answer: IS-05 puts them in `debug`, the ST 2110 gateway's validation in
/// `details`, the others in `error`.
fn reason(answer: &Value) -> Option<String> {
    ["/debug", "/details/0/message", "/error"].iter().find_map(|pointer| answer.pointer(pointer).and_then(Value::as_str).map(String::from))
}

/// Finds MXL flow `flow` in the Tap's domain scan (`services::mxl().scan_all_domains()`): its domain id, its label
/// and the audio flow beside it (same domain, the label of the video less "video", else the first audio flow).
///
/// Why: an analyzer needs the video and the audio of one source, and the face picks only the video.
pub fn find_flow(scan: &Value, flow: &str) -> Option<(String, String, Option<String>)> {
    let domains = scan.as_object()?;
    for domain in domains.values() {
        let Some(flows) = domain["flows"].as_array() else { continue };
        let Some(found) = flows.iter().find(|flow_entry| flow_entry["flow_id"].as_str() == Some(flow)) else { continue };
        let domain = found["domain_id"].as_str().or_else(|| domain["id"].as_str()).unwrap_or_default().to_string();
        let label = found["label"].as_str().unwrap_or(flow).to_string();
        let stem = label.to_lowercase().replace("video", "").trim().to_string();
        let audio: Vec<&Value> = flows.iter().filter(|flow_entry| flow_entry["media_type"].as_str().is_some_and(|media_type| media_type.starts_with("audio/"))).collect();
        let pair = audio
            .iter()
            .find(|flow_entry| !stem.is_empty() && flow_entry["label"].as_str().is_some_and(|label| label.to_lowercase().starts_with(&stem)))
            .or_else(|| audio.first())
            .and_then(|flow_entry| flow_entry["flow_id"].as_str().map(String::from));
        return Some((domain, label, pair));
    }
    None
}
