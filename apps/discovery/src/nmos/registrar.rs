// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The registrar of the NMOS node: it finds the registries on Bonjour, registers the node with the best one and
//! heartbeats. With no registry, it advertises the node peer to peer.
//!
//! Why a separate file: the registration is one job, apart from the node's API (nmos.rs).
//! Registered mode: when a registry announces itself (_nmos-register._tcp, api_ver v1.3, http), the node registers
//! there (node, device, sources, flows, senders, in that order). It sends a heartbeat each 5 s (a 404 registers all
//! again), posts again what changed, deletes what went, and does not advertise itself.
//! Peer-to-peer mode: there is no registry, so the node is advertised as _nmos-node._tcp. AMWA nmos-testing
//! (IS-04-01) checked both modes. nmos.rs starts `registrar` and `browse_registries`; lib.rs calls `advertise`.

use super::{console, host, node_id, receivers, resources, serving, Console, Rx, HEARTBEAT, NODE_MDNS, NODE_TYPE, REGISTERED};
use serde_json::json;
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// A registry heard on Bonjour: its URL and its priority. Why: the registrar tries the registries by priority.
#[derive(Clone, Debug)]
struct Registry {
    url: String,
    pri: i64,
}

/// Gives the registries heard now, by Bonjour full name. Why: the browsers write the list and the registrar reads it.
fn registries() -> &'static Mutex<HashMap<String, Registry>> {
    static R: OnceLock<Mutex<HashMap<String, Registry>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Browses one registry type and keeps the list of registries (v1.3 and http only).
///
/// Why: the registrar must know each registry on the network, and when one goes away.
pub(super) fn browse_registries(ty: &'static str) {
    // Local only: no browse (Tap #9).
    if !wbs_common::profile::receive() {
        return;
    }
    let Some(d) = crate::mdns() else { return };
    let Ok(rx) = d.browse(ty) else { return };
    while let Ok(ev) = rx.recv() {
        match ev {
            mdns_sd::ServiceEvent::ServiceResolved(info) => {
                let get = |k: &str| info.get_property_val_str(k).map(|v| v.to_string());
                let v13 = get("api_ver").map(|v| v.split(',').any(|x| x.trim() == "v1.3")).unwrap_or(false);
                let http = get("api_proto").map(|v| v == "http").unwrap_or(true);
                let Some(ip) = info.get_addresses_v4().into_iter().find(|a| !a.is_loopback()).or_else(|| info.get_addresses_v4().into_iter().next()) else { continue };
                if !(v13 && http) {
                    continue;
                }
                let pri = get("pri").and_then(|p| p.parse().ok()).unwrap_or(100);
                let url = format!("http://{ip}:{}", info.get_port());
                wbs_log::info("Discovery", &format!("NMOS registry found: {url} (pri {pri})"));
                registries().lock().unwrap().insert(info.get_fullname().to_string(), Registry { url, pri });
            }
            mdns_sd::ServiceEvent::ServiceRemoved(_, full) => {
                registries().lock().unwrap().remove(&full);
            }
            _ => {}
        }
    }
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
    let mut last_hb = Instant::now() - HEARTBEAT;
    // Peer to peer only after some time with no registry (a registry can be slow to answer).
    let mut no_registry_since: Option<Instant> = None;
    let order = |t: &str| ["receiver", "sender", "flow", "source", "device", "node"].iter().position(|x| *x == t).unwrap_or(9);
    let mut retry_now = false;
    // The console and the receivers, as last built, and when, and the wrapped streams they were built with.
    // Why: both walk every MXL flow and the router; built each 500 ms they took approx. 14 % of one core on an idle
    // Tap (Ward-Beck-Audio-Tap#38). They are built again when the wrapped streams change, after a failed pass, and
    // once each HEARTBEAT, so a change reaches the registry within one heartbeat.
    let mut built: Option<(Console, Rx)> = None;
    // The resources of `built`, made when a registry wants them. Why: 400 flows as JSON, each 500 ms, for nothing new.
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
        let Some((con, rxs)) = built.as_ref() else { continue };
        let quitting = wbs_common::is_shutting_down();
        // Nothing on NMOS, the Tap stops, or it is quiet (the install profile): leave the registry, stop the record.
        if (on.is_empty() && con.is_empty() && rxs.is_empty()) || quitting || crate::announce_off() {
            if let Some(url) = current.take() {
                let _ = agent.delete(&format!("{url}/x-nmos/registration/v1.3/resource/nodes/{}", node_id())).call();
                wbs_log::info("Discovery", &format!("NMOS node left {url}"));
            }
            sent.clear();
            *REGISTERED.lock().unwrap() = None;
            if let Ok(mut m) = NODE_MDNS.lock() {
                advertise(false, &mut m);
            }
            if quitting {
                return;
            }
            continue;
        }
        if current.is_none() {
            let mut regs: Vec<Registry> = registries().lock().unwrap().values().cloned().collect();
            // Go down the list by priority. A failed registry waits until the registrar tried each registry.
            if !regs.is_empty() && regs.iter().all(|r| failed.contains_key(&r.url)) {
                failed.clear();
            }
            regs.retain(|r| !failed.contains_key(&r.url));
            regs.sort_by_key(|r| r.pri);
            if let Some(r) = regs.first() {
                // A fail-over keeps what was registered, because registries share their state. The new registry
                // gets a heartbeat first, and all resources again only when it answers 404.
                current = Some(r.url.clone());
                last_hb = Instant::now() - HEARTBEAT;
            }
        }
        let Some(url) = current.clone() else {
            // Peer to peer, when no registry was heard for 5 s.
            *REGISTERED.lock().unwrap() = None;
            let since = *no_registry_since.get_or_insert_with(Instant::now);
            if since.elapsed() >= Duration::from_secs(5) {
                if let Ok(mut m) = NODE_MDNS.lock() {
                    advertise(true, &mut m);
                }
            }
            continue;
        };
        no_registry_since = None;
        // There is a registry: v1.3 nodes do not advertise themselves.
        if let Ok(mut m) = NODE_MDNS.lock() {
            advertise(false, &mut m);
        }
        let base = format!("{url}/x-nmos/registration/v1.3");
        let mut ok = true;
        // After a fail-over, send a heartbeat first: 404 tells that this registry does not know the node.
        if !sent.is_empty() && last_hb.elapsed() >= HEARTBEAT {
            last_hb = Instant::now();
            match agent.post(&format!("{base}/health/nodes/{}", node_id())).send_bytes(&[]) {
                Ok(_) => {}
                Err(ureq::Error::Status(404, _)) => sent.clear(),
                Err(e) => {
                    wbs_log::warn("Discovery", &format!("NMOS heartbeat to {url}: {e}"));
                    ok = false;
                }
            }
        }
        let want = want.get_or_insert_with(|| resources(&on, con, rxs));
        for (t, id, ver, data) in want.iter().filter(|_| ok) {
            if sent.get(id).map(|(_, v)| v == ver).unwrap_or(false) {
                continue;
            }
            let fresh = *t == "node" && sent.is_empty();
            #[allow(clippy::result_large_err)] // The large error is ureq's own Error.
            let post = || agent.post(&format!("{base}/resource")).set("Content-Type", "application/json").send_string(&json!({"type": t, "data": data}).to_string());
            let mut r = post();
            // 200 (not 201) on a first registration: the registry still has an old copy of this node. Delete it and
            // register again.
            if fresh && matches!(&r, Ok(resp) if resp.status() == 200) {
                let _ = agent.delete(&format!("{base}/resource/nodes/{id}")).call();
                r = post();
            }
            match r {
                Ok(_) => {
                    sent.insert(id.clone(), (*t, ver.clone()));
                }
                Err(e) => {
                    wbs_log::warn("Discovery", &format!("NMOS register {t} at {url}: {e}"));
                    ok = false;
                    break;
                }
            }
        }
        // Delete what went, children first.
        if ok {
            let mut gone: Vec<(String, &'static str)> =
                sent.iter().filter(|(id, _)| !want.iter().any(|w| &w.1 == *id)).map(|(id, (t, _))| (id.clone(), *t)).collect();
            gone.sort_by_key(|(_, t)| order(t));
            for (id, t) in gone {
                let _ = agent.delete(&format!("{base}/resource/{t}s/{id}")).call();
                sent.remove(&id);
            }
        }
        if ok && last_hb.elapsed() >= HEARTBEAT {
            last_hb = Instant::now();
            // Content-Length: 0 and no Content-Type, as the Registration API requires.
            match agent.post(&format!("{base}/health/nodes/{}", node_id())).send_bytes(&[]) {
                Ok(_) => {}
                Err(ureq::Error::Status(404, _)) => sent.clear(), // The registry forgot the node: register again.
                Err(e) => {
                    wbs_log::warn("Discovery", &format!("NMOS heartbeat to {url}: {e}"));
                    ok = false;
                }
            }
        }
        if ok {
            // Registered and heard: the next time, the list starts from the top again.
            failed.clear();
            if REGISTERED.lock().unwrap().as_deref() != Some(url.as_str()) {
                wbs_log::info("Discovery", &format!("NMOS node registered with {url}"));
            }
            *REGISTERED.lock().unwrap() = Some(url.clone());
            // Registered: v1.3 nodes do not advertise themselves.
            if let Ok(mut m) = NODE_MDNS.lock() {
                advertise(false, &mut m);
            }
        } else {
            failed.insert(url.clone(), Instant::now());
            current = None;
            *REGISTERED.lock().unwrap() = None;
            retry_now = true; // Try the next registry at once.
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
    let Some(d) = crate::mdns() else { return };
    if on && mdns.is_none() {
        let Some(p) = serving() else { return };
        let props = [("api_proto", "http"), ("api_ver", "v1.3"), ("api_auth", "false"), ("pri", "100")];
        let name = format!("Ward-Beck Tap {}", crate::host_name());
        if let Ok(info) = mdns_sd::ServiceInfo::new(NODE_TYPE, &name, &crate::mdns_host(), host().to_string(), p, &props[..]) {
            let full = info.get_fullname().to_string();
            if d.register(info).is_ok() {
                *mdns = Some(full);
            }
        }
    } else if !on {
        if let Some(full) = mdns.take() {
            if let Ok(rx) = d.unregister(&full) {
                let _ = rx.recv_timeout(Duration::from_millis(500));
            }
        }
    }
}
