// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The WBS (Ward-Beck Systems) topology: the null sinks, the physical sink, the PipeWire modules, Reset All, the full restart and the
//! teardown ("abandon ship").
//!
//! Why a separate file: to build and remove the topology is one job, apart from the source list (sources.rs) and the
//! routes (routes.rs). lib.rs re-exports the pub functions; plugin.rs calls `full_restart`, `reset_all` and
//! `abandon_ship`; routes.rs calls `load_module`; watchdog.rs calls `guard_default_sink`.

use crate::bitbuddy::stop_bit_buddy;
use crate::routes::apply_routes;
use crate::sources::{refresh_sources, field_of};
use crate::tone::stop_test_tone;
use crate::{
    _kill_process, bitbuddy_active, patchbay_data, kill_process, physical_sink, selected_source, set_selected_source, tab_lines,
    test_tone_active, HW1, MAP_51, SURROUND_SINKS, WBS_SINKS,
};
use serde_json::{json, Value};
use std::collections::HashSet;
use std::thread;
use std::time::Duration;
use wbs_common::pactl::{run_command, run_mutating};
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
            .any(|word| low.contains(word))
}

/// Picks the physical sink from the output of `pactl list short sinks` and the default sink.
///
/// Why: the speakers must be a real card. The order: ALSA (Advanced Linux Sound Architecture) hardware, Bluetooth, the default sink, any real sink.
pub fn pick_physical_sink(sinks_out: &str, default_sink: impl FnOnce() -> String) -> String {
    let sink_names: Vec<&str> = tab_lines(sinks_out)
        .into_iter()
        .filter(|parts| parts.len() >= 2 && !parts[1].is_empty())
        .map(|parts| parts[1])
        .collect();
    // Priority 1: a real ALSA hardware output (for example alsa_output.pci-*).
    if let Some(name) = sink_names.iter().find(|candidate| candidate.starts_with("alsa_output.") && !is_virtual_sink(candidate)) {
        return name.to_string();
    }
    // Priority 2: a Bluetooth speaker or headphones.
    if let Some(name) = sink_names.iter().find(|candidate| candidate.starts_with("bluez_output.") && !is_virtual_sink(candidate)) {
        return name.to_string();
    }
    // Priority 3: the default sink, when it is not virtual.
    let default = default_sink();
    if !default.is_empty() && !is_virtual_sink(&default) {
        return default;
    }
    // Priority 4: any sink that is not virtual.
    if let Some(name) = sink_names.iter().find(|candidate| !is_virtual_sink(candidate)) {
        return name.to_string();
    }
    sink_names.first().map(|name| name.to_string()).unwrap_or_default()
}

/// Finds the physical sink now (it runs pactl). Why: the restart and the teardown need the speakers.
pub fn detect_physical_sink() -> String {
    let (_, sinks_out, _) = run_command(&["pactl", "list", "short", "sinks"]);
    pick_physical_sink(&sinks_out, || run_command(&["pactl", "get-default-sink"]).1)
}

/// Moves each playing stream to `target_sink`. Why: after the restart or the teardown, the apps must play where the
/// default output now is.
pub fn move_all_streams_to(target_sink: &str) {
    if target_sink.is_empty() {
        return;
    }
    let (_, inputs_out, _) = run_command(&["pactl", "list", "short", "sink-inputs"]);
    for parts in tab_lines(&inputs_out) {
        if parts[0].parse::<u32>().is_ok() {
            run_mutating(&["pactl", "move-sink-input", parts[0], target_sink]);
        }
    }
}

/// Loads a PipeWire / PulseAudio module and keeps its id as managed. A failure gives a warning and None.
///
/// Why: the teardown unloads only the modules that the patchbay loaded.
pub fn load_module(arguments: &[String]) -> Option<i64> {
    // A module that connects sound is a link of the paths first; a loop (feedback) is not loaded.
    let link = match module_link(arguments) {
        Some(Ok(held)) => Some(held),
        Some(Err(error)) => {
            println!("[SAFEGUARD] pactl load-module {} not loaded: {error}", arguments.join(" "));
            return None;
        }
        None => None,
    };
    let mut command: Vec<&str> = vec!["pactl", "load-module"];
    command.extend(arguments.iter().map(|argument| argument.as_str()));
    let (code, out, error_text) = run_mutating(&command);
    if code == 0 && out.parse::<u32>().is_ok() {
        if let Ok(id) = out.parse::<i64>() {
            let mut data = patchbay_data();
            data.managed_modules.push(id);
            if let Some(held_link) = link {
                data.module_links.insert(id, held_link);
            }
            return Some(id);
        }
    }
    println!("[WARN] pactl load-module {} failed: {}", arguments.join(" "), error_text);
    None
}

/// Registers the path link of a module that connects sound: a module-loopback (source= -> sink=) or a
/// module-remap-source (master= -> source_name=). None: the module connects nothing (a null sink, a card).
///
/// Why: user, 2026-12-19: "all pipewire and all hardware should be using SDP to signal connections". The loopbacks of
/// the routes are hops of the paths, and one that would close a loop is refused (wbs_plugin::path::link).
pub(crate) fn module_link(arguments: &[String]) -> Option<Result<wbs_plugin::path::Link, String>> {
    let argument_value = |key: &str| arguments.iter().find_map(|argument| argument.strip_prefix(&format!("{key}=")).map(String::from));
    let (from, to) = match arguments.first().map(String::as_str) {
        Some("module-loopback") => (argument_value("source")?, argument_value("sink")?),
        Some("module-remap-source") => (argument_value("master")?, argument_value("source_name")?),
        _ => return None,
    };
    let what = format!("patchbay {} {from} -> {to}: pactl load-module", arguments[0]);
    Some(wbs_plugin::path::link(&from, &to, what))
}

/// Gives the ids of the modules in `pactl list short modules` whose arguments contain "wbs_", newest first.
///
/// Why: the teardown also removes the WBS modules of an earlier run that the patchbay does not manage now.
pub fn wbs_module_identifiers(modules_out: &str) -> Vec<i64> {
    let mut identifiers: Vec<i64> = tab_lines(modules_out)
        .into_iter()
        .filter(|parts| parts.len() >= 3 && parts[2].contains("wbs_") && parts[0].parse::<u32>().is_ok())
        .filter_map(|parts| parts[0].parse().ok())
        .collect();
    identifiers.sort_unstable_by(|first, second| second.cmp(first));
    identifiers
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
    let (_, sinks_out, _) = run_command(&["pactl", "list", "short", "sinks"]);
    let up = tab_lines(&sinks_out).iter().any(|parts| parts.len() >= 2 && WBS_SINKS.iter().any(|(name, _, _)| *name == parts[1]));
    let default = run_command(&["pactl", "get-default-sink"]).1.trim().to_string();
    // An internal bus (not for apps) is never a pick. When it was kept, each start put the desktop's sound into the
    // insert bus.
    if up && !default.is_empty() && !wbs_plugin::buses::is_internal_sink(&default) {
        let _ = std::fs::write(chosen_sink_file(), &default);
    }
}

/// Gives the output that `keep_chosen_sink` kept, when that sink is there now. Else it gives the TAP's input
/// ("To Tap").
///
/// Why: the restart and `guard_default_sink` put the default output back on the user's pick.
fn chosen_sink() -> String {
    let kept = std::fs::read_to_string(chosen_sink_file()).unwrap_or_default().trim().to_string();
    let (_, sinks_out, _) = run_command(&["pactl", "list", "short", "sinks"]);
    if !kept.is_empty() && !wbs_plugin::buses::is_internal_sink(&kept) && tab_lines(&sinks_out).iter().any(|parts| parts.len() >= 2 && parts[1] == kept) {
        kept
    } else {
        "wbs_input_bus".to_string()
    }
}

/// Removes the whole topology: it keeps the user's pick, stops the generators, the transmitters, Discovery and the
/// MXL (Media eXchange Layer) engine, sets the hardware sink as the default, unloads each wbs_ module and stops the meter readers.
///
/// Why: on shutdown and before a restart, the desktop's audio must play on the hardware again, with nothing of the
/// TAP left.
pub fn abandon_ship() {
    keep_chosen_sink();
    stop_test_tone();
    let _ = guard(|| services::aes67().stop_all());
    let _ = guard(|| services::discovery().stop_all());
    let _ = guard(|| services::mxl().stop());

    let mut physical = detect_physical_sink();
    if physical.is_empty() {
        physical = physical_sink();
    }
    if !physical.is_empty() {
        run_mutating(&["pactl", "set-default-sink", &physical]);
        move_all_streams_to(&physical);
    }

    let managed: Vec<i64> = std::mem::take(&mut patchbay_data().managed_modules);
    for module_id in managed.iter().rev() {
        run_mutating(&["pactl", "unload-module", &module_id.to_string()]);
        patchbay_data().module_links.remove(module_id);
    }

    let (_, modules_out, _) = run_command(&["pactl", "list", "short", "modules"]);
    for module_id in wbs_module_identifiers(&modules_out) {
        run_mutating(&["pactl", "unload-module", &module_id.to_string()]);
    }

    // Stop all source meter readers.
    {
        let _state = state_lock();
        stop_bit_buddy();
        stop_test_tone();
        let mut data = patchbay_data();
        for (_, slot) in data.source_processes.iter_mut() {
            if slot.alive {
                kill_process(slot.process_id, wbs_sys::SIGTERM);
            }
        }
        data.source_processes.clear();
    }

    println!(
        "[WARD BECK TAP] Teardown complete. Hardware sink restored: {}",
        if physical.is_empty() { "None" } else { &physical }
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
/// The pw-loopback names that Reset All keeps. Why: the XTM (Ward-Beck XTM console)'s banner-free bridge service is deliberate.
pub const KEEP_PIPEWIRE_LOOPBACK: [&str; 1] = ["XTM_Audio_Bridge"];

/// Reads the (process identifier, parent process identifier, arguments) rows of `ps -o pid=,ppid=,args=`, in the order of ps.
///
/// Why: `stray_processes` needs the parent of each process. The parse is a separate function so that a test can
/// check it.
pub fn parse_process_list(process_list_out: &str) -> Vec<(u32, u32, String)> {
    let mut rows: Vec<(u32, u32, String)> = Vec::new();
    for line in process_list_out.lines() {
        let mut words = line.trim().splitn(2, char::is_whitespace);
        let process_text = words.next().unwrap_or("");
        let rest = words.next().unwrap_or("").trim_start();
        let mut rest_words = rest.splitn(2, char::is_whitespace);
        let parent_text = rest_words.next().unwrap_or("");
        let arguments = rest_words.next().unwrap_or("").trim_start();
        if !arguments.is_empty() && process_text.parse::<u32>().is_ok() && parent_text.parse::<u32>().is_ok() {
            if let (Ok(process_id), Ok(parent_process_id)) = (process_text.parse(), parent_text.parse()) {
                if let Some(entry) = rows.iter_mut().find(|row| row.0 == process_id) {
                    *entry = (process_id, parent_process_id, arguments.to_string());
                } else {
                    rows.push((process_id, parent_process_id, arguments.to_string()));
                }
            }
        }
    }
    rows
}

/// Gives the stray pw-loopback cards and the orphaned stream helpers among the ps rows (`me`: our process identifier).
///
/// Why: Reset All stops them. A helper is orphaned when its parent is `init` or `systemd`.
pub fn stray_processes(rows: &[(u32, u32, String)], own_process_id: u32) -> Vec<(u32, String)> {
    let mut out = Vec::new();
    for (process_id, parent_process_id, arguments) in rows {
        if *process_id == own_process_id {
            continue;
        }
        let first = arguments.split_whitespace().next().unwrap_or("");
        let executable = first.rsplit('/').next().unwrap_or("");
        let parent_arguments = rows.iter().find(|row| row.0 == *parent_process_id).map(|row| row.2.as_str()).unwrap_or("");
        let orphaned = *parent_process_id == 1 || parent_arguments.contains("systemd");
        let stray = match executable {
            "pw-loopback" => !KEEP_PIPEWIRE_LOOPBACK.iter().any(|kept| arguments.contains(kept)),
            "parec" | "pacat" | "pw-cat" | "pw-play" | "pw-record" => *parent_process_id != own_process_id && orphaned,
            _ => false,
        };
        if stray {
            out.push((*process_id, arguments.clone()));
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
    let own_process_id = std::process::id();
    if services::receivers().stop_point() {
        processes.push("test point lifted".into());
    }
    if services::receivers().stop_receivers() {
        processes.push("network / MoIP receivers stopped".into());
    }
    // Reset All is a request to switch off: without this the receivers that were on would start again.
    let _ = guard(|| {
        for slot in services::receivers().receivers_status().as_object().into_iter().flatten().map(|(name, _)| name) {
            let _ = services::receivers().connect(slot, None, "");
        }
    });

    {
        let _state = state_lock();
        if test_tone_active() {
            generators.push("POD-33 test tone".into());
        }
        stop_test_tone();
        if bitbuddy_active() {
            generators.push("M452S Bit Buddy".into());
        }
        stop_bit_buddy();
    }
    if let Some(stopped) = guard(|| services::aes67().stop_all()) {
        generators.extend(stopped);
    }
    // Reset All is a request to switch off: without this the transmitters that were on would start again.
    let mut all_off = serde_json::Map::new();
    all_off.insert("all".into(), Value::Bool(false));
    let _ = guard(|| services::aes67().control(&all_off));
    if let Some(stopped) = guard(|| services::discovery().stop_all()) {
        generators.extend(stopped);
    }
    match guard(|| services::mxl().stop_generators()) {
        Some(stopped) => generators.extend(stopped),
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
        let _state = state_lock();
        let (_, modules_out, _) = run_command(&["pactl", "list", "short", "modules"]);
        for parts in tab_lines(&modules_out) {
            if parts.len() < 2 || parts[0].parse::<u32>().is_err() {
                continue;
            }
            let Ok(module_id) = parts[0].parse::<i64>() else { continue };
            let managed = patchbay_data().managed_modules.contains(&module_id);
            if STRAY_MODULE_TYPES.contains(&parts[1]) && !managed {
                let (code, _, _) = run_mutating(&["pactl", "unload-module", &module_id.to_string()]);
                if code == 0 {
                    let argument = if parts.len() > 2 { parts[2] } else { "" };
                    modules.push(format!("{} {}", parts[1], argument).trim().to_string());
                }
            }
        }
    }

    // The stray processes: pw-loopback cards and orphaned stream helpers.
    let user_id = wbs_sys::user_id();
    let (_, process_list_out, _) = run_command(&["ps", "-u", &user_id, "-o", "pid=,ppid=,args="]);
    for (process_id, arguments) in stray_processes(&parse_process_list(&process_list_out), own_process_id) {
        if _kill_process(process_id) {
            processes.push(format!("{} {}", process_id, arguments.chars().take(90).collect::<String>()));
        }
    }

    thread::sleep(Duration::from_millis(300)); // Let PipeWire drop the removed nodes.
    {
        let _state = state_lock();
        refresh_sources();
        let mut data = patchbay_data();
        let live: HashSet<String> = data
            .available_sources
            .iter()
            .filter_map(|source| field_of(source, "name").and_then(|name| name.as_str()).map(String::from))
            .collect();
        let gone: Vec<String> = data.source_processes.iter().map(|(name, _)| name.clone()).filter(|name| !live.contains(name)).collect();
        for name in gone {
            data.retired.insert(name.clone());
            if let Some(index) = data.source_processes.iter().position(|(source_name, _)| *source_name == name) {
                let (_, slot) = data.source_processes.remove(index);
                if slot.alive {
                    kill_process(slot.process_id, wbs_sys::SIGTERM);
                }
            }
            data.source_meters.shift_remove(&name);
            data.source_threads.remove(&name);
            processes.push(format!("meter reader for {name}"));
        }
        drop(data);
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
/// Why: the description is what the desktop's sound settings list. ASCII (American Standard Code for Information Interchange) only: pactl refuses non-ASCII in module
/// arguments.
pub fn null_sink_arguments(name: &str, description: &str, nick: &str) -> Vec<String> {
    let mut arguments = vec!["module-null-sink".to_string(), format!("sink_name={name}")];
    if SURROUND_SINKS.contains(&name) {
        arguments.push("channels=6".to_string());
        arguments.push(format!("channel_map={MAP_51}"));
    }
    // The internal buses (not for apps) get the lowest priority, so that the session manager never makes one the
    // default output.
    let low = if wbs_plugin::buses::is_internal_sink(name) { " priority.session=0 priority.driver=0" } else { "" };
    arguments.push(format!("sink_properties='device.description=\"{description}\" node.nick=\"{nick}\" device.icon_name=audio-card{low}'"));
    arguments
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
    let default = run_command(&["pactl", "get-default-sink"]).1.trim().to_string();
    if wbs_plugin::buses::is_internal_sink(&default) {
        let out = chosen_sink();
        wbs_log::warn("patchbay", &format!("the default output was {default} (internal, not for apps): back to {out}"));
        run_mutating(&["pactl", "set-default-sink", &out]);
    }
}

/// Removes the whole topology and makes it again from zero: the sinks, the default output, the sources, the routes,
/// hardware 1 to the speakers and the MXL engine.
///
/// Why: the Tap does this when it starts, and POST /api/restart does it on request.
pub fn full_restart() {
    let _state = state_lock();
    abandon_ship();
    thread::sleep(Duration::from_millis(250));

    patchbay_data().routes = [true; 4];
    let physical = detect_physical_sink();
    patchbay_data().physical_sink = physical.clone();

    for (name, description, nick) in WBS_SINKS {
        load_module(&null_sink_arguments(name, description, nick));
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
    // hardware 1 plays on the speakers until the hardware grid sets a different link.
    let hardware_1 = format!("{HW1}.monitor");
    let hardware = services::hardware();
    if !physical.is_empty() && !hardware.has_link_from(&hardware_1) {
        if let Err(error) = hardware.set(&hardware_1, &physical, true) {
            wbs_log::warn("hw", &format!("HW 1 -> {physical}: {error}"));
        }
    }

    // Start the MXL engine's continuous rings.
    let selected = selected_source();
    if guard(|| services::mxl().start(&selected)).is_none() {
        println!("[WARN] MXL Engine start failed: panic");
    }

    println!("[WARD BECK TAP] Topology active. Source={selected} -> Speakers={physical}");
}
