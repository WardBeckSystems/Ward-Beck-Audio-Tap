// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! FABRIC MIRRORS (X742): the mxl-fabrics-agent of this host (github.com/LeeO86/mxl-fabrics-agent, Apache-2.0, its
//! own container, one per host) and its peers. Control only: the agent copies the flows; this reads and sets it.
//!
//! - Rows: this host first (the agent's /api/v1/info), then each peer of /api/v1/peers.
//! - LINK lamp: the peer's control plane `up` and its fabric `link_up` (the reason in `link_error`).
//! - LAG: the largest `lag_ms` of the replications with that peer (/api/v1/replications).
//! - MIRROR: the agent's `MIRROR_MODE` (GET <control_url>/config → config.MIRROR_MODE): EAGER (`eager`) or LAZY
//!   (`on-demand`); the key sets it with PUT <control_url>/config {"MIRROR_MODE": …} on that peer's own agent.
//!
//! Why a file of its own: the agent's API is one job, apart from the X/Y and the salvos.

use crate::is05;
use serde_json::{json, Value};
use std::time::Duration;

/// The agent's default web port (its README: UI, /api/v1, health, metrics). Why: "10.0.0.12" means :8095.
pub const AGENT_PORT: u16 = 8095;

/// Gives the agent's base URL from what was typed: a host, host:port or a URL (lower case, no slash at the end).
///
/// Why: the dot keyboard types capitals and no scheme.
pub fn base(typed: &str) -> String {
    let t = typed.trim().trim_end_matches('/').to_lowercase();
    if t.is_empty() {
        return String::new();
    }
    let t = t.strip_suffix("/api/v1").unwrap_or(&t).to_string();
    let with_scheme = if t.starts_with("http://") || t.starts_with("https://") { t } else { format!("http://{t}") };
    let host_part = with_scheme.split("://").nth(1).unwrap_or("");
    if host_part.contains(':') { with_scheme } else { format!("{with_scheme}:{AGENT_PORT}") }
}

/// Gives the key's word for an agent's mode: EAGER or LAZY. Why: the MIRROR key is one latching key.
pub fn mode_word(m: &str) -> &'static str {
    if m == "on-demand" { "lazy" } else if m == "eager" { "eager" } else { "" }
}

/// Gives the agent's mode for the key's word. Why: LAZY is `on-demand` on the agent.
pub fn agent_mode(word: &str) -> Option<&'static str> {
    match word.to_lowercase().as_str() {
        "eager" => Some("eager"),
        "lazy" | "on-demand" => Some("on-demand"),
        _ => None,
    }
}

/// An agent with short timeouts. Why: a peer that is down must not hold the reader for long.
fn quick() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout_connect(Duration::from_millis(800)).timeout(Duration::from_secs(2)).build()
}

/// Reads one agent's mode, or "". Why: each row's MIRROR key.
fn mode_of(a: &ureq::Agent, api: &str) -> String {
    is05::get_json(a, &format!("{api}/config")).ok().and_then(|v| v["config"]["MIRROR_MODE"].as_str().map(|m| mode_word(m).to_string())).unwrap_or_default()
}

/// Reads the agent at `base` and its peers. Gives {agent, ok, error, rows: [{host_id, me, up, link_up, link_error,
/// lag_ms, replications, mode, api}]}.
///
/// Why: the FABRIC MIRRORS face shows it; the worker of lib.rs calls it while the face is shown.
pub fn read(base: &str) -> Value {
    if base.is_empty() {
        return json!({ "agent": base, "ok": false, "error": "NO AGENT SET", "rows": [] });
    }
    let a = quick();
    let api = format!("{base}/api/v1");
    let info = match is05::get_json(&a, &format!("{api}/info")) {
        Ok(v) => v,
        Err(e) => return json!({ "agent": base, "ok": false, "error": e, "rows": [] }),
    };
    let peers = is05::get_json(&a, &format!("{api}/peers")).unwrap_or(Value::Null);
    let reps = is05::get_json(&a, &format!("{api}/replications")).unwrap_or(Value::Null);
    let reps: Vec<Value> = reps.as_array().cloned().unwrap_or_default();
    let lag = |peer: &str| reps.iter().filter(|r| r["peer"].as_str() == Some(peer)).filter_map(|r| r["lag_ms"].as_f64()).fold(None, |m: Option<f64>, x| Some(m.map_or(x, |m| m.max(x))));
    let count = |peer: &str| reps.iter().filter(|r| r["peer"].as_str() == Some(peer)).count();
    let me = info["host_id"].as_str().unwrap_or("THIS HOST").to_string();
    let worst = reps.iter().filter_map(|r| r["lag_ms"].as_f64()).fold(None, |m: Option<f64>, x| Some(m.map_or(x, |m| m.max(x))));
    let mut rows = vec![json!({
        "host_id": me, "me": true, "up": true, "link_up": true, "link_error": "", "lag_ms": worst,
        "replications": reps.len(), "mode": mode_of(&a, &api), "api": api,
    })];
    for p in peers.as_array().into_iter().flatten() {
        let host = p["host_id"].as_str().unwrap_or("").to_string();
        let ctl = p["control_url"].as_str().unwrap_or("").trim_end_matches('/').to_string();
        rows.push(json!({
            "host_id": host, "me": false,
            "up": p["up"].as_bool().unwrap_or(false), "link_up": p["link_up"].as_bool().unwrap_or(false),
            "link_error": p["link_error"].as_str().or(p["error"].as_str()).unwrap_or(""),
            "lag_ms": lag(&host), "replications": count(&host),
            "mode": if ctl.is_empty() { String::new() } else { mode_of(&a, &ctl) }, "api": ctl,
        }));
    }
    json!({ "agent": base, "ok": true, "error": null, "rows": rows })
}

/// Sets an agent's mirror mode: PUT <api>/config {"MIRROR_MODE": "eager" | "on-demand"}. Why: the MIRROR key.
pub fn set_mode(api: &str, word: &str) -> Result<Value, String> {
    let mode = agent_mode(word).ok_or("mode is EAGER or LAZY")?;
    if api.is_empty() {
        return Err("this peer has no control URL".into());
    }
    let a = is05::agent();
    match a.put(&format!("{api}/config")).set("Content-Type", "application/json").send_string(&json!({ "MIRROR_MODE": mode }).to_string()) {
        Ok(r) => Ok(r.into_string().ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null)),
        Err(ureq::Error::Status(c, r)) => Err(format!("HTTP {c}: {}", r.into_string().unwrap_or_default().chars().take(160).collect::<String>())),
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bases_and_modes() {
        assert_eq!(base("10.0.0.12"), "http://10.0.0.12:8095");
        assert_eq!(base("NODE-B:9000"), "http://node-b:9000");
        assert_eq!(base("http://h:8095/api/v1/"), "http://h:8095");
        assert_eq!(base(""), "");
        assert_eq!(mode_word("on-demand"), "lazy");
        assert_eq!(agent_mode("LAZY"), Some("on-demand"));
        assert_eq!(agent_mode("eager"), Some("eager"));
        assert_eq!(agent_mode("sometimes"), None);
    }
}
