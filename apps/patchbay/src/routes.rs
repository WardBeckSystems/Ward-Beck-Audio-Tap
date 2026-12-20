// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The routes: the four loopbacks of the selected source (meter tap, insert bus, speakers, test point), with the
//! feedback safeguard.
//!
//! Why a separate file: the routes are one job, apart from the topology (topology.rs). lib.rs re-exports
//! `apply_routes` and `route_table`; plugin.rs, topology.rs and the service call `apply_routes`.

use crate::topology::load_module;
use crate::{d, py, tab_lines, HW1};
use wbs_common::pactl::{run_cmd, run_mutating};
use wbs_common::{guard, state_lock};
use wbs_plugin::services;

/// Gives the module-loopback arguments for a selection (Python apply_routes steps 1-4), and if the safeguard muted
/// the speaker split: (loopbacks, muted).
///
/// Why: a microphone source must not go to the speakers (acoustic feedback). The table is a separate function so
/// that a test can check it.
pub fn route_table(selected: &str, routes: [bool; 4], physical: &str) -> (Vec<Vec<String>>, bool) {
    let low = selected.to_lowercase();
    let source_is_mic = (low.contains("input") || low.contains("mic")) && !selected.ends_with(".monitor");
    // 40 ms: a 10 ms loopback asks PipeWire for a 128-sample (2.7 ms) graph cycle. That cycle underruns the HDMI sink
    // when the desktop is busy. With 40 ms, the graph runs at 512.
    let lb = |src: &str, sink: &str| {
        vec![
            "module-loopback".to_string(),
            format!("source={src}"),
            format!("sink={sink}"),
            "latency_msec=40".to_string(),
        ]
    };
    let mut out = Vec::new();
    let mut muted = false;
    // 1. The selected source -> the WBS meter tap.
    if routes[0] {
        out.push(lb(selected, "wbs_meter_tap"));
    }
    // 2. The selected source -> the WBS insert bus.
    if routes[1] {
        out.push(lb(selected, "wbs_insert_bus"));
    }
    // 3. The WBS insert bus -> HW 1 (the speakers), with the safeguard. The hardware grid sends HW 1 to the cards.
    let _ = physical;
    if routes[2] {
        if !source_is_mic {
            out.push(lb("wbs_insert_bus.monitor", HW1));
        } else {
            muted = true;
        }
    }
    // 4. The WBS insert bus -> the WBS test point.
    if routes[3] {
        out.push(lb("wbs_insert_bus.monitor", "wbs_test_point"));
    }
    (out, muted)
}

/// Makes the WBS loopbacks again, with SELECTED_SOURCE as the patchbay input and the feedback safeguard. A network or
/// MXL source gets no loopback.
///
/// Why: a new source, a route switch and the restart all change the loopbacks. The MXL engine follows the source.
pub fn apply_routes() {
    let _g = state_lock();
    let (_, mods_out, _) = run_cmd(&["pactl", "list", "short", "modules"]);
    let managed = d().managed_modules.clone();
    let loopback_ids: Vec<i64> = tab_lines(&mods_out)
        .into_iter()
        .filter(|p| p.len() >= 2 && p[1] == "module-loopback" && py::isdigit(p[0]))
        .filter_map(|p| p[0].parse().ok())
        .filter(|mid| managed.contains(mid))
        .collect();
    for mid in loopback_ids.iter().rev() {
        run_mutating(&["pactl", "unload-module", &mid.to_string()]);
        let mut g = d();
        if let Some(i) = g.managed_modules.iter().position(|m| m == mid) {
            g.managed_modules.remove(i);
        }
        g.module_links.remove(mid);
    }

    let (sel, routes, phys) = {
        let g = d();
        (g.selected_source.clone(), g.routes, g.physical_sink.clone())
    };
    if sel.starts_with("nmos:") || sel.starts_with("mxl:") {
        println!("[WARD BECK TAP] Network/MXL source tapped: {sel}");
        return;
    }

    let (loops, muted) = route_table(&sel, routes, &phys);
    for args in &loops {
        load_module(args);
    }
    if muted {
        println!("[SAFEGUARD] Physical speaker split muted: microphone/input source tapped to avoid acoustic feedback!");
    }

    // Set the source of the MXL engine's input.
    let _ = guard(|| services::mxl().set_source(&sel));
}
