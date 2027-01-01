// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The API (Application Programming Interface) of the transmitters: status, devices, start, stop, rename, quality, the batch and the profile changes.
//!
//! Why a separate file: to switch the transmitters is one job, apart from the table (transmitters.rs) and the sender
//! (sender.rs). plugin.rs calls these functions for GET and POST /api/aes67 and /api/batch.

use std::net::SocketAddrV4;
use crate::information::{ensure_information_watch, routed, sdp_information, tapes};
use crate::quality::Quality;
use crate::remembered;
use crate::ravenna::{bonjour_register, bonjour_unregister, RTSP};
use crate::sap::{ensure_sap_thread, send_sap, GOODBYE};
use crate::sdp::information_line;
use crate::sender::{sender, Counters};
use crate::transmitters::{adopt, finished_status, state, Describer, State, Transmitter};
use crate::{dry_run, no_bonjour, on_demand, port, ptime_text, sanitize_name, sap_on, SAP_GROUP, SAP_PORT};
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};
use wbs_plugin::services;

/// Gives each transmitter as a device of the plugin: the MXL (Media eXchange Layer) flow it sends, its group:port and SAP (Session Announcement Protocol) name.
///
/// Why: GET /api/plugins lists each device. The function reads the table as it is: it adopts no new flow, makes
/// no SDP (Session Description Protocol) and does no I/O.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let state_table = state().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let port = port();
    state_table.transmitters
        .iter()
        .map(|transmitter| {
            let specification = &transmitter.specification;
            let on = transmitter.running.load(Ordering::Acquire);
            wbs_plugin::Device {
                id: specification.id.clone(),
                label: specification.label.clone(),
                kind: "transmitter".into(),
                on,
                writes: Vec::new(),
                reads: vec![specification.flow.clone()],
                endpoints: vec![format!("/api/aes67#{}", specification.id)],
                extra: json!({
                    "group": transmitter.group.to_string(), "port": port, "group_port": format!("{}:{port}", transmitter.group),
                    "sap": transmitter.name, "enabled": on, "engine": specification.engine.name(), "by_id": specification.index + 1,
                    "channels": specification.channels, "channel_first": specification.channel_first, "sample_rate": specification.sample_rate,
                    "error": transmitter.error.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone(),
                }),
            }
        })
        .collect()
}

/// What a reader asks of the status: only these transmitter keys, only these transmitters. None: all of them.
///
/// Why: the whole status is about 330 kilobytes (120 transmitters with their SDPs); the TX-8 polls it each second and reads
/// six keys (XTM (Ward-Beck XTM console)#42). `?fields=flow_id,running&flow=a,b` on GET, `"fields"` and `"flow"` in a POST body.
#[derive(Default, Debug, PartialEq)]
pub struct Pick {
    pub fields: Option<Vec<String>>,
    pub flows: Option<Vec<String>>,
}

impl Pick {
    /// Gives the pick of a caller that reads no SDP and no signal path: the keys that say what each transmitter is and
    /// does. Why: the answer to another plugin (plugin.rs, `control`).
    pub fn short() -> Pick {
        let keys = ["flow_id", "name", "version", "running", "idle", "blocked", "multicast_ip", "port", "error"];
        Pick { fields: Some(keys.iter().map(|key| key.to_string()).collect()), flows: None }
    }

    /// Reads `fields` and `flow` from a query. Why: GET /api/aes67.
    pub fn from_query(query: &str) -> Pick {
        Pick { fields: wbs_plugin::reply::query_list(query, "fields"), flows: wbs_plugin::reply::query_list(query, "flow") }
    }

    /// Reads `fields` and `flow` from a POST body: a comma list or a list of strings. Why: the answer of a POST.
    pub fn from_body(body: &serde_json::Map<String, Value>) -> Pick {
        let list = |key: &str| -> Option<Vec<String>> {
            match body.get(key)? {
                Value::String(text) => Some(text.split(',').map(|item| item.trim().to_string()).filter(|item| !item.is_empty()).collect()),
                Value::Array(items) => Some(items.iter().filter_map(|item| item.as_str().map(str::to_string)).collect()),
                _ => None,
            }
        };
        Pick { fields: list("fields"), flows: list("flow") }
    }
}

/// Gives the status of all transmitters, the PTP (Precision Time Protocol) leader, the announce state and GStreamer. Adopts the new
/// on-demand flows first.
///
/// Why: GET /api/aes67 and the reply of each POST.
pub fn status() -> Value {
    status_pick(&Pick::default())
}

/// Gives the status with only the transmitters and keys of `pick`. The top keys are always all there (they are small).
///
/// Why: a reader that needs a few keys asks for them alone (XTM#42).
pub fn status_pick(pick: &Pick) -> Value {
    let leader = services::aoip().ptp_leader();
    let fields = pick.fields.as_deref();
    // The table is held for the copy only: the SDPs and the paths are made after it (transmitters.rs, `Describer`).
    let parts: Vec<(Value, Option<Describer>)> = {
        let mut state_table = state().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        adopt(&mut state_table);
        state_table
            .transmitters
            .iter()
            .filter(|transmitter| pick.flows.as_ref().is_none_or(|flows| flows.iter().any(|flow| flow == transmitter.id())))
            .map(|transmitter| transmitter.status_parts(fields))
            .collect()
    };
    let transmitter_list: Vec<Value> = parts.into_iter().map(|(status, describer)| finished_status(status, describer, fields)).collect();
    json!({
        // The PTP leader that the SDPs name (ts-refclk), or null: the Tap hears no PTP.
        "ptp_leader": leader.map(|(grandmaster, domain)| json!({"identity": grandmaster.to_uppercase().replace(':', "-"), "domain": domain})),
        "sap_group": format!("{SAP_GROUP}:{SAP_PORT}"),
        "dry_run": dry_run(),
        // The install profile: why no transmitter can start now (the XTM keys show the yellow dot alarm), or null.
        "refused": wbs_common::profile::refuse_transmit(),
        // Announcing is allowed now (SAP, Bonjour, RTSP (Real Time Streaming Protocol)): from the install profile, WBS_DRY_RUN and WBS_AES67_SAP.
        "announce": sap_on() && !no_bonjour(),
        "sap": sap_on(),
        // The RTSP responder that Bonjour points to, or null: not started yet, a dry run or no port.
        "rtsp_port": RTSP.get().copied().flatten(),
        // The ipMXL-67-30-gst streamer: is GStreamer installed (the twins need it)?
        "ipmxl": services::ipmxl().status(),
        "transmitters": transmitter_list,
    })
}

/// Gives true when a running transmitter keeps the Tap awake (wbs_common::demand). None while the lock is busy.
///
/// Why: what a transmitter sends must continue with no page open. The house timecode (wbs-ltc-*) does not count,
/// because its rings are always written. The function never waits for the lock.
pub fn holds_awake() -> Option<bool> {
    let state_table = state().try_lock().ok()?;
    Some(state_table.transmitters.iter().any(|transmitter| transmitter.running.load(Ordering::Acquire) && !transmitter.specification.flow.starts_with("wbs-ltc")))
}

/// Gives true when a transmitter runs. Why: the SAP thread ends when none runs.
pub fn any_running() -> bool {
    state().lock().unwrap().transmitters.iter().any(|transmitter| transmitter.running.load(Ordering::Acquire))
}

/// Starts transmitter `i`: resets its counters, starts its sender thread, registers Bonjour and announces on SAP.
///
/// Why: each path that starts a transmitter ends here (API, batch, autostart, restore). The install profile can
/// refuse it here.
pub(crate) fn start_transmitter(state_table: &mut State, transmitter_index: usize) {
    let transmitter = &mut state_table.transmitters[transmitter_index];
    if transmitter.running.load(Ordering::Acquire) {
        return;
    }
    // The last check of the install profile (and of TEST MODE for a test transmitter): restores, autostart
    // (WBS_AES67=all) and each other path end here.
    if let Some(why) = refuse_specification(&transmitter.specification) {
        *transmitter.error.lock().unwrap() = Some(format!("refused by {why}"));
        return;
    }
    if let Some(handle) = transmitter.thread.take() {
        let _ = handle.join();
    }
    *transmitter.error.lock().unwrap() = None;
    transmitter.packets.store(0, Ordering::Relaxed);
    transmitter.underruns.store(0, Ordering::Relaxed);
    transmitter.trims.store(0, Ordering::Relaxed);
    transmitter.rate.store(1.0f64.to_bits(), Ordering::Relaxed);
    transmitter.idle.store(false, Ordering::Relaxed);
    transmitter.blocked.store(false, Ordering::Relaxed);
    transmitter.impairments.reset();
    transmitter.running.store(true, Ordering::Release);
    transmitter.started_at = Some(wbs_common::now_seconds());
    transmitter.information = sdp_information(&transmitter.specification, Quality::from_number(transmitter.quality.load(Ordering::Relaxed)));
    ensure_information_watch();
    let counters = Counters {
        running: transmitter.running.clone(),
        idle: transmitter.idle.clone(),
        blocked: transmitter.blocked.clone(),
        packets: transmitter.packets.clone(),
        underruns: transmitter.underruns.clone(),
        trims: transmitter.trims.clone(),
        rate: transmitter.rate.clone(),
        error: transmitter.error.clone(),
        quality: transmitter.quality.clone(),
        impairments: transmitter.impairments.clone(),
    };
    let (specification, destination) = (transmitter.specification.clone(), SocketAddrV4::new(transmitter.group, port()));
    transmitter.thread = Some(wbs_common::spawn_named("aes67-tx", move || sender(specification, destination, counters)));
    let specification = &transmitter.specification;
    println!(
        "[AES67] TX {} -> {}:{} (L24/{}/{} {} ms, {})",
        specification.id, transmitter.group, port(), specification.sample_rate, specification.channels, ptime_text(specification.frames, specification.sample_rate), specification.engine.name()
    );
    bonjour_register(transmitter);
    // Announce now: the next round of the announcer can be up to 30 s away (it already runs for the other
    // transmitters).
    let already = state_table.sap_thread.as_ref().is_some_and(|handle| !handle.is_finished());
    if already {
        let transmitter = &state_table.transmitters[transmitter_index];
        send_sap(transmitter.id(), transmitter.version, &transmitter.sdp(), false);
    }
    ensure_sap_thread(state_table);
}

/// Stops transmitter `i`: ends its thread, removes its Bonjour record and sends a SAP deletion. Gives true when it ran.
///
/// Why: the API, the batch, the profile and the shutdown stop transmitters through this one function.
fn stop_transmitter(state_table: &mut State, transmitter_index: usize) -> bool {
    let transmitter = &mut state_table.transmitters[transmitter_index];
    let was = transmitter.running.swap(false, Ordering::AcqRel);
    if let Some(handle) = transmitter.thread.take() {
        let _ = handle.join();
    }
    transmitter.started_at = None;
    bonjour_unregister(transmitter);
    if was {
        send_sap(transmitter.id(), transmitter.version, &transmitter.sdp(), true);
        println!("[AES67] TX {} stopped", transmitter.id());
    }
    was
}

/// Renames transmitter `i` (None: the default name). A real change increases the version. A running transmitter
/// withdraws its old SAP announcement, announces the new one now and registers on Bonjour again.
///
/// Why: the receivers must see the new name at once.
fn rename_transmitter(state_table: &mut State, transmitter_index: usize, name: Option<String>) {
    let transmitter = &mut state_table.transmitters[transmitter_index];
    let name = name.unwrap_or_else(|| transmitter.specification.label.clone());
    if name == transmitter.name {
        return;
    }
    let on = transmitter.running.load(Ordering::Acquire);
    if on {
        send_sap(transmitter.id(), transmitter.version, &transmitter.sdp(), true);
        bonjour_unregister(transmitter);
    }
    println!("[AES67] TX {} renamed {:?} -> {:?}", transmitter.id(), transmitter.name, name);
    transmitter.name = name;
    transmitter.version = transmitter.version.wrapping_add(1);
    if on {
        send_sap(transmitter.id(), transmitter.version, &transmitter.sdp(), false);
        bonjour_register(transmitter);
    }
}

/// Gives the on / off state that a POST asks for: "enabled" when given; nothing for a rename alone; else a toggle
/// (a body with only flow_id).
///
/// Why: the console renames at each routing change. A rename must not switch a transmitter.
pub(crate) fn wanted_on(enabled: Option<bool>, has_name: bool, running: bool) -> Option<bool> {
    match enabled {
        Some(wanted) => Some(wanted),
        None if has_name => None,
        None => Some(!running),
    }
}

/// Gives true when this POST /api/aes67 body starts a transmitter (`all: true`, or a flow switched or toggled on).
/// A stop, a rename, a quality or routed_from alone does not.
///
/// Why: the plugin refuses a start with 409 when the install profile allows no transmitter.
pub fn would_start(body: &serde_json::Map<String, Value>) -> bool {
    if let Some(all) = body.get("all").and_then(Value::as_bool) {
        return all;
    }
    let Some(id) = body.get("flow_id").and_then(Value::as_str) else { return false };
    let running = state().lock().unwrap().transmitters.iter().find(|transmitter| transmitter.id() == id).is_some_and(|transmitter| transmitter.running.load(Ordering::Acquire));
    let has_name = body.contains_key("name") || body.get("quality").is_some_and(|quality| !quality.is_null());
    wanted_on(body.get("enabled").and_then(Value::as_bool), has_name, running) == Some(true)
}

/// Gives true for a test transmitter: one of the batch, or one that sends a test flow (Reference tones, Bit Spitters,
/// arpeggio). Why: TEST MODE holds these (Tap #10); the other transmitters follow the transmit gate only.
pub(crate) fn is_test(specification: &crate::transmitters::Specification) -> bool {
    specification.group.is_some() || wbs_common::profile::test_flow(&specification.flow)
}

/// Gives the reason why this transmitter cannot start now, or None. Why: start_tx asks it as its last check.
fn refuse_specification(specification: &crate::transmitters::Specification) -> Option<String> {
    if is_test(specification) {
        wbs_common::profile::refuse_test_signal()
    } else {
        wbs_common::profile::refuse_transmit()
    }
}

/// Gives the reason why this POST /api/aes67 body cannot start what it asks for, or None: the transmit gate, and
/// TEST MODE when it starts one test transmitter. Why: the plugin answers 409 before any change.
pub fn refuse_start(body: &serde_json::Map<String, Value>) -> Option<String> {
    if !would_start(body) {
        return None;
    }
    let id = body.get("flow_id").and_then(Value::as_str);
    let test = id.is_some_and(|id| state().lock().unwrap().transmitters.iter().any(|transmitter| transmitter.id() == id && is_test(&transmitter.specification)));
    if test {
        wbs_common::profile::refuse_test_signal()
    } else {
        wbs_common::profile::refuse_transmit()
    }
}

/// Gives true when this POST /api/batch body switches the batch on. Why: the plugin refuses it with 409 as above.
pub fn batch_would_start(body: &serde_json::Map<String, Value>) -> bool {
    match body.get("active") {
        Some(Value::Bool(active)) => *active,
        None | Some(Value::Null) => body.get("quality").is_none_or(Value::is_null) && !services::mxl().batch_active(),
        Some(_) => false,
    }
}

/// Serves POST /api/aes67: {"flow_id": "...", "enabled": true|false, "name": "...", "quality": "good|bad|ugly"},
/// or {"all": true|false}, or {"routed_from": {flow: [inputs]}}, or `{"tapes": {flow: {text, col}}}` (an empty text
/// takes the tape off). Gives the status.
///
/// Why: the XTM switches, renames and impairs the transmitters. Without "enabled", "name" or "quality", the
/// transmitter toggles. An empty (or null) name sets the default name.
pub fn control(body: &serde_json::Map<String, Value>) -> Result<Value, String> {
    control_pick(body, &Pick::default())
}

/// Does `control` and gives the status with only what `pick` asks for. Why: the POST of a TX-8 key reads six keys.
pub fn control_pick(body: &serde_json::Map<String, Value>, pick: &Pick) -> Result<Value, String> {
    let outcome = apply(body);
    remembered::persist(&state().lock().unwrap());
    outcome?;
    Ok(status_pick(pick))
}

/// Does the change of a control body (see `control`). Why: `control` and `control_pick` give different answers.
fn apply(body: &serde_json::Map<String, Value>) -> Result<(), String> {
    if let Some(entries) = body.get("tapes") {
        let entries = entries.as_object().ok_or("tapes: {flow: {text, col}}")?;
        let mut tape_table = tapes().lock().unwrap();
        for (flow, entry) in entries {
            let text: String = information_line(entry["text"].as_str().unwrap_or_default().to_string()).chars().take(48).collect();
            // A colour is one word (`#rrggbb`, `rgb(...)` without spaces, a name): no spaces in a=x-wbs-tape's first field.
            let colour: String = entry["col"].as_str().unwrap_or_default().chars().filter(|character| !character.is_whitespace()).take(32).collect();
            if text.is_empty() { tape_table.remove(flow); } else { tape_table.insert(flow.clone(), (text, colour)); }
        }
        if !body.contains_key("flow_id") && !body.contains_key("all") && !body.contains_key("routed_from") {
            drop(tape_table);
            return Ok(());
        }
    }
    if let Some(entries) = body.get("routed_from") {
        let entries = entries.as_object().ok_or("routed_from: {flow: [inputs]}")?;
        let mut routed_table = routed().lock().unwrap();
        for (flow, entry) in entries {
            let list: Vec<String> = entry
                .as_array()
                .ok_or("routed_from: each flow takes a list of inputs")?
                .iter()
                .filter_map(|input| input.as_str())
                .map(|input| information_line(input.to_string()).chars().take(64).collect())
                .filter(|input: &String| !input.is_empty())
                .take(16)
                .collect();
            routed_table.insert(flow.clone(), list);
        }
        if !body.contains_key("flow_id") && !body.contains_key("all") {
            drop(routed_table);
            return Ok(());
        }
    }
    {
        let mut state_table = state().lock().unwrap();
        if let Some(all) = body.get("all").and_then(|entry| entry.as_bool()) {
            for transmitter_index in 0..state_table.transmitters.len() {
                if all && state_table.transmitters[transmitter_index].specification.group.is_some() {
                    continue; // Only /api/batch switches the batch on (off: with the rest).
                }
                if all {
                    start_and_remember(&mut state_table, transmitter_index);
                } else {
                    stop_transmitter(&mut state_table, transmitter_index);
                }
            }
            if !all {
                remembered::forget_all();
                held().lock().unwrap().clear();
            }
        } else {
            let id = body.get("flow_id").and_then(|entry| entry.as_str()).ok_or("flow_id or all required")?;
            // A stop counts for a flow that is not in the table yet, too.
            if body.get("enabled").and_then(Value::as_bool) == Some(false) {
                remembered::forget(id);
                held().lock().unwrap().retain(|held_id| held_id != id);
            }
            if on_demand(id) {
                adopt(&mut state_table);
            }
            let transmitter_index = state_table.transmitters.iter().position(|transmitter| transmitter.id() == id).ok_or_else(|| format!("unknown flow {id}"))?;
            let name = match body.get("name") {
                None => None,
                Some(Value::Null) => Some(None),
                Some(Value::String(text)) => Some(sanitize_name(text)),
                Some(_) => return Err("name must be a string".into()),
            };
            let quality = match body.get("quality") {
                None | Some(Value::Null) => None,
                Some(Value::String(text)) => Some(Quality::parse(text).ok_or_else(|| format!("quality: {text} is not good | bad | ugly"))?),
                Some(_) => return Err("quality must be good | bad | ugly".into()),
            };
            let on = wanted_on(
                body.get("enabled").and_then(|entry| entry.as_bool()),
                name.is_some() || quality.is_some(),
                state_table.transmitters[transmitter_index].running.load(Ordering::Acquire),
            );
            remembered::prepare(&mut state_table.transmitters[transmitter_index]);
            if let Some(wanted_quality) = quality {
                let quality_index = Quality::ALL.iter().position(|listed| *listed == wanted_quality).unwrap() as u8;
                if state_table.transmitters[transmitter_index].quality.swap(quality_index, Ordering::AcqRel) != quality_index {
                    println!("[AES67] TX {} quality {}", state_table.transmitters[transmitter_index].id(), wanted_quality.name());
                }
            }
            if let Some(new_name) = name {
                rename_transmitter(&mut state_table, transmitter_index, new_name);
            }
            remembered::note(&state_table.transmitters[transmitter_index]);
            match on {
                Some(true) => {
                    services::mxl().wake_generator(&state_table.transmitters[transmitter_index].specification.flow.clone());
                    start_and_remember(&mut state_table, transmitter_index)
                }
                Some(false) => {
                    stop_transmitter(&mut state_table, transmitter_index);
                    remembered::forget(id);
                    held().lock().unwrap().retain(|held_id| held_id != id);
                }
                None => {}
            }
        }
    }
    Ok(())
}

/// Gives the state of the batch: its synths (mxl) and its transmitters, in table order. Why: GET /api/batch.
pub fn batch_status() -> Value {
    let state_table = state().lock().unwrap();
    let transmitter_list: Vec<&Transmitter> = state_table.transmitters.iter().filter(|transmitter| transmitter.specification.group.is_some()).collect();
    json!({
        "active": services::mxl().batch_active(),
        "running": transmitter_list.iter().any(|transmitter| transmitter.running.load(Ordering::Acquire)),
        "dry_run": dry_run(),
        "refused": wbs_common::profile::refuse_test_signal(),
        "flows": transmitter_list.iter().map(|transmitter| {
            let specification = &transmitter.specification;
            json!({
                "flow_id": specification.id,
                "name": transmitter.name,
                "multicast_ip": transmitter.group.to_string(),
                "channels": specification.channels,
                "sample_rate": specification.sample_rate,
                "ptime_ms": ptime_text(specification.frames, specification.sample_rate).parse::<f64>().unwrap_or(1.0),
                "running": transmitter.running.load(Ordering::Acquire),
                "idle": transmitter.is_idle(),
                "blocked": transmitter.is_blocked(),
                "packets": transmitter.packets.load(Ordering::Relaxed),
                "quality": Quality::from_number(transmitter.quality.load(Ordering::Relaxed)).name(),
                "error": transmitter.error.lock().unwrap().clone(),
            })
        }).collect::<Vec<_>>(),
    })
}

/// Serves POST /api/batch: {"active": true|false, "quality": "good|bad|ugly"?}. Gives the batch state.
///
/// Why: the XTM switches each batch synthesizer and transmitter on (SAP announces each at once) or off (SAP deletions).
/// The quality goes to all of them. Without "active", the batch toggles (except when only the quality is given).
pub fn batch_control(body: &serde_json::Map<String, Value>) -> Result<Value, String> {
    let quality = match body.get("quality") {
        None | Some(Value::Null) => None,
        Some(Value::String(wanted_quality)) => Some(Quality::parse(wanted_quality).ok_or_else(|| format!("quality: {wanted_quality} is not good | bad | ugly"))?),
        Some(_) => return Err("quality must be good | bad | ugly".into()),
    };
    let on = match body.get("active") {
        None | Some(Value::Null) if quality.is_some() => None,
        None | Some(Value::Null) => Some(!services::mxl().batch_active()),
        Some(Value::Bool(active)) => Some(*active),
        Some(_) => return Err("active: true / false".into()),
    };
    // The synths start first, so that the first packets of the transmitters have audio.
    if on == Some(true) {
        services::mxl().set_batch(true);
    }
    {
        let mut state_table = state().lock().unwrap();
        for transmitter_index in 0..state_table.transmitters.len() {
            if state_table.transmitters[transmitter_index].specification.group.is_none() {
                continue;
            }
            if let Some(wanted_quality) = quality {
                let quality_index = Quality::ALL.iter().position(|listed| *listed == wanted_quality).unwrap() as u8;
                state_table.transmitters[transmitter_index].quality.store(quality_index, Ordering::Release);
            }
            match on {
                Some(true) => start_and_remember(&mut state_table, transmitter_index),
                Some(false) => {
                    stop_transmitter(&mut state_table, transmitter_index);
                    let id = state_table.transmitters[transmitter_index].id();
                    remembered::forget(id);
                    held().lock().unwrap().retain(|held_id| held_id != id);
                }
                None => {}
            }
        }
        remembered::persist(&state_table);
    }
    if on == Some(false) {
        services::mxl().set_batch(false);
    }
    Ok(batch_status())
}

/// Applies a live change of the install profile.
///
/// Why: the Tap must obey the profile at once. Transmit off: each transmitter stops (with SAP deletions as goodbyes
/// when it announced). Announce off while transmitters are still allowed (an override): the running ones withdraw
/// their SAP and Bonjour records and continue. Announce on again: they announce again.
pub fn profile_changed(old: &wbs_common::profile::Gates, new: &wbs_common::profile::Gates) {
    let sap_final_off = std::env::var("WBS_AES67_SAP").map(|value| value.trim() == "0").unwrap_or(false);
    GOODBYE.store(old.announce && !sap_final_off, Ordering::SeqCst);
    if old.transmit && !new.transmit {
        // A stop like a request: what the profile stops does not come back at the next start.
        let was = stop_every();
        for id in &was {
            remembered::forget(id);
        }
        remembered::forget_waiting();
        remembered::persist(&state().lock().unwrap());
        wbs_log::information("AES67", &format!("transmit off by the profile: {} stopped", was.len()));
    } else if old.announce != new.announce {
        let mut state_table = state().lock().unwrap();
        for transmitter in state_table.transmitters.iter_mut().filter(|transmitter| transmitter.running.load(Ordering::Acquire)) {
            if new.announce {
                send_sap(transmitter.id(), transmitter.version, &transmitter.sdp(), false);
                bonjour_register(transmitter);
            } else {
                send_sap(transmitter.id(), transmitter.version, &transmitter.sdp(), true);
                bonjour_unregister(transmitter);
            }
        }
    }
    GOODBYE.store(false, Ordering::SeqCst);
    if new.transmit && old.test_signal() != new.test_signal() {
        test_mode_changed(new.test_signal());
    }
}

/// The test transmitters that TEST MODE stopped, by id. Why: TEST MODE on starts them again as they were left.
pub(crate) fn held() -> &'static Mutex<Vec<String>> {
    static HELD: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    HELD.get_or_init(Default::default)
}

/// Follows TEST MODE: off stops each running test transmitter (with its SAP deletion) and keeps its id; on
/// starts the kept ones again, with the same SDPs.
///
/// Why: Tap #10, a TEST MODE switch that holds the test transmitters and gives them back as they were left.
pub(crate) fn test_mode_changed(on: bool) {
    let mut state_table = state().lock().unwrap();
    let mut held_ids = held().lock().unwrap();
    if on {
        for id in held_ids.drain(..) {
            if let Some(transmitter_index) = state_table.transmitters.iter().position(|transmitter| transmitter.id() == id) {
                start_transmitter(&mut state_table, transmitter_index);
            }
        }
    } else {
        for transmitter_index in 0..state_table.transmitters.len() {
            if is_test(&state_table.transmitters[transmitter_index].specification) && stop_transmitter(&mut state_table, transmitter_index) {
                held_ids.push(state_table.transmitters[transmitter_index].id().to_string());
            }
        }
        wbs_log::information("AES67", &format!("TEST MODE off: {} test transmitter(s) held", held_ids.len()));
    }
}

/// Stops each transmitter, sends the SAP deletions and withdraws the Bonjour records. Gives the labels that ran. What
/// was on stays remembered and starts again (remembered.rs).
///
/// Why: the teardown of the patchbay (abandon_ship): a shutdown, a restart or an upgrade is no request to switch off.
pub fn stop_all() -> Vec<String> {
    let was = stop_every();
    remembered::queue_again();
    let state_table = state().lock().unwrap();
    was.iter()
        .filter_map(|id| state_table.transmitters.iter().find(|transmitter| transmitter.id() == id))
        .map(|transmitter| format!("AES67 TX {}", transmitter.specification.label))
        .collect()
}

/// Stops each transmitter. Gives the ids that ran. Why: `stop_all` and a profile with no transmitters.
fn stop_every() -> Vec<String> {
    let mut state_table = state().lock().unwrap();
    let mut was = Vec::new();
    for transmitter_index in 0..state_table.transmitters.len() {
        if stop_transmitter(&mut state_table, transmitter_index) {
            was.push(state_table.transmitters[transmitter_index].id().to_string());
        }
    }
    was
}

/// Starts a transmitter on request and, when it runs, remembers it. Why: POST /api/aes67 and /api/batch.
fn start_and_remember(state_table: &mut State, transmitter_index: usize) {
    start_transmitter(state_table, transmitter_index);
    let transmitter = &state_table.transmitters[transmitter_index];
    if transmitter.running.load(Ordering::Acquire) {
        remembered::remember(transmitter);
    }
}
