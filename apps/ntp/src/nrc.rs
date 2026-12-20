// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The NRC (National Research Council Canada time service) time servers: their names, their addresses, and the test "is this server the NRC's?".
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
static NRC_ADDRESSES: Mutex<Option<(std::time::Instant, Vec<(String, Vec<String>)>)>> = Mutex::new(None);

/// Gives each NRC server name with its addresses. The result stays in a cache for 600 s.
///
/// Why: `is_nrc` and `nrc_report` compare the addresses of chrony's sources with these. The cache keeps DNS (Domain Name System)
/// lookups out of each status request.
pub fn nrc_addresses() -> Vec<(String, Vec<String>)> {
    use std::net::ToSocketAddrs;
    let mut cache = NRC_ADDRESSES.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((looked_up_at, addresses)) = cache.as_ref() {
        if looked_up_at.elapsed() < Duration::from_secs(600) && addresses.iter().any(|(_, server_addresses)| !server_addresses.is_empty()) {
            return addresses.clone();
        }
    }
    let addresses: Vec<(String, Vec<String>)> = NRC_SERVERS
        .iter()
        .map(|server_name| {
            let mut server_addresses: Vec<String> = format!("{server_name}:123").to_socket_addrs().map(|resolved| resolved.map(|socket_address| socket_address.ip().to_string()).collect()).unwrap_or_default();
            server_addresses.dedup();
            (server_name.to_string(), server_addresses)
        })
        .collect();
    *cache = Some((std::time::Instant::now(), addresses.clone()));
    addresses
}

/// Tells if a server (a name or an address) is an NRC server.
///
/// Why: chrony gives an address, timesyncd gives a name. This test accepts both, so that `status()` can set
/// `nrc` and `nrc_primary` for each daemon.
pub fn is_nrc(server: &str, addresses: &[(String, Vec<String>)]) -> bool {
    let first_word = server.split_whitespace().next().unwrap_or("");
    uses_nrc(server) || first_word.starts_with("132.246.") || addresses.iter().any(|(_, server_addresses)| server_addresses.iter().any(|address| address == first_word))
}

/// Gives the NRC servers for the report: each name, its addresses, and if the clock follows it now (`primary`).
///
/// Why: the XTM (Ward-Beck XTM console) must show which NRC server is the primary. The user, 2026-12-12: "the NRC should always be the one
/// with the receipts on the time line ... always the primary".
pub(crate) fn nrc_report(server: &str, addresses: &[(String, Vec<String>)]) -> Value {
    let first_word = server.split_whitespace().next().unwrap_or("");
    Value::Array(addresses.iter().map(|(name, server_addresses)| json!({"name": name, "addresses": server_addresses, "primary": server.contains(name.as_str()) || server_addresses.iter().any(|address| address == first_word)})).collect())
}
