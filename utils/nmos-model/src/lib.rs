// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The NMOS (Networked Media Open Specifications) IS-12 device model of a Tap module (crate wbs-nmos-model): the MS-05-02 objects, the class and datatype
//! descriptors, and the stable ids and the URL (Uniform Resource Locator) of each module's device.
//!
//! Why: three plugins show the same device tree. NMOS IS-12 serves it, SNMP (Simple Network Management Protocol) and
//! Ember+ mirror it with the same oids.
//! A plugin must not depend on another plugin (host/tests/modular.rs). Thus the model is a library that all three
//! read (Ward-Beck-Audio-Tap #19). It has no state and no plug(): each plugin makes its own devices from it.
//!
//! Files:
//! - lib.rs (this file): the stable ids, the port and the URLs.
//! - model.rs: the MS-05-02 device model of one module (objects, Get, Set, invoke).
//! - methods.rs: the functions of the methods that invoke runs, one for each method identifier.
//! - classes.rs: the class and datatype descriptors (the AMWA (Advanced Media Workflow Association) models
//!   and the Ward-Beck classes).
//! - models/: the AMWA MS-05-02 and monitoring (BCP-008) models (Apache 2.0, LICENSE-AMWA), bundled by build.rs.
//!
//! Users: NMOS-IS-12.WBSps.ca, SNMP.WBSps.ca and Ember-Plus.WBSps.ca (`wbs_nmos_model::...`).

mod classes;
mod methods;
/// The device model. Why: IS-12 serves it; SNMP and Ember+ read the same objects.
pub mod model;

/// Gives the IS-12 node's port: WBS_IS12_PORT, else 9014.
///
/// Why: the node listens on it, and each device's href names it (IS-12, SNMP and Ember+ give the same href).
pub fn port() -> u16 {
    std::env::var("WBS_IS12_PORT").ok().and_then(|value| value.trim().parse().ok()).unwrap_or(9014)
}

/// Gives a stable UUID (Universally Unique Identifier) (version 5 layout) from a name.
///
/// Why: the node and device ids must stay the same after the Tap starts again. SNMP and Ember+ use the same ids.
pub fn uuid(name: &str) -> String {
    let hash = |seed: u64| name.bytes().fold(seed, |state, byte| (state ^ byte as u64).wrapping_mul(0x0100_0000_01b3));
    let (first_half, second_half) = (hash(0xcbf2_9ce4_8422_2325), hash(0x8422_2325_cbf2_9ce4 ^ 0x5bd1_e995));
    let mut bytes = [0u8; 16];
    bytes[..8].copy_from_slice(&first_half.to_be_bytes());
    bytes[8..].copy_from_slice(&second_half.to_be_bytes());
    bytes[6] = (bytes[6] & 0x0f) | 0x50;
    bytes[8] = (bytes[8] & 0x3f) | 0x80;
    let digits: String = bytes.iter().map(|byte| format!("{byte:02x}")).collect();
    format!("{}-{}-{}-{}-{}", &digits[0..8], &digits[8..12], &digits[12..16], &digits[16..20], &digits[20..32])
}

/// Gives a module's device id on the host `host` (its mDNS host name).
///
/// Why: each device keeps its id between starts, and IS-12, SNMP and Ember+ give the same id.
pub fn device_id(host: &str, module: &str) -> String {
    uuid(&format!("wbs-is12-device:{host}:{module}"))
}

/// Gives the IS-12 WebSocket URL of a module's device. Why: the device's control, SNMP and Ember+ give it.
pub fn href(module: &str) -> String {
    format!("ws://{}:{}/x-nmos/ncp/v1.0/{module}", wbs_net::host_v4(), port())
}

#[cfg(test)]
mod tests {
    #[test]
    fn ids_stay_the_same() {
        // The id that the IS-12 plugin gave before the model became a library: a change would make new devices on the
        // network, and SNMP and Ember+ would no longer match IS-12.
        let id = super::device_id("tap", "faders");
        assert_eq!(id, "244fd9c5-46a1-57e2-807c-8dab0ca38476");
        assert_eq!(id, super::uuid("wbs-is12-device:tap:faders"));
    }

    #[test]
    fn href_names_the_module_and_port() {
        let href = super::href("faders");
        assert!(href.starts_with("ws://") && href.ends_with(&format!(":{}/x-nmos/ncp/v1.0/faders", super::port())), "{href}");
    }
}
