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
//! Why a file of its own: the agent's API (Application Programming Interface) is one job, apart from the X/Y and the salvos.

use crate::is05;
use serde::Deserialize;
use serde_json::{json, Value};
use std::time::{Duration, Instant};

/// The agent's default web port (its README: UI (User Interface), /api/v1, health, metrics). Why: "10.0.0.12" means :8095.
pub const AGENT_PORT: u16 = 8095;

/// The most peers shown, and how long their modes are asked for in all. Why: each peer is one more request, to a host
/// that the agent names.
const MOST_PEERS: usize = 64;
const LONGEST_READ: Duration = Duration::from_secs(8);

/// Gives the agent's base URL (Uniform Resource Locator) from what was typed: a host, host:port or a URL (lower case, no slash at the end).
///
/// Why: the dot keyboard types capitals and no scheme.
pub fn base(typed: &str) -> String {
    let address = typed.trim().trim_end_matches('/').to_lowercase();
    if address.is_empty() {
        return String::new();
    }
    let address = address.strip_suffix("/api/v1").unwrap_or(&address).to_string();
    let with_scheme = if address.starts_with("http://") || address.starts_with("https://") { address } else { format!("http://{address}") };
    let host_part = with_scheme.split("://").nth(1).unwrap_or("");
    if host_part.contains(':') { with_scheme } else { format!("{with_scheme}:{AGENT_PORT}") }
}

/// Gives the key's word for an agent's mode: EAGER or LAZY. Why: the MIRROR key is one latching key.
pub fn mode_word(mode: &str) -> &'static str {
    if mode == "on-demand" { "lazy" } else if mode == "eager" { "eager" } else { "" }
}

/// Gives the agent's mode for the key's word. Why: LAZY is `on-demand` on the agent.
pub fn agent_mode(word: &str) -> Option<&'static str> {
    match word.to_lowercase().as_str() {
        "eager" => Some("eager"),
        "lazy" | "on-demand" => Some("on-demand"),
        _ => None,
    }
}

/// GET /api/v1/info: the part read here. Why: the row of this host.
#[derive(Deserialize)]
pub struct Information {
    pub host_id: String,
}

/// One row of GET /api/v1/peers: the part read here. Why: the LINK lamp and the key of a peer.
#[derive(Deserialize)]
pub struct Peer {
    pub host_id: String,
    #[serde(default)]
    pub control_url: String,
    /// the control plane answers
    pub up: bool,
    /// the fabric interface has carrier
    pub link_up: bool,
    #[serde(default)]
    pub link_error: String,
    /// why the control plane does not answer
    #[serde(default)]
    pub error: String,
}

/// One row of GET /api/v1/replications: the part read here. Why: the LAG readout.
#[derive(Deserialize)]
pub struct Replication {
    pub peer: String,
    #[serde(rename = "lag_ms")]
    pub lag_milliseconds: f64,
}

/// An agent with short timeouts. Why: a peer that is down must not hold the reader for long.
fn quick() -> ureq::Agent {
    ureq::AgentBuilder::new().timeout_connect(Duration::from_millis(800)).timeout(Duration::from_secs(2)).build()
}

/// Reads one reply of the agent into its type. Why: a reply of another shape is an error on the face, not a blank row.
fn typed<Reply: serde::de::DeserializeOwned>(agent_client: &ureq::Agent, url: &str) -> Result<Reply, String> {
    serde_json::from_value(is05::get_json(agent_client, url)?).map_err(|error| format!("THE AGENT'S REPLY IS NOT AS EXPECTED: {error}"))
}

/// Gives the largest lag of the replications with `peer` (all of them when None). Why: the LAG readout.
fn worst_lag(replications: &[Replication], peer: Option<&str>) -> Option<f64> {
    replications.iter().filter(|replication| peer.is_none_or(|host| replication.peer == host)).map(|replication| replication.lag_milliseconds).reduce(f64::max)
}

/// Reads one agent's mode, or "". Why: each row's MIRROR key.
fn mode_of(agent_client: &ureq::Agent, api: &str) -> String {
    is05::get_json(agent_client, &format!("{api}/config")).ok().and_then(|reply| reply["config"]["MIRROR_MODE"].as_str().map(|mode| mode_word(mode).to_string())).unwrap_or_default()
}

/// Reads the agent at `base` and its peers. Gives {agent, ok, error, rows: [{host_id, me, up, link_up, link_error,
/// lag_ms, replications, mode, api}]}.
///
/// Why: the FABRIC MIRRORS face shows it; the worker of lib.rs calls it while the face is shown.
pub fn read(base: &str) -> Value {
    if base.is_empty() {
        return json!({ "agent": base, "ok": false, "error": "NO AGENT SET", "rows": [] });
    }
    let agent_client = quick();
    let api = format!("{base}/api/v1");
    let failed = |error: String| json!({ "agent": base, "ok": false, "error": error, "rows": [] });
    let information: Information = match typed(&agent_client, &format!("{api}/info")) {
        Ok(value) => value,
        Err(error) => return failed(error),
    };
    let peers: Vec<Peer> = match typed(&agent_client, &format!("{api}/peers")) {
        Ok(value) => value,
        Err(error) => return failed(error),
    };
    let replications: Vec<Replication> = match typed(&agent_client, &format!("{api}/replications")) {
        Ok(value) => value,
        Err(error) => return failed(error),
    };
    let mut rows = vec![json!({
        "host_id": information.host_id, "me": true, "up": true, "link_up": true, "link_error": "",
        "lag_ms": worst_lag(&replications, None), "replications": replications.len(), "mode": mode_of(&agent_client, &api), "api": api,
    })];
    let started = Instant::now();
    for peer in peers.into_iter().take(MOST_PEERS) {
        let control = peer.control_url.trim_end_matches('/');
        let ask = !control.is_empty() && started.elapsed() < LONGEST_READ;
        rows.push(json!({
            "host_id": peer.host_id, "me": false, "up": peer.up, "link_up": peer.link_up,
            "link_error": if peer.link_error.is_empty() { &peer.error } else { &peer.link_error },
            "lag_ms": worst_lag(&replications, Some(&peer.host_id)),
            "replications": replications.iter().filter(|replication| replication.peer == peer.host_id).count(),
            "mode": if ask { mode_of(&agent_client, control) } else { String::new() }, "api": control,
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
    let agent_client = is05::agent();
    match agent_client.put(&format!("{api}/config")).set("Content-Type", "application/json").send_string(&json!({ "MIRROR_MODE": mode }).to_string()) {
        Ok(reply) => Ok(reply.into_string().ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or(Value::Null)),
        Err(ureq::Error::Status(code, reply)) => Err(format!("HTTP {code}: {}", reply.into_string().unwrap_or_default().chars().take(160).collect::<String>())),
        Err(error) => Err(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The replies of a running mxl-fabrics-agent 1.7.6 (two agents, one replication) read into the types.
    #[test]
    fn replies_of_a_running_agent() {
        let information: Information = serde_json::from_str(r#"{"boot_id":"36489beb-1f36-4a99-aecd-5839859c4c68","host_id":"node-b","libfabric_version":"2.3.1","mxl_root_tmpfs":true,"mxl_version":"release\/v1.1 218ddaa0a08c12ffe75fc475ae65aa3d9eef16d7","providers":[],"tai_offset_seconds":37,"version":"1.7.6"}"#).unwrap();
        assert_eq!(information.host_id, "node-b");
        let peers: Vec<Peer> = serde_json::from_str(r#"[{"boot_id":"87b49d4c-de44-419f-abd6-5782e0e75b84","control_url":"http:\/\/172.29.77.11:8095\/api\/v1","error":"","fabric_interface":"eth0","host_id":"node-a","link_error":"","link_up":true,"local_fabric_addr":"172.29.77.12","provider":"tcp","remote_fabric_addr":"172.29.77.11","up":true}]"#).unwrap();
        assert!(peers[0].up && peers[0].link_up && peers[0].control_url.ends_with("/api/v1"));
        let replications: Vec<Replication> = serde_json::from_str(r#"[{"bytes":12267520,"domain_id":"","errors":0,"fallback":false,"flow_id":"11111111-1111-4111-8111-111111111111","grains":2995,"head_index":44951368373,"lag_grains":0,"lag_ms":0,"last_error":"","origin_gaps":0,"peer":"node-a","provider":"tcp","replication_id":"node-a\/aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa\/11111111-1111-4111-8111-111111111111","restarts":0,"role":"destination","state":"active"}]"#).unwrap();
        assert_eq!(worst_lag(&replications, Some("node-a")), Some(0.0));
        assert_eq!(worst_lag(&replications, Some("node-c")), None);
    }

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
