// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The WBS topology: the null sinks, the physical sink, the PipeWire modules, Reset All, the full restart and the
//! teardown ("abandon ship").
//!
//! Why a separate file: to build and remove the topology is one job, apart from the source list (sources.rs) and the
//! routes (routes.rs). lib.rs re-exports the pub functions; plugin.rs calls `full_restart`, `reset_all` and
//! `abandon_ship`; routes.rs calls `load_module`; watchdog.rs calls `guard_default_sink`.

use crate::bitbuddy::stop_bit_buddy;
use crate::routes::apply_routes;
use crate::sources::{refresh_sources, sget};
use crate::tone::stop_test_tone;
use crate::{
    _kill_pid, bitbuddy_active, d, kill_pid, physical_sink, py, selected_source, set_selected_source, tab_lines,
    test_tone_active, HW1, MAP_51, SURROUND_SINKS, WBS_SINKS,
};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::thread;
use std::time::Duration;
use wbs_common::pactl::{run_cmd, run_mutating};
use wbs_common::{dry_run, guard, state_lock};
use wbs_plugin::services;

/// Tells if a sink is virtual (a WBS sink, a loopback, a null or dummy sink …). An empty name counts as virtual.
///
/// Why: the physical sink must be a real output, and the service tells the other plugins the same rule.
pub fn is_virtual_sink(name: &str) -> bool {
    if name.is_empty() {
        return true;
    }
    let low = name.to_lowercase();
    low.starts_with("wbs_")
        || ["loopback", "aloop", "snd_aloop", "snd-aloop", "null", "dummy", "virtual", "remap", "pw-loopback", "input.pw"]
            .iter()
            .any(|k| low.contains(k))
}

/// Picks the physical sink from the output of `pactl list short sinks` and the default sink.
///
/// Why: the speakers must be a real card. The order: ALSA hardware, Bluetooth, the default sink, any real sink.
pub fn pick_physical_sink(sinks_out: &str, default_sink: impl FnOnce() -> String) -> String {
    let sink_names: Vec<&str> = tab_lines(sinks_out)
        .into_iter()
        .filter(|p| p.len() >= 2 && !p[1].is_empty())
        .map(|p| p[1])
        .collect();
    // Priority 1: a real ALSA hardware output (for example alsa_output.pci-*).
    if let Some(s) = sink_names.iter().find(|s| s.starts_with("alsa_output.") && !is_virtual_sink(s)) {
        return s.to_string();
    }
    // Priority 2: a Bluetooth speaker or headphones.
    if let Some(s) = sink_names.iter().find(|s| s.starts_with("bluez_output.") && !is_virtual_sink(s)) {
        return s.to_string();
    }
    // Priority 3: the default sink, when it is not virtual.
    let def = default_sink();
    if !def.is_empty() && !is_virtual_sink(&def) {
        return def;
    }
    // Priority 4: any sink that is not virtual.
    if let Some(s) = sink_names.iter().find(|s| !is_virtual_sink(s)) {
        return s.to_string();
    }
    sink_names.first().map(|s| s.to_string()).unwrap_or_default()
}

/// Finds the physical sink now (it runs pactl). Why: the restart and the teardown need the speakers.
pub fn detect_physical_sink() -> String {
    let (_, sinks_out, _) = run_cmd(&["pactl", "list", "short", "sinks"]);
    pick_physical_sink(&sinks_out, || run_cmd(&["pactl", "get-default-sink"]).1)
}

/// Moves each playing stream to `target_sink`. Why: after the restart or the teardown, the apps must play where the
/// default output now is.
pub fn move_all_streams_to(target_sink: &str) {
    if target_sink.is_empty() {
        return;
    }
    let (_, inputs_out, _) = run_cmd(&["pactl", "list", "short", "sink-inputs"]);
    for p in tab_lines(&inputs_out) {
        if py::isdigit(p[0]) {
            run_mutating(&["pactl", "move-sink-input", p[0], target_sink]);
        }
    }
}

/// Loads a PipeWire / PulseAudio module and keeps its id as managed. A failure gives a warning and None.
///
/// Why: the teardown unloads only the modules that the patchbay loaded.
pub fn load_module(args: &[String]) -> Option<i64> {
    // A module that connects sound is a link of the paths first; a loop (feedback) is not loaded.
    let link = match module_link(args) {
        Some(Ok(l)) => Some(l),
        Some(Err(e)) => {
            println!("[SAFEGUARD] pactl load-module {} not loaded: {e}", args.join(" "));
            return None;
        }
        None => None,
    };
    let mut cmd: Vec<&str> = vec!["pactl", "load-module"];
    cmd.extend(args.iter().map(|s| s.as_str()));
    let (code, out, err) = run_mutating(&cmd);
    if code == 0 && py::isdigit(&out) {
        if let Ok(id) = out.parse::<i64>() {
            let mut g = d();
            g.managed_modules.push(id);
            if let Some(l) = link {
                g.module_links.insert(id, l);
            }
            return Some(id);
        }
    }
    println!("[WARN] pactl load-module {} failed: {}", args.join(" "), err);
    None
}

/// Registers the path link of a module that connects sound: a module-loopback (source= -> sink=) or a
/// module-remap-source (master= -> source_name=). None: the module connects nothing (a null sink, a card).
///
/// Why: user, 2026-12-19: "all pipewire and all hardware should be using SDP to signal connections". The loopbacks of
/// the routes are hops of the paths, and one that would close a loop is refused (wbs_plugin::path::link).
pub(crate) fn module_link(args: &[String]) -> Option<Result<wbs_plugin::path::Link, String>> {
    let arg = |k: &str| args.iter().find_map(|a| a.strip_prefix(&format!("{k}=")).map(String::from));
    let (from, to) = match args.first().map(String::as_str) {
        Some("module-loopback") => (arg("source")?, arg("sink")?),
        Some("module-remap-source") => (arg("master")?, arg("source_name")?),
        _ => return None,
    };
    let what = format!("patchbay {} {from} -> {to}: pactl load-module", args[0]);
    Some(wbs_plugin::path::link(&from, &to, what))
}

/// Gives the ids of the modules in `pactl list short modules` whose arguments contain "wbs_", newest first.
///
/// Why: the teardown also removes the WBS modules of an earlier run that the patchbay does not manage now.
pub fn wbs_module_ids(mods_out: &str) -> Vec<i64> {
    let mut ids: Vec<i64> = tab_lines(mods_out)
        .into_iter()
        .filter(|p| p.len() >= 3 && p[2].contains("wbs_") && py::isdigit(p[0]))
        .filter_map(|p| p[0].parse().ok())
        .collect();
    ids.sort_unstable_by(|a, b| b.cmp(a));
    ids
}

/// Gives the file that keeps the desktop's sound output (picked while the TAP ran) across a restart.
///
/// Why: `keep_chosen_sink` writes it and `chosen_sink` reads it.
fn chosen_sink_file() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("default_sink.txt")
}

/// Keeps the sound output that the user picked while the TAP's sinks are up, for the next start.
///
/// Why: the user asked for it (user, 2026-12-07: "the reboot of the tap moves my audio out"). A restart puts the
/// pick back, and does not force "To Tap". When the TAP's sinks are not up, nothing is kept: that default is the
/// desktop's own, not a pick among the TAP's sinks.
fn keep_chosen_sink() {
    if cfg!(test) {
        return;
    }
    let (_, sinks_out, _) = run_cmd(&["pactl", "list", "short", "sinks"]);
    let up = tab_lines(&sinks_out).iter().any(|p| p.len() >= 2 && WBS_SINKS.iter().any(|(n, _, _)| *n == p[1]));
    let def = run_cmd(&["pactl", "get-default-sink"]).1.trim().to_string();
    // An internal bus (not for apps) is never a pick. When it was kept, each start put the desktop's sound into the
    // insert bus.
    if up && !def.is_empty() && !wbs_plugin::buses::is_internal_sink(&def) {
        let _ = std::fs::write(chosen_sink_file(), &def);
    }
}

/// Gives the output that `keep_chosen_sink` kept, when that sink is there now. Else it gives the TAP's input
/// ("To Tap").
///
/// Why: the restart and `guard_default_sink` put the default output back on the user's pick.
fn chosen_sink() -> String {
    let kept = std::fs::read_to_string(chosen_sink_file()).unwrap_or_default().trim().to_string();
    let (_, sinks_out, _) = run_cmd(&["pactl", "list", "short", "sinks"]);
    if !kept.is_empty() && !wbs_plugin::buses::is_internal_sink(&kept) && tab_lines(&sinks_out).iter().any(|p| p.len() >= 2 && p[1] == kept) {
        kept
    } else {
        "wbs_input_bus".to_string()
    }
}

/// Removes the whole topology: it keeps the user's pick, stops the generators, the transmitters, Discovery and the
/// MXL engine, sets the hardware sink as the default, unloads each wbs_ module and stops the meter readers.
///
/// Why: on shutdown and before a restart, the desktop's audio must play on the hardware again, with nothing of the
/// TAP left.
pub fn abandon_ship() {
    keep_chosen_sink();
    stop_test_tone();
    let _ = guard(|| services::aes67().stop_all());
    let _ = guard(|| services::discovery().stop_all());
    let _ = guard(|| services::mxl().stop());

    let mut phys = detect_physical_sink();
    if phys.is_empty() {
        phys = physical_sink();
    }
    if !phys.is_empty() {
        run_mutating(&["pactl", "set-default-sink", &phys]);
        move_all_streams_to(&phys);
    }

    let managed: Vec<i64> = std::mem::take(&mut d().managed_modules);
    for mod_id in managed.iter().rev() {
        run_mutating(&["pactl", "unload-module", &mod_id.to_string()]);
        d().module_links.remove(mod_id);
    }

    let (_, mods_out, _) = run_cmd(&["pactl", "list", "short", "modules"]);
    for mod_id in wbs_module_ids(&mods_out) {
        run_mutating(&["pactl", "unload-module", &mod_id.to_string()]);
    }

    // Stop all source meter readers.
    {
        let _g = state_lock();
        stop_bit_buddy();
        stop_test_tone();
        let mut g = d();
        for (_, slot) in g.source_procs.iter_mut() {
            if slot.alive {
                kill_pid(slot.pid, wbs_sys::SIGTERM);
            }
        }
        g.source_procs.clear();
    }

    println!(
        "[WARD BECK TAP] Teardown complete. Hardware sink restored: {}",
        if phys.is_empty() { "None" } else { &phys }
    );
}

/// The module types that Reset All removes when the patchbay does not manage them (stray virtual cards).
///
/// Why: other programs and old runs leave virtual cards that confuse the user's sound settings.
pub const STRAY_MODULE_TYPES: [&str; 7] = [
    "module-null-sink",
    "module-loopback",
    "module-remap-sink",
    "module-remap-source",
    "module-combine-sink",
    "module-virtual-sink",
    "module-virtual-source",
];
/// The pw-loopback names that Reset All keeps. Why: the XTM's banner-free bridge service is deliberate.
pub const KEEP_PW_LOOPBACK: [&str; 1] = ["XTM_Audio_Bridge"];

/// Reads the (pid, ppid, args) rows of `ps -o pid=,ppid=,args=`, in the order of ps.
///
/// Why: `stray_processes` needs the parent of each process. The parse is a separate function so that a test can
/// check it.
pub fn parse_ps(ps_out: &str) -> Vec<(u32, u32, String)> {
    let mut rows: Vec<(u32, u32, String)> = Vec::new();
    for line in ps_out.lines() {
        let mut it = line.trim().splitn(2, char::is_whitespace);
        let a = it.next().unwrap_or("");
        let rest = it.next().unwrap_or("").trim_start();
        let mut it2 = rest.splitn(2, char::is_whitespace);
        let b = it2.next().unwrap_or("");
        let args = it2.next().unwrap_or("").trim_start();
        if !args.is_empty() && py::isdigit(a) && py::isdigit(b) {
            if let (Ok(pid), Ok(ppid)) = (a.parse(), b.parse()) {
                if let Some(e) = rows.iter_mut().find(|r| r.0 == pid) {
                    *e = (pid, ppid, args.to_string());
                } else {
                    rows.push((pid, ppid, args.to_string()));
                }
            }
        }
    }
    rows
}

/// Gives the stray pw-loopback cards and the orphaned stream helpers among the ps rows (`me`: our pid).
///
/// Why: Reset All stops them. A helper is orphaned when its parent is init or systemd.
pub fn stray_processes(rows: &[(u32, u32, String)], me: u32) -> Vec<(u32, String)> {
    let mut out = Vec::new();
    for (pid, ppid, args) in rows {
        if *pid == me {
            continue;
        }
        let first = args.split_whitespace().next().unwrap_or("");
        let exe = first.rsplit('/').next().unwrap_or("");
        let parent_args = rows.iter().find(|r| r.0 == *ppid).map(|r| r.2.as_str()).unwrap_or("");
        let orphaned = *ppid == 1 || parent_args.contains("systemd");
        let stray = match exe {
            "pw-loopback" => !KEEP_PW_LOOPBACK.iter().any(|k| args.contains(k)),
            "parec" | "pacat" | "pw-cat" | "pw-play" | "pw-record" => *ppid != me && orphaned,
            _ => false,
        };
        if stray {
            out.push((*pid, args.clone()));
        }
    }
    out
}

/// Does Reset All: it stops each generator, removes each stray virtual card and process, then makes the WBS patch
/// again. The generators stay off until the user starts them again. It gives {generators, modules, processes}.
///
/// Why: the user must be able to clear a confused audio system with one click and see what was stopped.
pub fn reset_all() -> Value {
    let mut generators: Vec<String> = Vec::new();
    let mut modules: Vec<String> = Vec::new();
    let mut processes: Vec<String> = Vec::new();
    let me = std::process::id();
    if services::receivers().stop_point() {
        processes.push("test point lifted".into());
    }
    if services::receivers().stop_receivers() {
        processes.push("network / MoIP receivers stopped".into());
    }

    {
        let _g = state_lock();
        if test_tone_active() {
            generators.push("POD-33 test tone".into());
        }
        stop_test_tone();
        if bitbuddy_active() {
            generators.push("M452S Bit Buddy".into());
        }
        stop_bit_buddy();
    }
    if let Some(tx) = guard(|| services::aes67().stop_all()) {
        generators.extend(tx);
    }
    if let Some(tx) = guard(|| services::discovery().stop_all()) {
        generators.extend(tx);
    }
    match guard(|| services::mxl().stop_generators()) {
        Some(g) => generators.extend(g),
        None => println!("[WARN] MXL generator stop failed: panic"),
    }
    if dry_run() {
        println!("[DRY RUN] POST http://127.0.0.1:9600/pipeline/stop");
    } else if services::cbc().post_raw("http://127.0.0.1:9600/pipeline/stop", b"{}", 1.5).is_ok() {
        generators.push("CBC MXL test generator".into());
        services::cbc().poll_generator();
    }

    // The stray virtual cards: the pactl modules that the patchbay does not manage.
    {
        let _g = state_lock();
        let (_, mods_out, _) = run_cmd(&["pactl", "list", "short", "modules"]);
        for p in tab_lines(&mods_out) {
            if p.len() < 2 || !py::isdigit(p[0]) {
                continue;
            }
            let Ok(mid) = p[0].parse::<i64>() else { continue };
            let managed = d().managed_modules.contains(&mid);
            if STRAY_MODULE_TYPES.contains(&p[1]) && !managed {
                let (code, _, _) = run_mutating(&["pactl", "unload-module", &mid.to_string()]);
                if code == 0 {
                    let arg = if p.len() > 2 { p[2] } else { "" };
                    modules.push(format!("{} {}", p[1], arg).trim().to_string());
                }
            }
        }
    }

    // The stray processes: pw-loopback cards and orphaned stream helpers.
    let user_id = wbs_sys::user_id();
    let (_, ps_out, _) = run_cmd(&["ps", "-u", &user_id, "-o", "pid=,ppid=,args="]);
    for (pid, args) in stray_processes(&parse_ps(&ps_out), me) {
        if _kill_pid(pid) {
            processes.push(format!("{} {}", pid, py::head(&args, 90)));
        }
    }

    thread::sleep(Duration::from_millis(300)); // Let PipeWire drop the removed nodes.
    {
        let _g = state_lock();
        refresh_sources();
        let mut g = d();
        let live: HashSet<String> = g
            .available_sources
            .iter()
            .filter_map(|s| sget(s, "name").and_then(|n| n.as_str()).map(String::from))
            .collect();
        let gone: Vec<String> = g.source_procs.iter().map(|(n, _)| n.clone()).filter(|n| !live.contains(n)).collect();
        for name in gone {
            g.retired.insert(name.clone());
            if let Some(i) = g.source_procs.iter().position(|(n, _)| *n == name) {
                let (_, slot) = g.source_procs.remove(i);
                if slot.alive {
                    kill_pid(slot.pid, wbs_sys::SIGTERM);
                }
            }
            g.source_meters.shift_remove(&name);
            g.source_threads.remove(&name);
            processes.push(format!("meter reader for {name}"));
        }
        drop(g);
        apply_routes();
    }

    println!(
        "[WARD BECK TAP] Reset All: {} generators killed, {} stray modules + {} stray processes destroyed",
        generators.len(),
        modules.len(),
        processes.len()
    );
    json!({"generators": generators, "modules": modules, "processes": processes})
}


/// Gives the module-null-sink arguments of one WBS sink. The internal points (SURROUND_SINKS) are 5.1; the others
/// are stereo, as PipeWire makes them.
///
/// Why: the description is what the desktop's sound settings list. ASCII only: pactl refuses non-ASCII in module
/// arguments.
pub fn null_sink_args(name: &str, desc: &str, nick: &str) -> Vec<String> {
    let mut a = vec!["module-null-sink".to_string(), format!("sink_name={name}")];
    if SURROUND_SINKS.contains(&name) {
        a.push("channels=6".to_string());
        a.push(format!("channel_map={MAP_51}"));
    }
    // The internal buses (not for apps) get the lowest priority, so that the session manager never makes one the
    // default output.
    let low = if wbs_plugin::buses::is_internal_sink(name) { " priority.session=0 priority.driver=0" } else { "" };
    a.push(format!("sink_properties='device.description=\"{desc}\" node.nick=\"{nick}\" device.icon_name=audio-card{low}'"));
    a
}

/// Puts the desktop's default output back on the user's pick (else "To Tap") when it is one of the TAP's internal
/// buses, and writes a warning.
///
/// Why: something outside the TAP (a session manager, a desktop mixer) can move the default output there. Then the
/// apps would play into the insert bus.
pub fn guard_default_sink() {
    if cfg!(test) || dry_run() {
        return;
    }
    let def = run_cmd(&["pactl", "get-default-sink"]).1.trim().to_string();
    if wbs_plugin::buses::is_internal_sink(&def) {
        let out = chosen_sink();
        wbs_log::warn("patchbay", &format!("the default output was {def} (internal, not for apps): back to {out}"));
        run_mutating(&["pactl", "set-default-sink", &out]);
    }
}

/// Removes the whole topology and makes it again from zero: the sinks, the default output, the sources, the routes,
/// HW 1 to the speakers and the MXL engine.
///
/// Why: the Tap does this when it starts, and POST /api/restart does it on request.
pub fn full_restart() {
    let _g = state_lock();
    abandon_ship();
    thread::sleep(Duration::from_millis(250));

    d().routes = [true; 4];
    let phys = detect_physical_sink();
    d().physical_sink = phys.clone();

    for (name, desc, nick) in WBS_SINKS {
        load_module(&null_sink_args(name, desc, nick));
    }

    // The output picked before the restart, else "To Tap".
    let out = chosen_sink();
    run_mutating(&["pactl", "set-default-sink", &out]);
    move_all_streams_to(&out);
    // An old pick of an internal bus goes away with this. The next keep writes a good one.
    guard_default_sink();
    refresh_sources();
    set_selected_source("wbs_input_bus.monitor");
    apply_routes();
    // HW 1 plays on the speakers until the hardware grid sets a different link.
    let hw1 = format!("{HW1}.monitor");
    let hw = services::hardware();
    if !phys.is_empty() && !hw.has_link_from(&hw1) {
        if let Err(e) = hw.set(&hw1, &phys, true) {
            wbs_log::warn("hw", &format!("HW 1 -> {phys}: {e}"));
        }
    }

    // Start the MXL engine's continuous rings.
    let sel = selected_source();
    if guard(|| services::mxl().start(&sel)).is_none() {
        println!("[WARN] MXL Engine start failed: panic");
    }

    println!("[WARD BECK TAP] Topology active. Source={sel} -> Speakers={phys}");
}
