// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The registrar of the NMOS (Networked Media Open Specifications) node: it finds the registries on Bonjour, registers the node with the best one and
//! heartbeats. With no registry, it advertises the node peer to peer.
//!
//! Why a separate file: the registration is one job, apart from the node's API (Application Programming Interface) (nmos.rs).
//! Registered mode: when a registry announces itself (_nmos-register._tcp, api_ver v1.3, http), the node registers
//! there (node, device, sources, flows, senders, in that order). It sends a heartbeat each 5 s (a 404 registers all
//! again), posts again what changed, deletes what went, and does not advertise itself.
//! Peer-to-peer mode: there is no registry, so the node is advertised as _nmos-node._tcp. AMWA (Advanced Media Workflow Association) nmos-testing
//! (IS-04-01) checked both modes. nmos.rs starts `registrar` and `browse_registries`; lib.rs calls `advertise`.

use super::{console, host, node_id, receivers, resources, serving, Console, ReceiverDevice, HEARTBEAT, NODE_MDNS, NODE_TYPE, REGISTERED};
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// A registry heard on Bonjour: its URL (Uniform Resource Locator) and its priority. Why: the registrar tries the registries by priority.
#[derive(Clone, Debug)]
struct Registry {
    url: String,
    priority: i64,
}

/// Gives the registries heard now, by Bonjour full name. Why: the browsers write the list and the registrar reads it.
fn registries() -> &'static Mutex<HashMap<String, Registry>> {
    static REGISTRIES: OnceLock<Mutex<HashMap<String, Registry>>> = OnceLock::new();
    REGISTRIES.get_or_init(|| Mutex::new(HashMap::new()))
}

/// The most registries that are kept. Why: any host on the network can announce them, and a site has one or two.
const MOST_REGISTRIES: usize = 64;

/// Keeps a registry that was heard. With MOST_REGISTRIES of them, one with a worse priority makes place for it.
///
/// Why: the registrar takes the registry with the lowest priority number, so a flood of others must not keep it out.
fn keep(heard: &mut HashMap<String, Registry>, full_name: String, registry: Registry) {
    if heard.len() >= MOST_REGISTRIES && !heard.contains_key(&full_name) {
        let worst = heard.iter().max_by_key(|(_, known)| known.priority).map(|(name, known)| (name.clone(), known.priority));
        match worst {
            Some((name, priority)) if priority > registry.priority => heard.remove(&name),
            _ => return,
        };
    }
    heard.insert(full_name, registry);
}

/// Browses one registry type and keeps the list of registries (v1.3 and http only).
///
/// Why: the registrar must know each registry on the network, and when one goes away.
pub(super) fn browse_registries(service_type: &'static str) {
    // Local only: no browse (Tap #9).
    if !wbs_common::profile::receive() {
        return;
    }
    let Some(daemon) = crate::mdns() else { return };
    let Ok(events) = daemon.browse(service_type) else { return };
    while let Ok(event) = events.recv() {
        match event {
            mdns_sd::ServiceEvent::ServiceResolved(info) => {
                let get = |key: &str| info.get_property_val_str(key).map(|value| value.to_string());
                let speaks_version_1_3 = get("api_ver").map(|value| value.split(',').any(|version| version.trim() == "v1.3")).unwrap_or(false);
                let http = get("api_proto").map(|value| value == "http").unwrap_or(true);
                let Some(ip) = info.get_addresses_v4().into_iter().find(|address| !address.is_loopback()).or_else(|| info.get_addresses_v4().into_iter().next()) else { continue };
                if !(speaks_version_1_3 && http) {
                    continue;
                }
                let priority = get("pri").and_then(|text| text.parse().ok()).unwrap_or(100);
                let url = format!("http://{ip}:{}", info.get_port());
                wbs_log::information("Discovery", &format!("NMOS registry found: {url} (pri {priority})"));
                keep(&mut registries().lock().unwrap(), info.get_fullname().to_string(), Registry { url, priority });
            }
            mdns_sd::ServiceEvent::ServiceRemoved(_, full) => {
                registries().lock().unwrap().remove(&full);
            }
            _ => {}
        }
    }
}

/// Tells if a registry was heard that did not fail yet.
///
/// Why: when all of them failed, the list starts again from its top. Without a wait, the registrar then asked registries
/// that are off as fast as it could, for as long as they were announced.
fn another_is_left(heard: &HashMap<String, Registry>, failed: &HashMap<String, Instant>) -> bool {
    heard.values().any(|registry| !failed.contains_key(&registry.url))
}

/// Registers the node with the best registry heard, keeps the registry in step and sends the heartbeats. With no
/// registry, it advertises the node peer to peer.
///
/// Why: IS-04 controllers find the node through a registry, or by Bonjour when there is none. When nothing is on
/// NMOS, or the Tap stops or is quiet, the node leaves the registry.
pub(super) fn registrar() {
    let agent = ureq::AgentBuilder::new().timeout(Duration::from_secs(3)).build();
    // id -> (type, version), as registered.
    let mut sent: HashMap<String, (&'static str, String)> = HashMap::new();
    let mut current: Option<String> = None;
    let mut failed: HashMap<String, Instant> = HashMap::new();
    let mut last_heartbeat = Instant::now() - HEARTBEAT;
    // Peer to peer only after some time with no registry (a registry can be slow to answer).
    let mut no_registry_since: Option<Instant> = None;
    let order = |resource_type: &str| ["receiver", "sender", "flow", "source", "device", "node"].iter().position(|entry| *entry == resource_type).unwrap_or(9);
    let mut retry_now = false;
    // The console and the receivers, as last built, and when, and the wrapped streams they were built with.
    // Why: both walk every MXL (Media eXchange Layer) flow and the router; built each 500 milliseconds they took about 14 % of one core on an idle
    // Tap (Ward-Beck-Audio-Tap#38). They are built again when the wrapped streams change, after a failed pass, and
    // once each HEARTBEAT, so a change reaches the registry within one heartbeat.
    let mut built: Option<(Console, ReceiverDevice)> = None;
    // The resources of `built`, made when a registry wants them. Why: 400 flows as JSON (JavaScript Object Notation), each 500 milliseconds, for nothing new.
    let mut want = None;
    let mut built_at = Instant::now();
    let mut built_on = String::new();
    loop {
        let retry = std::mem::take(&mut retry_now);
        if !retry {
            std::thread::sleep(Duration::from_millis(500));
        }
        let on = crate::nmos_on();
        let on_key = format!("{on:?}");
        if retry || built.is_none() || built_at.elapsed() >= HEARTBEAT || on_key != built_on {
            built = Some((console(), receivers(wbs_plugin::services::receivers())));
            built_at = Instant::now();
            built_on = on_key;
            want = None;
        }
        let Some((console_built, receivers_built)) = built.as_ref() else { continue };
        let quitting = wbs_common::is_shutting_down();
        // Nothing on NMOS, the Tap stops, or it is quiet (the install profile): leave the registry, stop the record.
        if (on.is_empty() && console_built.is_empty() && receivers_built.is_empty()) || quitting || crate::announce_off() {
            if let Some(url) = current.take() {
                let _ = agent.delete(&format!("{url}/x-nmos/registration/v1.3/resource/nodes/{}", node_id())).call();
                wbs_log::information("Discovery", &format!("NMOS node left {url}"));
            }
            sent.clear();
            *REGISTERED.lock().unwrap() = None;
            if let Ok(mut node_mdns) = NODE_MDNS.lock() {
                advertise(false, &mut node_mdns);
            }
            if quitting {
                return;
            }
            continue;
        }
        if current.is_none() {
            let mut registry_list: Vec<Registry> = registries().lock().unwrap().values().cloned().collect();
            // Go down the list by priority. A failed registry waits until the registrar tried each registry.
            if !registry_list.is_empty() && registry_list.iter().all(|registry| failed.contains_key(&registry.url)) {
                failed.clear();
            }
            registry_list.retain(|registry| !failed.contains_key(&registry.url));
            registry_list.sort_by_key(|registry| registry.priority);
            if let Some(registry) = registry_list.first() {
                // A fail-over keeps what was registered, because registries share their state. The new registry
                // gets a heartbeat first, and all resources again only when it answers 404.
                current = Some(registry.url.clone());
                last_heartbeat = Instant::now() - HEARTBEAT;
            }
        }
        let Some(url) = current.clone() else {
            // Peer to peer, when no registry was heard for 5 s.
            *REGISTERED.lock().unwrap() = None;
            let since = *no_registry_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= Duration::from_secs(5) {
                if let Ok(mut node_mdns) = NODE_MDNS.lock() {
                    advertise(true, &mut node_mdns);
                }
            }
            continue;
        };
        no_registry_since = None;
        // There is a registry: v1.3 nodes do not advertise themselves.
        if let Ok(mut node_mdns) = NODE_MDNS.lock() {
            advertise(false, &mut node_mdns);
        }
        let base = format!("{url}/x-nmos/registration/v1.3");
        let mut ok = true;
        // After a fail-over, send a heartbeat first: 404 tells that this registry does not know the node.
        if !sent.is_empty() && last_heartbeat.elapsed() >= HEARTBEAT {
            last_heartbeat = Instant::now();
            match agent.post(&format!("{base}/health/nodes/{}", node_id())).send_bytes(&[]) {
                Ok(_) => {}
                Err(ureq::Error::Status(404, _)) => sent.clear(),
                Err(error) => {
                    wbs_log::warn("Discovery", &format!("NMOS heartbeat to {url}: {error}"));
                    ok = false;
                }
            }
        }
        let want = want.get_or_insert_with(|| resources(&on, console_built, receivers_built));
        for (resource_type, id, version, data) in want.iter().filter(|_| ok) {
            if sent.get(id).map(|(_, sent_version)| sent_version == version).unwrap_or(false) {
                continue;
            }
            let fresh = *resource_type == "node" && sent.is_empty();
            #[allow(clippy::result_large_err)] // The large error is ureq's own Error.
            let post = || agent.post(&format!("{base}/resource")).set("Content-Type", "application/json").send_string(&json!({"type": resource_type, "data": data}).to_string());
            let mut post_result = post();
            // 200 (not 201) on a first registration: the registry still has an old copy of this node. Delete it and
            // register again.
            if fresh && matches!(&post_result, Ok(response) if response.status() == 200) {
                let _ = agent.delete(&format!("{base}/resource/nodes/{id}")).call();
                post_result = post();
            }
            match post_result {
                Ok(_) => {
                    sent.insert(id.clone(), (*resource_type, version.clone()));
                }
                Err(error) => {
                    wbs_log::warn("Discovery", &format!("NMOS register {resource_type} at {url}: {error}"));
                    ok = false;
                    break;
                }
            }
        }
        // Delete what went, children first.
        if ok {
            let mut gone: Vec<(String, &'static str)> =
                sent.iter().filter(|(id, _)| !want.iter().any(|wanted| &wanted.1 == *id)).map(|(id, (resource_type, _))| (id.clone(), *resource_type)).collect();
            gone.sort_by_key(|(_, resource_type)| order(resource_type));
            for (id, resource_type) in gone {
                let _ = agent.delete(&format!("{base}/resource/{resource_type}s/{id}")).call();
                sent.remove(&id);
            }
        }
        if ok && last_heartbeat.elapsed() >= HEARTBEAT {
            last_heartbeat = Instant::now();
            // Content-Length: 0 and no Content-Type, as the Registration API requires.
            match agent.post(&format!("{base}/health/nodes/{}", node_id())).send_bytes(&[]) {
                Ok(_) => {}
                Err(ureq::Error::Status(404, _)) => sent.clear(), // The registry forgot the node: register again.
                Err(error) => {
                    wbs_log::warn("Discovery", &format!("NMOS heartbeat to {url}: {error}"));
                    ok = false;
                }
            }
        }
        if ok {
            // Registered and heard: the next time, the list starts from the top again.
            failed.clear();
            if REGISTERED.lock().unwrap().as_deref() != Some(url.as_str()) {
                wbs_log::information("Discovery", &format!("NMOS node registered with {url}"));
            }
            *REGISTERED.lock().unwrap() = Some(url.clone());
            // Registered: v1.3 nodes do not advertise themselves.
            if let Ok(mut node_mdns) = NODE_MDNS.lock() {
                advertise(false, &mut node_mdns);
            }
        } else {
            failed.insert(url.clone(), Instant::now());
            current = None;
            *REGISTERED.lock().unwrap() = None;
            // Try the next registry at once, when there is one. Else wait: this one fails again.
            retry_now = another_is_left(&registries().lock().unwrap(), &failed);
        }
    }
}

/// Registers (`on`) or removes the node's Bonjour record (peer-to-peer mode). `mdns` holds the record's name.
///
/// Why: with no registry, controllers find the node by this record. `stop_all` removes it at shutdown.
pub fn advertise(on: bool, mdns: &mut Option<String>) {
    // Nothing to withdraw: no Bonjour daemon (it joins 224.0.0.251; Tap #9 local only).
    if !on && mdns.is_none() {
        return;
    }
    let Some(daemon) = crate::mdns() else { return };
    if on && mdns.is_none() {
        let Some(node_port) = serving() else { return };
        let properties = [("api_proto", "http"), ("api_ver", "v1.3"), ("api_auth", "false"), ("pri", "100")];
        let name = format!("Ward-Beck Tap {}", crate::host_name());
        if let Ok(service_information) = mdns_sd::ServiceInfo::new(NODE_TYPE, &name, &crate::mdns_host(), host().to_string(), node_port, &properties[..]) {
            let full = service_information.get_fullname().to_string();
            if daemon.register(service_information).is_ok() {
                *mdns = Some(full);
            }
        }
    } else if !on {
        if let Some(full) = mdns.take() {
            if let Ok(unregistered) = daemon.unregister(&full) {
                let _ = unregistered.recv_timeout(Duration::from_millis(500));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The list of registries has a limit, and the best ones are in it.
    #[test]
    fn the_registries_have_a_maximum() {
        let registry = |priority: i64| Registry { url: format!("http://registry-{priority}"), priority };
        let mut heard = HashMap::new();
        for number in 0..MOST_REGISTRIES as i64 + 20 {
            keep(&mut heard, format!("flood {number}"), registry(100 + number));
        }
        assert_eq!(heard.len(), MOST_REGISTRIES);
        keep(&mut heard, "the site".into(), registry(10));
        assert!(heard.len() == MOST_REGISTRIES && heard.contains_key("the site"));
    }

    /// The registrar goes on at once only while a registry is left that did not fail.
    #[test]
    fn the_registrar_waits_when_every_registry_failed() {
        let registry = |url: &str| (url.to_string(), Registry { url: url.into(), priority: 0 });
        let heard: HashMap<String, Registry> = [registry("http://a"), registry("http://b")].into();
        let mut failed: HashMap<String, Instant> = [("http://a".to_string(), Instant::now())].into();
        assert!(another_is_left(&heard, &failed));
        failed.insert("http://b".into(), Instant::now());
        assert!(!another_is_left(&heard, &failed));
        assert!(!another_is_left(&HashMap::new(), &failed));
    }
}
