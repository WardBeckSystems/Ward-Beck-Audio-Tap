// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The NRC time servers: their names, their addresses, and the test "is this server the NRC's?".
//!
//! Why a separate file: the detection of the NRC is one job. `status()` in lib.rs, the standby probes (standby.rs) and
//! the runtime prompts (fix.rs) use it.

use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::Duration;

/// National Research Council Canada: the official Canadian time servers.
///
/// Why: the clock must follow Canada's official time. The status, the prompts and the standby probes use this list.
pub const NRC_SERVERS: [&str; 2] = ["time.nrc.ca", "time.chu.nrc.ca"];

/// Tells if a server name is an NRC name (it contains "nrc.ca").
///
/// Why: timesyncd gives the server by name. `status()` uses this to set `nrc` and to offer the NRC prompt.
pub fn uses_nrc(server: &str) -> bool {
    server.to_lowercase().contains("nrc.ca")
}

/// The addresses of the NRC servers and the time of the last lookup. The lookup runs again after 10 minutes.
///
/// Why: chrony names its sources by address. Thus the Tap knows the NRC by these addresses and by its own network,
/// 132.246.0.0/16.
static NRC_ADDRS: Mutex<Option<(std::time::Instant, Vec<(String, Vec<String>)>)>> = Mutex::new(None);

/// Gives each NRC server name with its addresses. The result stays in a cache for 600 s.
///
/// Why: `is_nrc` and `nrc_report` compare the addresses of chrony's sources with these. The cache keeps DNS
/// lookups out of each status request.
pub fn nrc_addrs() -> Vec<(String, Vec<String>)> {
    use std::net::ToSocketAddrs;
    let mut g = NRC_ADDRS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, v)) = g.as_ref() {
        if at.elapsed() < Duration::from_secs(600) && v.iter().any(|(_, a)| !a.is_empty()) {
            return v.clone();
        }
    }
    let v: Vec<(String, Vec<String>)> = NRC_SERVERS
        .iter()
        .map(|n| {
            let mut a: Vec<String> = format!("{n}:123").to_socket_addrs().map(|it| it.map(|s| s.ip().to_string()).collect()).unwrap_or_default();
            a.dedup();
            (n.to_string(), a)
        })
        .collect();
    *g = Some((std::time::Instant::now(), v.clone()));
    v
}

/// Tells if a server (a name or an address) is an NRC server.
///
/// Why: chrony gives an address, timesyncd gives a name. This test accepts both, so that `status()` can set
/// `nrc` and `nrc_primary` for each daemon.
pub fn is_nrc(server: &str, addrs: &[(String, Vec<String>)]) -> bool {
    let s = server.split_whitespace().next().unwrap_or("");
    uses_nrc(server) || s.starts_with("132.246.") || addrs.iter().any(|(_, a)| a.iter().any(|x| x == s))
}

/// Gives the NRC servers for the report: each name, its addresses, and if the clock follows it now (`primary`).
///
/// Why: the XTM must show which NRC server is the primary. The user, 2026-12-12: "the NRC should always be the one
/// with the receipts on the time line ... always the primary".
pub(crate) fn nrc_report(server: &str, addrs: &[(String, Vec<String>)]) -> Value {
    let s = server.split_whitespace().next().unwrap_or("");
    Value::Array(addrs.iter().map(|(n, a)| json!({"name": n, "addresses": a, "primary": server.contains(n.as_str()) || a.iter().any(|x| x == s)})).collect())
}
