// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The routes: the four loopbacks of the selected source (meter tap, insert bus, speakers, test point), with the
//! feedback safeguard.
//!
//! Why a separate file: the routes are one job, apart from the topology (topology.rs). lib.rs re-exports
//! `apply_routes` and `route_table`; plugin.rs, topology.rs and the service call `apply_routes`.

use crate::topology::load_module;
use crate::{patchbay_data, tab_lines, HW1};
use wbs_common::pactl::{run_command, run_mutating};
use wbs_common::{guard, state_lock};
use wbs_plugin::services;

/// Gives the module-loopback arguments for a selection (Python apply_routes steps 1-4), and if the safeguard muted
/// the speaker split: (loopbacks, muted).
///
/// Why: a microphone source must not go to the speakers (acoustic feedback). The table is a separate function so
/// that a test can check it.
pub fn route_table(selected: &str, routes: [bool; 4], physical: &str) -> (Vec<Vec<String>>, bool) {
    let low = selected.to_lowercase();
    let source_is_microphone = (low.contains("input") || low.contains("mic")) && !selected.ends_with(".monitor");
    // 40 milliseconds: a 10 milliseconds loopback asks PipeWire for a 128-sample (2.7 milliseconds) graph cycle. That cycle underruns the HDMI sink
    // when the desktop is busy. With 40 milliseconds, the graph runs at 512.
    let loopback = |source: &str, sink: &str| {
        vec![
            "module-loopback".to_string(),
            format!("source={source}"),
            format!("sink={sink}"),
            "latency_msec=40".to_string(),
        ]
    };
    let mut out = Vec::new();
    let mut muted = false;
    // 1. The selected source -> the WBS (Ward-Beck Systems) meter tap.
    if routes[0] {
        out.push(loopback(selected, "wbs_meter_tap"));
    }
    // 2. The selected source -> the WBS insert bus.
    if routes[1] {
        out.push(loopback(selected, "wbs_insert_bus"));
    }
    // 3. The WBS insert bus -> hardware 1 (the speakers), with the safeguard. The hardware grid sends hardware 1 to the cards.
    let _ = physical;
    if routes[2] {
        if !source_is_microphone {
            out.push(loopback("wbs_insert_bus.monitor", HW1));
        } else {
            muted = true;
        }
    }
    // 4. The WBS insert bus -> the WBS test point.
    if routes[3] {
        out.push(loopback("wbs_insert_bus.monitor", "wbs_test_point"));
    }
    (out, muted)
}

/// Makes the WBS loopbacks again, with SELECTED_SOURCE as the patchbay input and the feedback safeguard. A network or
/// MXL (Media eXchange Layer) source gets no loopback.
///
/// Why: a new source, a route switch and the restart all change the loopbacks. The MXL engine follows the source.
pub fn apply_routes() {
    let _state = state_lock();
    let (_, modules_out, _) = run_command(&["pactl", "list", "short", "modules"]);
    let managed = patchbay_data().managed_modules.clone();
    let loopback_identifiers: Vec<i64> = tab_lines(&modules_out)
        .into_iter()
        .filter(|part| part.len() >= 2 && part[1] == "module-loopback" && part[0].parse::<u32>().is_ok())
        .filter_map(|part| part[0].parse().ok())
        .filter(|module_id| managed.contains(module_id))
        .collect();
    for module_id in loopback_identifiers.iter().rev() {
        run_mutating(&["pactl", "unload-module", &module_id.to_string()]);
        let mut data = patchbay_data();
        if let Some(index) = data.managed_modules.iter().position(|module| module == module_id) {
            data.managed_modules.remove(index);
        }
        data.module_links.remove(module_id);
    }

    let (selected, routes, physical) = {
        let data = patchbay_data();
        (data.selected_source.clone(), data.routes, data.physical_sink.clone())
    };
    if selected.starts_with("nmos:") || selected.starts_with("mxl:") {
        println!("[WARD BECK TAP] Network/MXL source tapped: {selected}");
        return;
    }

    let (loops, muted) = route_table(&selected, routes, &physical);
    for arguments in &loops {
        load_module(arguments);
    }
    if muted {
        println!("[SAFEGUARD] Physical speaker split muted: microphone/input source tapped to avoid acoustic feedback!");
    }

    // Set the source of the MXL engine's input.
    let _ = guard(|| services::mxl().set_source(&selected));
}
