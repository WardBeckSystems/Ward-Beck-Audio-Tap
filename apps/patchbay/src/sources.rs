// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The sources: the list of what the patchbay can tap (pactl sources, NMOS (Networked Media Open Specifications) flows, MXL (Media eXchange Layer) flows, AoIP streams) and the
//! meter of each source.
//!
//! Why a separate file: the source list and its meters are one job, apart from the topology (topology.rs) and the
//! routes (routes.rs). lib.rs re-exports the pub functions; topology.rs calls `refresh_sources`; meters.rs calls
//! `chunk_rms`.

use crate::{patchbay_data, meter, ProcessSlot};
use serde_json::{json, Map, Value};
use std::io::Read;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;
use wbs_common::pactl::run_command;
use wbs_common::{demand, guard, is_shutting_down, state_lock};
use wbs_plugin::services;

/// Reads `pactl list sources` into [{name, description}]. A source with no description gets its name.
///
/// Why: the sound server's sources are the first part of the source list.
pub fn parse_pactl_sources(out: &str) -> Vec<Value> {
    let mut sources = Vec::new();
    let mut current_name: Option<String> = None;
    let mut current_description: Option<String> = None;
    let push = |sources: &mut Vec<Value>, name_option: &Option<String>, description_option: &Option<String>| {
        if let Some(name) = name_option {
            if !name.is_empty() {
                let description = description_option.clone().filter(|text| !text.is_empty()).unwrap_or_else(|| name.clone());
                sources.push(json!({"name": name, "description": description}));
            }
        }
    };
    for line in out.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Name: ") {
            push(&mut sources, &current_name, &current_description);
            current_name = Some(rest.trim().to_string());
            current_description = None;
        } else if let Some(rest) = trimmed.strip_prefix("Description: ") {
            current_description = Some(rest.trim().to_string());
        }
    }
    push(&mut sources, &current_name, &current_description);
    sources
}

/// Gives the field `key` of a JSON (JavaScript Object Notation) object, or None. Why: the telemetry JSON can have any form; this never panics.
pub(crate) fn field_of<'a>(value: &'a Value, key: &str) -> Option<&'a Value> {
    value.as_object().and_then(|object| object.get(key))
}

/// Gives a JSON array as a slice (empty when it is not an array). Why: the telemetry lists can be missing.
fn array_of(value: Option<&Value>) -> &[Value] {
    value.and_then(|found| found.as_array()).map(|array| array.as_slice()).unwrap_or(&[])
}

/// Gives `first` when it switches something on, else `fallback`. Why: a node or a flow can hold an empty field.
fn switched_on_or<'value>(first: Option<&'value Value>, fallback: Option<&'value Value>) -> Option<&'value Value> {
    first.filter(|value| wbs_values::is_switched_on(value)).or(fallback)
}

/// Gives the text of an optional field, or `default` when the field is absent. Why: the names of the sources.
fn text_or(value: Option<&Value>, default: &str) -> String {
    value.map(wbs_values::text_of).unwrap_or_else(|| default.to_string())
}

/// Gives the NMOS IS-04 flows of each node found as sources ("nmos:<ip>:<flow id>").
///
/// Why: the user can tap a flow of an NMOS device.
pub fn nmos_sources(nodes: &[Value]) -> Vec<Value> {
    let mut out = Vec::new();
    for node in nodes {
        let node_name = switched_on_or(switched_on_or(field_of(node, "hostname"), field_of(node, "label")), field_of(node, "ip")).cloned().unwrap_or(Value::Null);
        let ip_address = text_or(field_of(node, "ip"), "unknown");
        for flow in array_of(field_of(node, "flows")) {
            let id = field_of(flow, "id").cloned().unwrap_or(Value::Null);
            let flow_label = match field_of(flow, "label") {
                Some(label) if wbs_values::is_switched_on(label) => label.clone(),
                _ => Value::String(field_of(flow, "id").and_then(|value| value.as_str()).unwrap_or("").chars().take(8).collect::<String>()),
            };
            let tags = field_of(flow, "tags");
            let tag = |key: &str, default: &str| -> Value {
                match tags.and_then(|tag_map| field_of(tag_map, key)) {
                    Some(Value::Array(values)) => values.first().cloned().unwrap_or(Value::Null),
                    Some(other) => other.clone(),
                    None => Value::String(default.into()),
                }
            };
            let channels = tag("channels", "8");
            let rate = tag("clockRate", "48000");
            let format = tag("encodingName", "L24");
            let mut map = Map::new();
            map.insert("name".into(), json!(format!("nmos:{}:{}", ip_address, wbs_values::text_of(&id))));
            map.insert(
                "description".into(),
                json!(format!(
                    "\u{1F4E1} NMOS: {} \u{2014} {} ({}ch {} @ {}Hz)",
                    wbs_values::text_of(&node_name),
                    wbs_values::text_of(&flow_label),
                    wbs_values::text_of(&channels),
                    wbs_values::text_of(&format),
                    wbs_values::text_of(&rate)
                )),
            );
            map.insert("nmos".into(), json!(true));
            map.insert("node_ip".into(), field_of(node, "ip").cloned().unwrap_or(Value::Null));
            map.insert("node_label".into(), node_name.clone());
            map.insert("flow_id".into(), id);
            map.insert("flow_label".into(), flow_label);
            map.insert("channels".into(), channels);
            map.insert("rate".into(), rate);
            out.push(Value::Object(map));
        }
    }
    out
}

/// Tells if a flow id is a Ward-Beck writer's flow: a UUID (Universally Unique Identifier) from the 25030… block, or an id that starts with "wbs-".
///
/// Why: the source list marks the WBS (Ward-Beck Systems) test signals. Another writer (for example, a CBC (Canadian Broadcasting Corporation) file player that writes into
/// the Ward-Beck domain) is foreign.
pub fn is_wbs_flow_id(id: &str) -> bool {
    let low = id.to_lowercase();
    low.starts_with("25030") || low.starts_with("wbs-")
}

/// Gives the MXL audio flows of each other domain (engine.scan_all_domains()) as sources, each flow marked WBS or
/// CBC. A flow seen twice (the same flow_id in nested or merged domains, or the Tap's own) is listed once.
///
/// Why: the user can tap a flow that another MXL writer makes.
pub fn mxl_sources(all_domains: &Value, own_domain: &str) -> Vec<Value> {
    let mut out = Vec::new();
    let Some(domains) = all_domains.as_object() else { return out };
    let flow_id_of = |flow: &Value| switched_on_or(field_of(flow, "flow_id"), field_of(flow, "id")).cloned().unwrap_or(Value::Null);
    let mut seen: std::collections::HashSet<String> = domains
        .get(own_domain)
        .map(|own| array_of(field_of(own, "flows")).iter().map(|flow| wbs_values::text_of(&flow_id_of(flow))).collect())
        .unwrap_or_default();
    for (domain_label, domain) in domains {
        if domain_label == own_domain {
            continue;
        }
        for flow in array_of(field_of(domain, "flows")) {
            if field_of(flow, "home") == Some(&Value::Bool(false)) {
                continue; // It is listed under its home domain (scan_all_domains marks one copy "home").
            }
            let field_text = |key: &str| match field_of(flow, key) {
                Some(Value::String(text)) => text.to_lowercase(),
                _ => String::new(),
            };
            let has_channel_count = flow.as_object().map(|object| object.contains_key("channel_count")).unwrap_or(false);
            if !(field_text("format").contains("audio") || field_text("media_type").contains("audio") || has_channel_count) {
                continue;
            }
            let flow_id_value = flow_id_of(flow);
            let flow_id = wbs_values::text_of(&flow_id_value);
            if !seen.insert(flow_id.clone()) {
                continue;
            }
            let flow_label = match field_of(flow, "label") {
                Some(label) if wbs_values::is_switched_on(label) => label.clone(),
                _ => Value::String(flow_id.chars().take(8).collect::<String>()),
            };
            let is_wbs = is_wbs_flow_id(&flow_id);
            let prefix = if is_wbs {
                format!("\u{26A1} WBS TEST SIGNAL ({domain_label})")
            } else {
                format!("\u{1F39B}\u{FE0F} CBC MXL ({domain_label})")
            };
            let mut map = Map::new();
            map.insert("name".into(), json!(format!("mxl:{}:{}", domain_label, flow_id)));
            map.insert(
                "description".into(),
                json!(format!(
                    "{}: {} \u{2014} {}",
                    prefix,
                    wbs_values::text_of(&flow_label),
                    text_or(field_of(flow, "description"), "")
                )),
            );
            map.insert("mxl".into(), json!(true));
            map.insert("domain".into(), json!(domain_label));
            map.insert("flow_id".into(), flow_id_value);
            map.insert("flow_label".into(), flow_label);
            map.insert("is_wbs_test_signal".into(), json!(is_wbs));
            out.push(Value::Object(map));
        }
    }
    out
}

/// Gives the Dante, RAVENNA (RAVENNA audio-over-IP technology) and AES67 SAP (Session Announcement Protocol) streams of the AoIP telemetry as sources.
///
/// Why: the source list shows the network audio streams beside the local sources.
pub fn aoip_sources(aoip: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    for device in array_of(field_of(aoip, "dante").and_then(|dante| field_of(dante, "devices"))) {
        let device_name = text_or(field_of(device, "name"), "Metro16-DANTE2AVB");
        let engine = text_or(field_of(device, "engine"), "DCM");
        let ip_address = field_of(device, "ip").cloned().unwrap_or(Value::Null);
        for (pair, label) in [("Ch1-Ch2", "Ch 1 & 2"), ("Ch3-Ch4", "Ch 3 & 4")] {
            let mut map = Map::new();
            map.insert("name".into(), json!(format!("dante:{device_name}:{pair}")));
            map.insert(
                "description".into(),
                json!(format!("\u{1F3B5} DANTE: {device_name} \u{2014} {label} ({engine} @ 48kHz L24)")),
            );
            map.insert("dante".into(), json!(true));
            map.insert("device".into(), json!(device_name));
            map.insert("ip".into(), ip_address.clone());
            out.push(Value::Object(map));
        }
    }
    for stream in array_of(field_of(aoip, "ravenna").and_then(|ravenna| field_of(ravenna, "streams"))) {
        let stream_name = text_or(field_of(stream, "name"), "Stream");
        let ip_address = text_or(field_of(stream, "ip"), "unknown");
        let port = text_or(field_of(stream, "port"), "unknown");
        let mut map = Map::new();
        map.insert("name".into(), json!(format!("ravenna:{ip_address}:{stream_name}")));
        map.insert(
            "description".into(),
            json!(format!("\u{1F4FB} RAVENNA: {stream_name} \u{2014} rtsp://{ip_address}:{port}/{stream_name} (Archwave uNet2500)")),
        );
        map.insert("ravenna".into(), json!(true));
        map.insert("stream_name".into(), json!(stream_name));
        map.insert("url".into(), field_of(stream, "url").cloned().unwrap_or(Value::Null));
        out.push(Value::Object(map));
    }
    for sap in array_of(field_of(aoip, "aes67_sap").and_then(|sap_value| field_of(sap_value, "active_announcements"))) {
        let session_name = text_or(field_of(sap, "session_name"), "Ward-Beck-AES67-Master");
        let multicast_ip_address = text_or(field_of(sap, "multicast_ip"), "unknown");
        let port = text_or(field_of(sap, "port"), "unknown");
        let mut map = Map::new();
        map.insert("name".into(), json!(format!("aes67:{session_name}")));
        map.insert(
            "description".into(),
            json!(format!(
                "\u{1F310} AES67 / SAP: {session_name} \u{2014} Multicast {multicast_ip_address}:{port} (PTP IEEE 1588)"
            )),
        );
        map.insert("aes67".into(), json!(true));
        map.insert("session".into(), json!(session_name));
        out.push(Value::Object(map));
    }
    out
}

/// Gives the whole source list (Python list_sources()): pactl sources, NMOS flows, MXL flows and AoIP streams.
///
/// Why: `refresh_sources` and `--check` use it. A failed part (a panic) leaves that part out.
pub fn list_sources() -> Vec<Value> {
    let (code, out, _) = run_command(&["pactl", "list", "sources"]);
    let mut sources = if code == 0 { parse_pactl_sources(&out) } else { Vec::new() };
    // The named outputs (outcards.rs) are for other apps: a meter that records one would start its player for nothing.
    sources.retain(|source| !field_of(source, "name").and_then(|name| name.as_str()).is_some_and(|name| name.starts_with(crate::outcards::PREFIX)));

    let nodes = {
        let _state = state_lock();
        services::nmos().nodes()
    };
    sources.extend(nmos_sources(&nodes));

    if let Some(extra) = guard(|| {
        let mxl = services::mxl();
        mxl_sources(&mxl.scan_all_domains(), &mxl.domain_id())
    }) {
        sources.extend(extra);
    }

    if let Some(extra) = guard(|| aoip_sources(&services::nmos().aoip_or_inspect())) {
        sources.extend(extra);
    }
    sources
}

/// Sets the meter of one source. Why: each meter reader writes its levels with it.
fn set_source_meter(name: &str, decibels: f64, vu: f64) {
    let _state = state_lock();
    patchbay_data().source_meters.insert(name.to_string(), meter(decibels, vu));
}

/// Tells if Reset All retired a source's meter reader. Why: a retired reader must stop.
fn is_retired(name: &str) -> bool {
    patchbay_data().retired.contains(name)
}

/// Gives the demand key of the meter of one source ("src-meter:<source>").
///
/// Why: the reader of the meters (`source_meters`) wants the key, and the parec of that source runs while it is wanted.
pub(crate) fn meter_key(name: &str) -> String {
    format!("src-meter:{name}")
}

/// Gives the RMS (Root Mean Square) of one channel of an interleaved s16le chunk: sqrt(sum((s/32768)^2)/frames), as in the Python.
///
/// Why: the source meters and the 5.1 meter tap compute their levels with it.
pub fn chunk_rms(data: &[u8], channels: usize, channel: usize) -> f64 {
    let frames = data.len() / (2 * channels);
    let mut sum = 0.0f64;
    for frame in 0..frames {
        let offset = (frame * channels + channel) * 2;
        let sample = i16::from_le_bytes([data[offset], data[offset + 1]]) as f64 / 32768.0;
        sum += sample * sample;
    }
    (sum / frames as f64).sqrt()
}

/// Runs the meter of one source until shutdown: it computes the RMS, the dBFS and the VU (Volume Unit).
///
/// Why: the source list shows a live meter for each source.
/// - An MXL source reads the flow's waveform from the MXL service.
/// - A network source (`is_network`) has a fixed level and no worker (`refresh_sources`).
/// - A pactl source reads 24 kHz mono from a parec, only while a page reads its meter ([`meter_key`], Tap #26): each
///   parec is a PipeWire client (pipewire-pulse allows 64) that takes the state lock 47 times each second.
pub fn source_meter_worker(source_name: String) {
    if source_name.starts_with("mxl:") {
        let parts: Vec<&str> = source_name.split(':').collect();
        let flow_id = if parts.len() >= 3 { parts[2].to_string() } else { String::new() };
        let mut vu_value = 0.0f64;
        while !is_shutting_down() {
            // Asleep (wbs_common::demand): no one looks at the meters.
            demand::wait_awake();
            let _ = guard(|| {
                let waveform = services::mxl().external_waveform(&flow_id);
                let maximums: Vec<f64> = array_of(field_of(&waveform, "ch0_max")).iter().filter_map(|value| value.as_f64()).collect();
                if !maximums.is_empty() {
                    let rms = (maximums.iter().map(|value| value * value).sum::<f64>() / maximums.len() as f64).sqrt();
                    vu_value = 0.70 * vu_value + 0.30 * rms;
                    let decibels = 20.0 * vu_value.max(1e-5).log10();
                    set_source_meter(&source_name, wbs_values::round_to_places(decibels, 1), wbs_values::round_to_places(decibels + 18.0, 1));
                }
            });
            thread::sleep(Duration::from_millis(80));
        }
        return;
    }

    const CHUNK_FRAMES: usize = 512;
    let mut buffer = vec![0u8; CHUNK_FRAMES * 2]; // s16le mono.
    let mut vu_value = 0.0f64;
    let key = meter_key(&source_name);
    while !is_shutting_down() && !is_retired(&source_name) {
        // No page reads this meter (wbs_common::demand): no parec until one does.
        if demand::wait_wanted(&key) {
            continue;
        }
        // The parec is a link of the paths while it reads (wbs_plugin::path::link, the SDP (Session Description Protocol) contract).
        let link = match wbs_plugin::path::link(&source_name, &format!("wbs-patchbay.source-meter({source_name})"), format!("patchbay source meter {source_name}: parec")) {
            Ok(held) => held,
            Err(error) => {
                println!("[SAFEGUARD] source meter parec not started: {error}");
                thread::sleep(Duration::from_secs(5));
                continue;
            }
        };
        let spawned = Command::new("parec")
            .args([
                &format!("--device={source_name}"),
                "--format=s16le",
                "--rate=24000",
                "--channels=1",
                "--latency-msec=35",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(mut child) = spawned {
            let process_id = child.id();
            {
                let _state = state_lock();
                let mut data = patchbay_data();
                let slot = ProcessSlot { process_id, alive: true };
                if let Some(entry) = data.source_processes.iter_mut().find(|(name, _)| *name == source_name) {
                    entry.1 = slot;
                } else {
                    data.source_processes.push((source_name.clone(), slot));
                }
            }
            if let Some(mut out) = child.stdout.take() {
                while !is_shutting_down() && demand::wanted(&key) {
                    if out.read_exact(&mut buffer).is_err() {
                        break;
                    }
                    let rms = chunk_rms(&buffer, 1, 0);
                    // A smooth VU ballistic filter (it copies a 300 milliseconds integration).
                    vu_value = 0.70 * vu_value + 0.30 * rms;
                    let decibels = 20.0 * vu_value.max(1e-5).log10();
                    set_source_meter(&source_name, wbs_values::round_to_places(decibels, 1), wbs_values::round_to_places(decibels + 18.0, 1));
                }
            }
            {
                let mut data = patchbay_data();
                if let Some(entry) = data.source_processes.iter_mut().find(|(name, slot)| *name == source_name && slot.process_id == process_id) {
                    if entry.1.alive {
                        wbs_sys::kill(process_id, wbs_sys::SIGTERM);
                    }
                    entry.1.alive = false;
                } else {
                    wbs_sys::kill(process_id, wbs_sys::SIGTERM);
                }
            }
            let _ = child.wait();
        }
        drop(link);
        thread::sleep(Duration::from_millis(500));
    }
}

/// Tells if a source is only announced by a machine on the network (NMOS, Dante, RAVENNA, AES67): it has no audio here.
///
/// Why: such a source gets a fixed meter and no thread. A thread for each name that is announced never ended.
fn is_network(source_name: &str) -> bool {
    ["nmos:", "dante:", "ravenna:", "aes67:"].iter().any(|prefix| source_name.starts_with(prefix))
}

/// Tells if a source has a worker that reads its level: a source of the sound server.
fn has_reader(source_name: &str) -> bool {
    !is_network(source_name) && !source_name.starts_with("mxl:")
}

/// Tells if a meter stays: that of a source of this machine, or of a network source in `names`.
fn still_heard(source_name: &str, names: &[String]) -> bool {
    !is_network(source_name) || names.iter().any(|name| name == source_name)
}

/// Lists the sources again, keeps SELECTED_SOURCE valid and starts the meter readers (Python refresh_sources()).
///
/// Why: POST /api/refresh_sources, the restart and Reset All need a new list. A network or MXL source gets no
/// reader thread here.
pub fn refresh_sources() {
    let sources = list_sources();
    let names: Vec<String> =
        sources.iter().filter_map(|source| field_of(source, "name").and_then(|name| name.as_str()).map(String::from)).collect();
    let mut data = patchbay_data();
    data.available_sources = sources.clone();
    if !names.iter().any(|name| *name == data.selected_source) {
        if names.iter().any(|name| name == "wbs_input_bus.monitor") {
            data.selected_source = "wbs_input_bus.monitor".into();
        } else if let Some(first) = names.first() {
            data.selected_source = first.clone();
        }
    }
    // A network source that is no longer announced takes its meter along. Why: any machine can announce new names.
    data.source_meters.retain(|name, _| still_heard(name, &names));
    for source_name in names {
        if !has_reader(&source_name) {
            if !data.source_meters.contains_key(&source_name) {
                data.source_meters.insert(source_name.clone(), meter(-20.0, -2.0));
            }
            continue;
        }
        data.retired.remove(&source_name);
        if !data.source_meters.contains_key(&source_name) {
            data.source_meters.insert(source_name.clone(), meter(-60.0, -42.0));
        }
        let alive = data.source_threads.get(&source_name).map(|handle| !handle.is_finished()).unwrap_or(false);
        if !alive {
            let name = source_name.clone();
            let handle = wbs_common::spawn_named("src-meter", move || source_meter_worker(name));
            data.source_threads.insert(source_name, handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// A name that a machine on the network announces gets no thread, and its meter goes when the name does.
    #[test]
    fn an_announced_name_leaves_nothing_behind() {
        let names = vec!["ravenna:Truck".to_string(), "wbs_input_bus.monitor".to_string()];
        for name in ["nmos:a", "dante:b", "ravenna:Truck", "aes67:c"] {
            assert!(!has_reader(name), "{name}");
        }
        assert!(has_reader("wbs_input_bus.monitor") && !has_reader("mxl:dom:flow"));
        assert!(still_heard("ravenna:Truck", &names) && !still_heard("ravenna:gone", &names));
        assert!(still_heard("mxl:dom:flow", &names) && still_heard("alsa_input.usb", &names));
    }

    /// Counts the parec children of this process that read `source`. Why: the test measures what Tap #26 asks.
    fn parec_count(source: &str) -> usize {
        let own_process_id = std::process::id().to_string();
        let (_, out, _) = run_command(&["pgrep", "-a", "-P", &own_process_id, "parec"]);
        out.lines().filter(|line| line.contains(&format!("--device={source} "))).count()
    }

    /// Tap #26: a source meter's parec runs only while a page reads the meters. It starts within 1 s of the first
    /// read and stops WBS_IDLE_SECS after the last. Needs PipeWire and the Tap's wbs_input_bus (it only records from
    /// the bus's monitor). Run:
    /// `cargo test -p wbs-patchbay --offline -- --ignored --nocapture parec_only_while_read`
    #[test]
    #[ignore]
    fn parec_only_while_read() {
        let source = "wbs_input_bus.monitor".to_string();
        let (code, out, _) = run_command(&["pactl", "list", "short", "sources"]);
        if code != 0 || !out.lines().any(|line| line.split('\t').nth(1) == Some(source.as_str())) {
            eprintln!("skip: no source {source}");
            return;
        }
        std::env::set_var("WBS_IDLE_SECS", "2");
        demand::enable();
        let cold = meter(-60.0, -42.0);
        patchbay_data().source_meters.insert(source.clone(), cold.clone());
        let name = source.clone();
        thread::spawn(move || source_meter_worker(name));

        thread::sleep(Duration::from_secs(1));
        let idle = parec_count(&source);
        assert_eq!(idle, 0, "no page reads the meter: no parec");

        let start = Instant::now();
        let mut moved = None;
        while start.elapsed() < Duration::from_secs(3) {
            let meters = crate::source_meters();
            if meters.get(&source) != Some(&cold) {
                moved = Some(start.elapsed());
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let read = parec_count(&source);
        let moved = moved.expect("the meter moves after a read");
        eprintln!("parec idle: {idle}; while read: {read}; meter moved {} ms after the first read", moved.as_millis());
        assert_eq!(read, 1);
        assert!(moved < Duration::from_secs(1), "moving within 1 s");

        let stopped_at = Instant::now();
        while parec_count(&source) > 0 && stopped_at.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(50));
        }
        eprintln!("parec stopped {} ms after the last read (WBS_IDLE_SECS=2)", stopped_at.elapsed().as_millis());
        assert_eq!(parec_count(&source), 0, "the want expired: the parec stops");
    }
}
