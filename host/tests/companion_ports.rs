// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A Companion plugin may call no port that serves the API (Application Programming Interface) of this Tap: its guard
//! is told the Tap port and each panel port (WardBeckSystems/WBSps.ca-Site-building-tools#132).
//!
//! Why here and not in host/src/panels.rs: the source of the host names no plugin (modular.rs); a test of the host may.
//! The panel ports are read from the text of host/src/panels.rs, as modular.rs reads sources, because the host is a
//! program and gives a test no functions.

#![cfg(feature = "wbs-x-companions")]

/// Gives the base port of each panel model in the table `PANEL_SOCKETS` of host/src/panels.rs.
fn panel_bases() -> Vec<u16> {
    let source = std::fs::read_to_string(std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/panels.rs")).expect("host/src/panels.rs");
    let table = source.split("pub const PANEL_SOCKETS").nth(1).and_then(|rest| rest.split(';').nth(1)).expect("the table PANEL_SOCKETS");
    table.split(['(', ')']).filter_map(|pair| pair.split(',').nth(1)?.trim().parse().ok()).collect()
}

#[test]
fn each_panel_port_is_closed_to_a_companion_plugin() {
    let refused = wbs_x_companions::refused_ports();
    assert!(refused.contains(&wbs_common::port()));
    let bases = panel_bases();
    assert_eq!(bases.len(), 2, "host/src/panels.rs has two panel models: {bases:?}");
    for base in bases {
        for number in 1..=8u16 {
            assert!(refused.contains(&(base + number)), "panel port {}", base + number);
        }
    }
}
