// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Finds the devices on the network by multicast DNS (Domain Name System): the service `_blackmagic._tcp`, whose text
//! record `class` says what each one is. The service name and its classes are not in the maker's documents: they are
//! what the devices are reported to announce, and are to be checked against real ones. A device that is not found is
//! added by hand.

use std::collections::BTreeMap;
use std::sync::{Mutex, MutexGuard};

/// A device heard on the network.
#[derive(Clone, Debug, PartialEq)]
pub struct Found {
    pub name: String,
    pub host: String,
    pub kind: &'static str,
}

static FOUND: Mutex<BTreeMap<String, Found>> = Mutex::new(BTreeMap::new());

pub fn found() -> MutexGuard<'static, BTreeMap<String, Found>> {
    FOUND.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Gives the kind of an announced class.
pub fn kind_of(class: &str) -> Option<&'static str> {
    match class {
        "AtemSwitcher" => Some("atem"),
        "Videohub" => Some("videohub"),
        "HyperDeck" => Some("hyperdeck"),
        _ => None,
    }
}

/// Browses until the Tap ends. Nothing is browsed when the Tap is set to stay local.
pub fn browse() {
    if !wbs_common::profile::receive() {
        return;
    }
    let Ok(daemon) = mdns_sd::ServiceDaemon::new() else { return };
    for service_type in ["_blackmagic._tcp.local.", "_videohub._tcp.local."] {
        let Ok(events) = daemon.browse(service_type) else { continue };
        let daemon = daemon.clone();
        wbs_plugin::spawn_named("blackmagic-browse", move || {
            let _daemon = daemon;
            while let Ok(event) = events.recv() {
                match event {
                    mdns_sd::ServiceEvent::ServiceResolved(service) => {
                        let class = service.get_property_val_str("class").unwrap_or(if service_type.starts_with("_videohub") { "Videohub" } else { "" }).to_string();
                        let address = service.get_addresses_v4().into_iter().find(|address| !address.is_loopback());
                        if let (Some(kind), Some(address)) = (kind_of(&class), address) {
                            let full_name = service.get_fullname().to_string();
                            let name = full_name.split('.').next().unwrap_or("").to_string();
                            let mut found = found();
                            if found.len() < 64 || found.contains_key(&full_name) {
                                found.insert(full_name, Found { name, host: address.to_string(), kind });
                            }
                        }
                    }
                    mdns_sd::ServiceEvent::ServiceRemoved(_, full_name) => {
                        found().remove(&full_name);
                    }
                    _ => {}
                }
            }
        });
    }
}
