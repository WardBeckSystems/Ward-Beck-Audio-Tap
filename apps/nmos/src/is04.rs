// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The NMOS IS-04 node discovery: mDNS (avahi-browse), the known nodes, and the Node API of each node.
//!
//! Why a separate file: the IS-04 discovery is one job, apart from the AoIP registries and the loop. lib.rs calls
//! `discover_nmos_nodes` in each round.

use serde_json::{json, Map, Value};
use std::net::{IpAddr, UdpSocket};
use std::time::Duration;

use wbs_common::{now_f64, run_cmd_full, state_lock};
use wbs_plugin::services;
use wbs_pyshim as py;

use crate::reg;

/// Changes the resolved lines of `avahi-browse -r -t -p _nmos-node._tcp` into [{name, host, ip, port}].
/// Why: the discovery finds the NMOS nodes by mDNS. A bad port ends the scan, as in the Python Tap.
pub fn parse_avahi(out: &str) -> Vec<Value> {
    let mut nodes = Vec::new();
    for line in out.lines() {
        let parts: Vec<&str> = line.split(';').collect();
        if parts.len() >= 9 && parts[0] == "=" {
            let Ok(port) = py::parse_int(parts[8]) else { break }; // In Python, a ValueError ended the scan.
            nodes.push(json!({"name": parts[3], "host": parts[6], "ip": parts[7], "port": port}));
        }
    }
    nodes
}

/// Reads JSON from a URL with a time limit of 1.2 s, through the HTTP client of the CBC service.
/// Why: the discovery reads the IS-04 Node API of each node.
fn fetch_json(url: &str) -> Option<Value> {
    let body = services::cbc().get(
        url,
        &[("Accept", "application/json"), ("User-Agent", "Ward-Beck-NMOS-Browser")],
        1.2,
    )
    .ok()?;
    let s = String::from_utf8(body).ok()?;
    serde_json::from_str(&s).ok()
}

/// The Tap's own NMOS nodes: the variable of each port and its default (Discovery, IS-07, IS-12).
const OWN_NODES: [(&str, u16); 3] = [("WBS_NMOS_PORT", 9012), ("WBS_IS07_PORT", 9013), ("WBS_IS12_PORT", 9014)];

/// Gives the ports of the Tap's own NMOS nodes. Why: in a split Tap the nodes are in other processes, but each process
/// has the same environment, so the ports are the same in each.
fn own_ports() -> Vec<u16> {
    OWN_NODES.iter().map(|(var, def)| std::env::var(var).ok().and_then(|p| p.trim().parse().ok()).unwrap_or(*def)).collect()
}

/// Tells if `ip` is an address of this computer. Why: the system binds a socket only to an address that it has.
fn is_this_host(ip: &str) -> bool {
    ip.parse::<IpAddr>().is_ok_and(|a| UdpSocket::bind((a, 0)).is_ok())
}

/// Tells if a found node is one of the Tap's own: one of `ports` on this computer.
///
/// Why: the IS-07 node has a sender for each lamp and key (10,310: 12.5 MB of lists), and it filled /api/nmos and
/// /api/status with the Tap's own tallies (Tap #58). A Tap on another computer has the same ports, and it stays listed.
fn is_own_node(node: &Value, ports: &[u16]) -> bool {
    node["port"].as_u64().is_some_and(|p| ports.iter().any(|o| u64::from(*o) == p)) && is_this_host(node["ip"].as_str().unwrap_or(""))
}

/// Finds the NMOS IS-04 nodes that announce by mDNS, and the known nodes. It reads the Node API of each node and
/// replaces the NMOS registry. The Tap's own nodes are not in it.
///
/// Why: GET /api/nmos and the NMOS service list the nodes with their sources, flows and senders.
pub fn discover_nmos_nodes() {
    let mut discovered = Map::new();

    // 1. Look for _nmos-node._tcp by mDNS.
    let mut nodes_found = match run_cmd_full(&["avahi-browse", "-r", "-t", "-p", "_nmos-node._tcp"], Duration::from_secs(2)) {
        Some((out, 0)) => parse_avahi(&out),
        _ => Vec::new(),
    };

    // 2. Add the known targets on the broadcast subnet.
    let known_targets = [("WBS-32me", "WBS-32me.local", "44.44.44.158", 80)];
    for (name, host, ip, port) in known_targets {
        if !nodes_found.iter().any(|n| n["ip"] == ip) {
            nodes_found.push(json!({"name": name, "host": host, "ip": ip, "port": port}));
        }
    }

    // 3. Leave out the Tap's own nodes, before their lists are read.
    let own = own_ports();
    nodes_found.retain(|n| !is_own_node(n, &own));

    // 4. Ask the IS-04 Node API of each node.
    for node in &nodes_found {
        let ip = node["ip"].as_str().unwrap_or("").to_string();
        let port = node["port"].clone();
        let base_urls = [
            format!("http://{ip}:{port}/x-nmos/v1.0/node"),
            format!("http://{ip}:{port}/x-nmos/node/v1.3"),
            format!("http://{ip}:{port}/x-nmos/node/v1.2"),
        ];
        let mut node_self = None;
        let mut used_base = None;
        for b in &base_urls {
            if let Some(v) = fetch_json(&format!("{b}/self")) {
                node_self = Some(v);
                used_base = Some(b.clone());
                break;
            }
        }
        let (Some(node_self), Some(used_base)) = (node_self, used_base) else { continue };
        if !py::truthy(&node_self) {
            continue;
        }
        let Some(ns) = node_self.as_object() else { continue };

        let mut lists: Vec<Vec<Value>> = Vec::new();
        for ep in ["sources", "flows", "senders"] {
            let mut trg = Vec::new();
            match fetch_json(&format!("{used_base}/{ep}")) {
                Some(Value::Array(a)) => trg.extend(a),
                Some(Value::Object(o)) => trg.extend(o.keys().map(|k| Value::String(k.clone()))),
                _ => {}
            }
            lists.push(trg);
        }
        let mut m = Map::new();
        m.insert("id".into(), ns.get("id").cloned().unwrap_or(Value::Null));
        m.insert("label".into(), ns.get("label").cloned().unwrap_or_else(|| node["name"].clone()));
        m.insert("hostname".into(), ns.get("hostname").cloned().unwrap_or_else(|| node["host"].clone()));
        m.insert("ip".into(), json!(ip));
        m.insert("port".into(), port);
        m.insert("api_base".into(), json!(used_base));
        m.insert("node".into(), node_self.clone());
        m.insert("sources".into(), Value::Array(std::mem::take(&mut lists[0])));
        m.insert("flows".into(), Value::Array(std::mem::take(&mut lists[1])));
        m.insert("senders".into(), Value::Array(std::mem::take(&mut lists[2])));
        m.insert("last_seen".into(), json!(now_f64()));
        discovered.insert(ip, Value::Object(m));
    }

    let _g = state_lock();
    reg().nmos = discovered;
}

/// The unit tests of the avahi parse and of the Tap's own nodes.
#[cfg(test)]
mod tests {
    use super::*;

    /// Checks that a resolved avahi line gives one node.
    #[test]
    fn avahi_lines() {
        let out = "+;eth0;IPv4;WBS-32me;_nmos-node._tcp;local\n\
                   =;eth0;IPv4;WBS-32me;_nmos-node._tcp;local;WBS-32me.local;44.44.44.158;80;\"api_ver=v1.3\"\n";
        let n = parse_avahi(out);
        assert_eq!(py::dumps(&Value::Array(n)), r#"[{"name": "WBS-32me", "host": "WBS-32me.local", "ip": "44.44.44.158", "port": 80}]"#);
    }

    /// Checks that the Tap's own nodes are skipped, and that another node here or another Tap is not.
    #[test]
    fn own_nodes_are_skipped() {
        let own = |ip: &str, port: u16| is_own_node(&json!({"name": "n", "host": "h", "ip": ip, "port": port}), &[9012, 9013, 9014]);
        assert!(own("127.0.0.1", 9012) && own("127.0.0.1", 9013) && own("127.0.0.1", 9014));
        assert!(!own("127.0.0.1", 80), "another NMOS node on this computer");
        // 192.0.2.0/24 is for documents: no computer has it.
        assert!(!own("192.0.2.7", 9013), "a Tap on another computer");
        assert!(!own("", 9013));
    }
}
