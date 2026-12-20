// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The sources: the list of what the patchbay can tap (pactl sources, NMOS flows, MXL flows, AoIP streams) and the
//! meter of each source.
//!
//! Why a separate file: the source list and its meters are one job, apart from the topology (topology.rs) and the
//! routes (routes.rs). lib.rs re-exports the pub functions; topology.rs calls `refresh_sources`; meters.rs calls
//! `chunk_rms`.

use crate::{d, meter, py, ProcSlot};
use serde_json::{json, Map, Value};
use std::io::Read;
use std::process::{Command, Stdio};
use std::thread;
use std::time::Duration;
use wbs_common::pactl::run_cmd;
use wbs_common::{demand, guard, is_shutting_down, state_lock};
use wbs_plugin::services;

/// Reads `pactl list sources` into [{name, description}]. A source with no description gets its name.
///
/// Why: the sound server's sources are the first part of the source list.
pub fn parse_pactl_sources(out: &str) -> Vec<Value> {
    let mut sources = Vec::new();
    let mut cur_name: Option<String> = None;
    let mut cur_desc: Option<String> = None;
    let push = |sources: &mut Vec<Value>, n: &Option<String>, d: &Option<String>| {
        if let Some(n) = n {
            if !n.is_empty() {
                let desc = d.clone().filter(|s| !s.is_empty()).unwrap_or_else(|| n.clone());
                sources.push(json!({"name": n, "description": desc}));
            }
        }
    };
    for line in out.lines() {
        let s = line.trim();
        if let Some(rest) = s.strip_prefix("Name: ") {
            push(&mut sources, &cur_name, &cur_desc);
            cur_name = Some(rest.trim().to_string());
            cur_desc = None;
        } else if let Some(rest) = s.strip_prefix("Description: ") {
            cur_desc = Some(rest.trim().to_string());
        }
    }
    push(&mut sources, &cur_name, &cur_desc);
    sources
}

/// Gives the field `k` of a JSON object, or None. Why: the telemetry JSON can have any form; this never panics.
pub(crate) fn sget<'a>(v: &'a Value, k: &str) -> Option<&'a Value> {
    v.as_object().and_then(|o| o.get(k))
}

/// Gives a JSON array as a slice (empty when it is not an array). Why: the telemetry lists can be missing.
fn arr(v: Option<&Value>) -> &[Value] {
    v.and_then(|x| x.as_array()).map(|a| a.as_slice()).unwrap_or(&[])
}

/// Gives the NMOS IS-04 flows of each node found as sources ("nmos:<ip>:<flow id>").
///
/// Why: the user can tap a flow of an NMOS device. The fields copy the Python daemon.
pub fn nmos_sources(nodes: &[Value]) -> Vec<Value> {
    let mut out = Vec::new();
    for n in nodes {
        let node_name = py::or(py::or(sget(n, "hostname"), sget(n, "label")), sget(n, "ip")).cloned().unwrap_or(Value::Null);
        let ip = py::string_or(sget(n, "ip"), "None");
        for flw in arr(sget(n, "flows")) {
            let id = sget(flw, "id").cloned().unwrap_or(Value::Null);
            let flw_lbl = match sget(flw, "label") {
                Some(l) if py::truthy(l) => l.clone(),
                _ => Value::String(py::head(sget(flw, "id").and_then(|v| v.as_str()).unwrap_or(""), 8)),
            };
            let tags = sget(flw, "tags");
            let tag = |k: &str, d: &str| -> Value {
                match tags.and_then(|t| sget(t, k)) {
                    Some(Value::Array(a)) => a.first().cloned().unwrap_or(Value::Null),
                    Some(other) => other.clone(),
                    None => Value::String(d.into()),
                }
            };
            let chans = tag("channels", "8");
            let rate = tag("clockRate", "48000");
            let fmt = tag("encodingName", "L24");
            let mut m = Map::new();
            m.insert("name".into(), json!(format!("nmos:{}:{}", ip, py::str_of(&id))));
            m.insert(
                "description".into(),
                json!(format!(
                    "\u{1F4E1} NMOS: {} \u{2014} {} ({}ch {} @ {}Hz)",
                    py::str_of(&node_name),
                    py::str_of(&flw_lbl),
                    py::str_of(&chans),
                    py::str_of(&fmt),
                    py::str_of(&rate)
                )),
            );
            m.insert("nmos".into(), json!(true));
            m.insert("node_ip".into(), sget(n, "ip").cloned().unwrap_or(Value::Null));
            m.insert("node_label".into(), node_name.clone());
            m.insert("flow_id".into(), id);
            m.insert("flow_label".into(), flw_lbl);
            m.insert("channels".into(), chans);
            m.insert("rate".into(), rate);
            out.push(Value::Object(m));
        }
    }
    out
}

/// Tells if a flow id is a Ward-Beck writer's flow: a UUID from the 25030… block, or an id that starts with "wbs-".
///
/// Why: the source list marks the WBS test signals. Another writer (for example, a CBC file player that writes into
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
    let Some(doms) = all_domains.as_object() else { return out };
    let fid_of = |flw: &Value| py::or(sget(flw, "flow_id"), sget(flw, "id")).cloned().unwrap_or(Value::Null);
    let mut seen: std::collections::HashSet<String> = doms
        .get(own_domain)
        .map(|own| arr(sget(own, "flows")).iter().map(|f| py::str_of(&fid_of(f))).collect())
        .unwrap_or_default();
    for (dom_lbl, dom) in doms {
        if dom_lbl == own_domain {
            continue;
        }
        for flw in arr(sget(dom, "flows")) {
            if sget(flw, "home") == Some(&Value::Bool(false)) {
                continue; // It is listed under its home domain (scan_all_domains marks one copy "home").
            }
            let s = |k: &str| match sget(flw, k) {
                Some(Value::String(x)) => x.to_lowercase(),
                _ => String::new(),
            };
            let has_cc = flw.as_object().map(|o| o.contains_key("channel_count")).unwrap_or(false);
            if !(s("format").contains("audio") || s("media_type").contains("audio") || has_cc) {
                continue;
            }
            let flw_id = fid_of(flw);
            let fid = py::str_of(&flw_id);
            if !seen.insert(fid.clone()) {
                continue;
            }
            let flw_lbl = match sget(flw, "label") {
                Some(l) if py::truthy(l) => l.clone(),
                _ => Value::String(py::head(&fid, 8)),
            };
            let is_wbs = is_wbs_flow_id(&fid);
            let prefix = if is_wbs {
                format!("\u{26A1} WBS TEST SIGNAL ({dom_lbl})")
            } else {
                format!("\u{1F39B}\u{FE0F} CBC MXL ({dom_lbl})")
            };
            let mut m = Map::new();
            m.insert("name".into(), json!(format!("mxl:{}:{}", dom_lbl, fid)));
            m.insert(
                "description".into(),
                json!(format!(
                    "{}: {} \u{2014} {}",
                    prefix,
                    py::str_of(&flw_lbl),
                    py::string_or(sget(flw, "description"), "")
                )),
            );
            m.insert("mxl".into(), json!(true));
            m.insert("domain".into(), json!(dom_lbl));
            m.insert("flow_id".into(), flw_id);
            m.insert("flow_label".into(), flw_lbl);
            m.insert("is_wbs_test_signal".into(), json!(is_wbs));
            out.push(Value::Object(m));
        }
    }
    out
}

/// Gives the Dante, RAVENNA and AES67 SAP streams of the AoIP telemetry as sources.
///
/// Why: the source list shows the network audio streams beside the local sources. The fields copy the Python daemon.
pub fn aoip_sources(aoip: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    for dev in arr(sget(aoip, "dante").and_then(|x| sget(x, "devices"))) {
        let dname = py::string_or(sget(dev, "name"), "Metro16-DANTE2AVB");
        let engine = py::string_or(sget(dev, "engine"), "DCM");
        let ip = sget(dev, "ip").cloned().unwrap_or(Value::Null);
        for (pair, label) in [("Ch1-Ch2", "Ch 1 & 2"), ("Ch3-Ch4", "Ch 3 & 4")] {
            let mut m = Map::new();
            m.insert("name".into(), json!(format!("dante:{dname}:{pair}")));
            m.insert(
                "description".into(),
                json!(format!("\u{1F3B5} DANTE: {dname} \u{2014} {label} ({engine} @ 48kHz L24)")),
            );
            m.insert("dante".into(), json!(true));
            m.insert("device".into(), json!(dname));
            m.insert("ip".into(), ip.clone());
            out.push(Value::Object(m));
        }
    }
    for rst in arr(sget(aoip, "ravenna").and_then(|x| sget(x, "streams"))) {
        let rname = py::string_or(sget(rst, "name"), "Stream");
        let ip = py::string_or(sget(rst, "ip"), "None");
        let port = py::string_or(sget(rst, "port"), "None");
        let mut m = Map::new();
        m.insert("name".into(), json!(format!("ravenna:{ip}:{rname}")));
        m.insert(
            "description".into(),
            json!(format!("\u{1F4FB} RAVENNA: {rname} \u{2014} rtsp://{ip}:{port}/{rname} (Archwave uNet2500)")),
        );
        m.insert("ravenna".into(), json!(true));
        m.insert("stream_name".into(), json!(rname));
        m.insert("url".into(), sget(rst, "url").cloned().unwrap_or(Value::Null));
        out.push(Value::Object(m));
    }
    for sap in arr(sget(aoip, "aes67_sap").and_then(|x| sget(x, "active_announcements"))) {
        let sname = py::string_or(sget(sap, "session_name"), "Ward-Beck-AES67-Master");
        let mip = py::string_or(sget(sap, "multicast_ip"), "None");
        let port = py::string_or(sget(sap, "port"), "None");
        let mut m = Map::new();
        m.insert("name".into(), json!(format!("aes67:{sname}")));
        m.insert(
            "description".into(),
            json!(format!(
                "\u{1F310} AES67 / SAP: {sname} \u{2014} Multicast {mip}:{port} (PTP IEEE 1588)"
            )),
        );
        m.insert("aes67".into(), json!(true));
        m.insert("session".into(), json!(sname));
        out.push(Value::Object(m));
    }
    out
}

/// Gives the whole source list (Python list_sources()): pactl sources, NMOS flows, MXL flows and AoIP streams.
///
/// Why: `refresh_sources` and `--check` use it. A failed part (a panic) leaves that part out.
pub fn list_sources() -> Vec<Value> {
    let (code, out, _) = run_cmd(&["pactl", "list", "sources"]);
    let mut sources = if code == 0 { parse_pactl_sources(&out) } else { Vec::new() };
    // The named outputs (outcards.rs) are for other apps: a meter that records one would start its player for nothing.
    sources.retain(|s| !sget(s, "name").and_then(|n| n.as_str()).is_some_and(|n| n.starts_with(crate::outcards::PREFIX)));

    let nodes = {
        let _g = state_lock();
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
fn set_source_meter(name: &str, db: f64, vu: f64) {
    let _g = state_lock();
    d().source_meters.insert(name.to_string(), meter(db, vu));
}

/// Tells if Reset All retired a source's meter reader. Why: a retired reader must stop.
fn is_retired(name: &str) -> bool {
    d().retired.contains(name)
}

/// Gives the demand key of the meter of one source ("src-meter:<source>").
///
/// Why: the reader of the meters (`source_meters`) wants the key, and the parec of that source runs while it is wanted.
pub(crate) fn meter_key(name: &str) -> String {
    format!("src-meter:{name}")
}

/// Gives the RMS of one channel of an interleaved s16le chunk: sqrt(sum((s/32768)^2)/frames), as in the Python.
///
/// Why: the source meters and the 5.1 meter tap compute their levels with it.
pub fn chunk_rms(data: &[u8], channels: usize, ch: usize) -> f64 {
    let frames = data.len() / (2 * channels);
    let mut sum = 0.0f64;
    for f in 0..frames {
        let o = (f * channels + ch) * 2;
        let s = i16::from_le_bytes([data[o], data[o + 1]]) as f64 / 32768.0;
        sum += s * s;
    }
    (sum / frames as f64).sqrt()
}

/// Runs the meter of one source until shutdown: it computes the RMS, the dBFS and the VU.
///
/// Why: the source list shows a live meter for each source.
/// - An MXL source reads the flow's waveform from the MXL service.
/// - A network source (NMOS, Dante, RAVENNA, AES67) shows a fixed level (no audio here).
/// - A pactl source reads 24 kHz mono from a parec, only while a page reads its meter ([`meter_key`], Tap #26): each
///   parec is a PipeWire client (pipewire-pulse allows 64) that takes the state lock 47 times each second.
pub fn source_meter_worker(src_name: String) {
    if src_name.starts_with("mxl:") {
        let parts: Vec<&str> = src_name.split(':').collect();
        let flow_id = if parts.len() >= 3 { parts[2].to_string() } else { String::new() };
        let mut vu_val = 0.0f64;
        while !is_shutting_down() {
            // Asleep (wbs_common::demand): no one looks at the meters.
            demand::wait_awake();
            let _ = guard(|| {
                let wf = services::mxl().external_waveform(&flow_id);
                let maxs: Vec<f64> = arr(sget(&wf, "ch0_max")).iter().filter_map(|x| x.as_f64()).collect();
                if !maxs.is_empty() {
                    let rms = (maxs.iter().map(|x| x * x).sum::<f64>() / maxs.len() as f64).sqrt();
                    vu_val = 0.70 * vu_val + 0.30 * rms;
                    let db = 20.0 * vu_val.max(1e-5).log10();
                    set_source_meter(&src_name, py::round(db, 1), py::round(db + 18.0, 1));
                }
            });
            thread::sleep(Duration::from_millis(80));
        }
        return;
    }

    if ["nmos:", "dante:", "ravenna:", "aes67:"].iter().any(|p| src_name.starts_with(p)) {
        while !is_shutting_down() {
            set_source_meter(&src_name, -20.0, -2.0);
            thread::sleep(Duration::from_secs(1));
        }
        return;
    }

    const CHUNK_FRAMES: usize = 512;
    let mut buf = vec![0u8; CHUNK_FRAMES * 2]; // s16le mono.
    let mut vu_val = 0.0f64;
    let key = meter_key(&src_name);
    while !is_shutting_down() && !is_retired(&src_name) {
        // No page reads this meter (wbs_common::demand): no parec until one does.
        if demand::wait_wanted(&key) {
            continue;
        }
        // The parec is a link of the paths while it reads (wbs_plugin::path::link, the SDP contract).
        let link = match wbs_plugin::path::link(&src_name, &format!("wbs-patchbay.source-meter({src_name})"), format!("patchbay source meter {src_name}: parec")) {
            Ok(l) => l,
            Err(e) => {
                println!("[SAFEGUARD] source meter parec not started: {e}");
                thread::sleep(Duration::from_secs(5));
                continue;
            }
        };
        let spawned = Command::new("parec")
            .args([
                &format!("--device={src_name}"),
                "--format=s16le",
                "--rate=24000",
                "--channels=1",
                "--latency-msec=35",
            ])
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn();
        if let Ok(mut child) = spawned {
            let pid = child.id();
            {
                let _g = state_lock();
                let mut g = d();
                let slot = ProcSlot { pid, alive: true };
                if let Some(e) = g.source_procs.iter_mut().find(|(n, _)| *n == src_name) {
                    e.1 = slot;
                } else {
                    g.source_procs.push((src_name.clone(), slot));
                }
            }
            if let Some(mut out) = child.stdout.take() {
                while !is_shutting_down() && demand::wanted(&key) {
                    if out.read_exact(&mut buf).is_err() {
                        break;
                    }
                    let rms = chunk_rms(&buf, 1, 0);
                    // A smooth VU ballistic filter (it copies a 300 ms integration).
                    vu_val = 0.70 * vu_val + 0.30 * rms;
                    let db = 20.0 * vu_val.max(1e-5).log10();
                    set_source_meter(&src_name, py::round(db, 1), py::round(db + 18.0, 1));
                }
            }
            {
                let mut g = d();
                if let Some(e) = g.source_procs.iter_mut().find(|(n, s)| *n == src_name && s.pid == pid) {
                    if e.1.alive {
                        wbs_sys::kill(pid, wbs_sys::SIGTERM);
                    }
                    e.1.alive = false;
                } else {
                    wbs_sys::kill(pid, wbs_sys::SIGTERM);
                }
            }
            let _ = child.wait();
        }
        drop(link);
        thread::sleep(Duration::from_millis(500));
    }
}

/// Lists the sources again, keeps SELECTED_SOURCE valid and starts the meter readers (Python refresh_sources()).
///
/// Why: POST /api/refresh_sources, the restart and Reset All need a new list. A network or MXL source gets no
/// reader thread here.
pub fn refresh_sources() {
    let srcs = list_sources();
    let names: Vec<String> =
        srcs.iter().filter_map(|s| sget(s, "name").and_then(|n| n.as_str()).map(String::from)).collect();
    let mut g = d();
    g.available_sources = srcs.clone();
    if !names.iter().any(|n| *n == g.selected_source) {
        if names.iter().any(|n| n == "wbs_input_bus.monitor") {
            g.selected_source = "wbs_input_bus.monitor".into();
        } else if let Some(first) = names.first() {
            g.selected_source = first.clone();
        }
    }
    for s_name in names {
        if s_name.starts_with("nmos:") || s_name.starts_with("mxl:") {
            if !g.source_meters.contains_key(&s_name) {
                g.source_meters.insert(s_name.clone(), meter(-20.0, -2.0));
            }
            continue;
        }
        g.retired.remove(&s_name);
        if !g.source_meters.contains_key(&s_name) {
            g.source_meters.insert(s_name.clone(), meter(-60.0, -42.0));
        }
        let alive = g.source_threads.get(&s_name).map(|h| !h.is_finished()).unwrap_or(false);
        if !alive {
            let n = s_name.clone();
            let h = wbs_common::spawn_named("src-meter", move || source_meter_worker(n));
            g.source_threads.insert(s_name, h);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    /// Counts the parec children of this process that read `src`. Why: the test measures what Tap #26 asks.
    fn parecs(src: &str) -> usize {
        let me = std::process::id().to_string();
        let (_, out, _) = run_cmd(&["pgrep", "-a", "-P", &me, "parec"]);
        out.lines().filter(|l| l.contains(&format!("--device={src} "))).count()
    }

    /// Tap #26: a source meter's parec runs only while a page reads the meters. It starts within 1 s of the first
    /// read and stops WBS_IDLE_SECS after the last. Needs PipeWire and the Tap's wbs_input_bus (it only records from
    /// the bus's monitor). Run:
    /// `cargo test -p wbs-patchbay --offline -- --ignored --nocapture parec_only_while_read`
    #[test]
    #[ignore]
    fn parec_only_while_read() {
        let src = "wbs_input_bus.monitor".to_string();
        let (code, out, _) = run_cmd(&["pactl", "list", "short", "sources"]);
        if code != 0 || !out.lines().any(|l| l.split('\t').nth(1) == Some(src.as_str())) {
            eprintln!("skip: no source {src}");
            return;
        }
        std::env::set_var("WBS_IDLE_SECS", "2");
        demand::enable();
        let cold = meter(-60.0, -42.0);
        d().source_meters.insert(src.clone(), cold.clone());
        let n = src.clone();
        thread::spawn(move || source_meter_worker(n));

        thread::sleep(Duration::from_secs(1));
        let idle = parecs(&src);
        assert_eq!(idle, 0, "no page reads the meter: no parec");

        let t0 = Instant::now();
        let mut moved = None;
        while t0.elapsed() < Duration::from_secs(3) {
            let m = crate::source_meters();
            if m.get(&src) != Some(&cold) {
                moved = Some(t0.elapsed());
                break;
            }
            thread::sleep(Duration::from_millis(10));
        }
        let read = parecs(&src);
        let moved = moved.expect("the meter moves after a read");
        eprintln!("parec idle: {idle}; while read: {read}; meter moved {} ms after the first read", moved.as_millis());
        assert_eq!(read, 1);
        assert!(moved < Duration::from_secs(1), "moving within 1 s");

        let t1 = Instant::now();
        while parecs(&src) > 0 && t1.elapsed() < Duration::from_secs(5) {
            thread::sleep(Duration::from_millis(50));
        }
        eprintln!("parec stopped {} ms after the last read (WBS_IDLE_SECS=2)", t1.elapsed().as_millis());
        assert_eq!(parecs(&src), 0, "the want expired: the parec stops");
    }
}
