// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The NMOS (Networked Media Open Specifications) IS-04 node discovery: mDNS (avahi-browse), and the Node API (Application Programming Interface) of each node.
//!
//! Why a separate file: the IS-04 discovery is one job, apart from the AoIP registries and the loop. lib.rs calls
//! `discover_nmos_nodes` in each round.

use serde_json::{json, Map, Value};
use std::net::{IpAddr, UdpSocket};
use std::time::Duration;

use wbs_common::{now_seconds, run_command_full, state_lock};
use wbs_plugin::services;

use crate::registries;

/// Changes the resolved lines of `avahi-browse -r -t -p _nmos-node._tcp` into [{name, host, ip, port}].
/// Why: the discovery finds the NMOS nodes by mDNS. A line with a bad port is left out.
pub fn parse_avahi(out: &str) -> Vec<Value> {
    let mut nodes = Vec::new();
    for line in out.lines() {
        let parts: Vec<&str> = line.split(';').collect();
        if parts.len() >= 9 && parts[0] == "=" {
            let Ok(port) = parts[8].trim().parse::<u16>() else { continue };
            nodes.push(json!({"name": parts[3], "host": parts[6], "ip": parts[7], "port": port}));
        }
    }
    nodes
}

/// Reads JSON (JavaScript Object Notation) from a URL (Uniform Resource Locator) with a time limit of 1.2 s, through the HTTP (HyperText Transfer Protocol) client of the CBC (Canadian Broadcasting Corporation) service.
/// Why: the discovery reads the IS-04 Node API of each node.
fn fetch_json(url: &str) -> Option<Value> {
    let body = services::cbc().get(
        url,
        &[("Accept", "application/json"), ("User-Agent", "Ward-Beck-NMOS-Browser")],
        1.2,
    )
    .ok()?;
    let text = String::from_utf8(body).ok()?;
    serde_json::from_str(&text).ok()
}

/// The Tap's own NMOS nodes: the variable of each port and its default (Discovery, IS-07, IS-12).
const OWN_NODES: [(&str, u16); 3] = [("WBS_NMOS_PORT", 9012), ("WBS_IS07_PORT", 9013), ("WBS_IS12_PORT", 9014)];

/// Gives the ports of the Tap's own NMOS nodes. Why: in a split Tap the nodes are in other processes, but each process
/// has the same environment, so the ports are the same in each.
fn own_ports() -> Vec<u16> {
    OWN_NODES.iter().map(|(variable_name, default_port)| std::env::var(variable_name).ok().and_then(|port_text| port_text.trim().parse().ok()).unwrap_or(*default_port)).collect()
}

/// Tells if `ip` is an address of this computer. Why: the system binds a socket only to an address that it has.
fn is_this_host(ip: &str) -> bool {
    ip.parse::<IpAddr>().is_ok_and(|address| UdpSocket::bind((address, 0)).is_ok())
}

/// Tells if a found node is one of the Tap's own: one of `ports` on this computer.
///
/// Why: the IS-07 node has a sender for each lamp and key (10,310: 12.5 MB of lists), and it filled /api/nmos and
/// /api/status with the Tap's own tallies (Tap #58). A Tap on another computer has the same ports, and it stays listed.
fn is_own_node(node: &Value, ports: &[u16]) -> bool {
    node["port"].as_u64().is_some_and(|port| ports.iter().any(|own_port| u64::from(*own_port) == port)) && is_this_host(node["ip"].as_str().unwrap_or(""))
}

/// Tells if an IS-04 node resource has a clock that is referenced to PTP. Why: see discover_nmos_nodes.
fn follows_ptp(node: &Value) -> bool {
    node["clocks"].as_array().is_some_and(|clocks| clocks.iter().any(|clock| clock["ref_type"] == "ptp"))
}

/// Gives the nodes in `answer`, the output and the exit code of avahi-browse, less the Tap's own nodes (`own`: their
/// ports). No node is built in: with no answer there is none.
fn nodes_heard(answer: Option<(String, i32)>, own: &[u16]) -> Vec<Value> {
    let mut nodes = answer.filter(|(_, code)| *code == 0).map(|(output, _)| parse_avahi(&output)).unwrap_or_default();
    nodes.retain(|found| !is_own_node(found, own));
    nodes
}

/// Finds the NMOS IS-04 nodes that announce by mDNS. It reads the Node API of each node and
/// replaces the NMOS registry. The Tap's own nodes are not in it.
///
/// Why: GET /api/nmos and the NMOS service list the nodes with their sources, flows and senders.
pub fn discover_nmos_nodes() {
    let mut discovered = Map::new();

    // 1. Look for _nmos-node._tcp by mDNS.
    // (Windows has no avahi-browse: it would only log the same missing-tool error each time.)
    let nodes_found = nodes_heard(run_command_full(&["avahi-browse", "-r", "-t", "-p", "_nmos-node._tcp"], Duration::from_secs(2)).filter(|_| !cfg!(windows)), &own_ports());

    // 2. Ask the IS-04 Node API of each node.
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
        for base_url in &base_urls {
            if let Some(answer) = fetch_json(&format!("{base_url}/self")) {
                node_self = Some(answer);
                used_base = Some(base_url.clone());
                break;
            }
        }
        let (Some(node_self), Some(used_base)) = (node_self, used_base) else { continue };
        if !wbs_values::is_switched_on(&node_self) {
            continue;
        }
        let Some(node_object) = node_self.as_object() else { continue };

        let mut lists: Vec<Vec<Value>> = Vec::new();
        for resource in ["sources", "flows", "senders"] {
            let mut entries = Vec::new();
            match fetch_json(&format!("{used_base}/{resource}")) {
                Some(Value::Array(array)) => entries.extend(array),
                Some(Value::Object(object)) => entries.extend(object.keys().map(|key| Value::String(key.clone()))),
                _ => {}
            }
            lists.push(entries);
        }
        let mut record = Map::new();
        record.insert("id".into(), node_object.get("id").cloned().unwrap_or(Value::Null));
        record.insert("label".into(), node_object.get("label").cloned().unwrap_or_else(|| node["name"].clone()));
        record.insert("hostname".into(), node_object.get("hostname").cloned().unwrap_or_else(|| node["host"].clone()));
        record.insert("ip".into(), json!(ip));
        record.insert("port".into(), port);
        record.insert("api_base".into(), json!(used_base));
        record.insert("node".into(), node_self.clone());
        record.insert("sources".into(), Value::Array(std::mem::take(&mut lists[0])));
        record.insert("flows".into(), Value::Array(std::mem::take(&mut lists[1])));
        record.insert("senders".into(), Value::Array(std::mem::take(&mut lists[2])));
        record.insert("last_seen".into(), json!(now_seconds()));
        // Several nodes can share one address (a Tap has one for Discovery, one for IS-07 and one for IS-12). Keep the
        // one that tells its PTP (Precision Time Protocol) reference.
        if discovered.get(&ip).is_some_and(|kept| follows_ptp(&kept["node"])) && !follows_ptp(&record["node"]) {
            continue;
        }
        discovered.insert(ip, Value::Object(record));
    }

    let _state_guard = state_lock();
    registries().nmos = discovered;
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
        let nodes = parse_avahi(out);
        assert_eq!(Value::Array(nodes).to_string(), r#"[{"name":"WBS-32me","host":"WBS-32me.local","ip":"44.44.44.158","port":80}]"#);
    }

    /// Checks that only a node that was heard is asked. Why: a built-in address was asked in every house, each 5 seconds.
    #[test]
    fn no_node_is_built_in() {
        let line = |ip: &str, port: u16| format!("=;eth0;IPv4;NODE;_nmos-node._tcp;local;node.local;{ip};{port};\n");
        assert!(nodes_heard(None, &[]).is_empty() && nodes_heard(Some((String::new(), 0)), &[]).is_empty());
        assert!(nodes_heard(Some((line("192.0.2.7", 80), 1)), &[]).is_empty(), "avahi-browse failed");
        let heard = nodes_heard(Some((line("192.0.2.7", 80) + &line("127.0.0.1", 9012), 0)), &[9012]);
        assert_eq!(heard.iter().map(|node| node["ip"].as_str().unwrap()).collect::<Vec<_>>(), ["192.0.2.7"]);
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
