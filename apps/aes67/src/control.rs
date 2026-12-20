// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The API of the transmitters: status, devices, start, stop, rename, quality, the batch and the profile changes.
//!
//! Why a separate file: to switch the transmitters is one job, apart from the table (transmitters.rs) and the sender
//! (sender.rs). plugin.rs calls these functions for GET and POST /api/aes67 and /api/batch.

use crate::information::{ensure_info_watch, routed, sdp_info, tapes};
use crate::quality::Quality;
use crate::ravenna::{bonjour_register, bonjour_unregister, RTSP};
use crate::sap::{ensure_sap_thread, send_sap, GOODBYE};
use crate::sdp::information_line;
use crate::sender::{sender, Counters};
use crate::transmitters::{adopt, state, State, Tx};
use crate::{dry_run, no_bonjour, on_demand, port, ptime_text, sanitize_name, sap_on, SAP_GROUP, SAP_PORT};
use serde_json::{json, Value};
use std::sync::atomic::Ordering;
use wbs_plugin::services;

/// Gives each transmitter as a device of the plugin: the MXL flow it sends, its group:port and SAP name.
///
/// Why: GET /api/plugins lists each device. The function reads the table as it is: it adopts no new flow, makes
/// no SDP and does no I/O.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let st = state().lock().unwrap_or_else(|e| e.into_inner());
    let port = port();
    st.txs
        .iter()
        .map(|t| {
            let s = &t.spec;
            let on = t.running.load(Ordering::Acquire);
            wbs_plugin::Device {
                id: s.id.clone(),
                label: s.label.clone(),
                kind: "transmitter".into(),
                on,
                writes: Vec::new(),
                reads: vec![s.flow.clone()],
                endpoints: vec![format!("/api/aes67#{}", s.id)],
                extra: json!({
                    "group": t.group.to_string(), "port": port, "group_port": format!("{}:{port}", t.group),
                    "sap": t.name, "enabled": on, "engine": s.engine.name(), "by_id": s.index + 1,
                    "channels": s.channels, "channel_first": s.channel_first, "sample_rate": s.sample_rate,
                    "error": t.error.lock().unwrap_or_else(|e| e.into_inner()).clone(),
                }),
            }
        })
        .collect()
}

/// What a reader asks of the status: only these transmitter keys, only these transmitters. None: all of them.
///
/// Why: the whole status is about 330 kB (120 transmitters with their SDPs); the TX-8 polls it each second and reads
/// six keys (XTM#42). `?fields=flow_id,running&flow=a,b` on GET, `"fields"` and `"flow"` in a POST body.
#[derive(Default, Debug, PartialEq)]
pub struct Pick {
    pub fields: Option<Vec<String>>,
    pub flows: Option<Vec<String>>,
}

impl Pick {
    /// Reads `fields` and `flow` from a query. Why: GET /api/aes67.
    pub fn from_query(query: &str) -> Pick {
        Pick { fields: wbs_plugin::reply::qs_list(query, "fields"), flows: wbs_plugin::reply::qs_list(query, "flow") }
    }

    /// Reads `fields` and `flow` from a POST body: a comma list or a list of strings. Why: the answer of a POST.
    pub fn from_body(body: &serde_json::Map<String, Value>) -> Pick {
        let list = |k: &str| -> Option<Vec<String>> {
            match body.get(k)? {
                Value::String(s) => Some(s.split(',').map(|x| x.trim().to_string()).filter(|x| !x.is_empty()).collect()),
                Value::Array(a) => Some(a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()),
                _ => None,
            }
        };
        Pick { fields: list("fields"), flows: list("flow") }
    }
}

/// Gives the status of all transmitters, the PTP leader, the announce state and GStreamer. Adopts the new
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
    let mut st = state().lock().unwrap();
    adopt(&mut st);
    let fields = pick.fields.as_deref();
    let txs: Vec<Value> = st
        .txs
        .iter()
        .filter(|t| pick.flows.as_ref().is_none_or(|f| f.iter().any(|x| x == t.id())))
        .map(|t| t.json(fields))
        .collect();
    json!({
        // The PTP leader that the SDPs name (ts-refclk), or null: the Tap hears no PTP.
        "ptp_leader": leader.map(|(gm, domain)| json!({"identity": gm.to_uppercase().replace(':', "-"), "domain": domain})),
        "sap_group": format!("{SAP_GROUP}:{SAP_PORT}"),
        "dry_run": dry_run(),
        // The install profile: why no transmitter can start now (the XTM keys show the yellow dot alarm), or null.
        "refused": wbs_common::profile::refuse_transmit(),
        // Announcing is allowed now (SAP, Bonjour, RTSP): from the install profile, WBS_DRY_RUN and WBS_AES67_SAP.
        "announce": sap_on() && !no_bonjour(),
        "sap": sap_on(),
        // The RTSP responder that Bonjour points to, or null: not started yet, a dry run or no port.
        "rtsp_port": RTSP.get().copied().flatten(),
        // The ipMXL-67-30-gst streamer: is GStreamer installed (the twins need it)?
        "ipmxl": services::ipmxl().status(),
        "transmitters": txs,
    })
}

/// Gives true when a running transmitter keeps the Tap awake (wbs_common::demand). None while the lock is busy.
///
/// Why: what a transmitter sends must continue with no page open. The house timecode (wbs-ltc-*) does not count,
/// because its rings are always written. The function never waits for the lock.
pub fn holds_awake() -> Option<bool> {
    let st = state().try_lock().ok()?;
    Some(st.txs.iter().any(|t| t.running.load(Ordering::Acquire) && !t.spec.flow.starts_with("wbs-ltc")))
}

/// Gives true when a transmitter runs. Why: the SAP thread ends when none runs.
pub fn any_running() -> bool {
    state().lock().unwrap().txs.iter().any(|t| t.running.load(Ordering::Acquire))
}

/// Starts transmitter `i`: resets its counters, starts its sender thread, registers Bonjour and announces on SAP.
///
/// Why: each path that starts a transmitter ends here (API, batch, autostart, restore). The install profile can
/// refuse it here.
pub(crate) fn start_tx(st: &mut State, i: usize) {
    let t = &mut st.txs[i];
    if t.running.load(Ordering::Acquire) {
        return;
    }
    // The last check of the install profile (and of TEST MODE for a test transmitter): restores, autostart
    // (WBS_AES67=all) and each other path end here.
    if let Some(why) = refuse_spec(&t.spec) {
        *t.error.lock().unwrap() = Some(format!("refused by {why}"));
        return;
    }
    if let Some(h) = t.thread.take() {
        let _ = h.join();
    }
    *t.error.lock().unwrap() = None;
    t.packets.store(0, Ordering::Relaxed);
    t.underruns.store(0, Ordering::Relaxed);
    t.trims.store(0, Ordering::Relaxed);
    t.rate.store(1.0f64.to_bits(), Ordering::Relaxed);
    t.impair.reset();
    t.running.store(true, Ordering::Release);
    t.started_at = Some(wbs_common::now_f64());
    t.info = sdp_info(&t.spec, Quality::from_number(t.quality.load(Ordering::Relaxed)));
    ensure_info_watch();
    let c = Counters {
        running: t.running.clone(),
        packets: t.packets.clone(),
        underruns: t.underruns.clone(),
        trims: t.trims.clone(),
        rate: t.rate.clone(),
        error: t.error.clone(),
        quality: t.quality.clone(),
        impair: t.impair.clone(),
    };
    let (spec, g) = (t.spec.clone(), t.group);
    t.thread = Some(wbs_common::spawn_named("aes67-tx", move || sender(spec, g, c)));
    let s = &t.spec;
    println!(
        "[AES67] TX {} -> {}:{} (L24/{}/{} {} ms, {})",
        s.id, t.group, port(), s.sample_rate, s.channels, ptime_text(s.frames, s.sample_rate), s.engine.name()
    );
    bonjour_register(t);
    // Announce now: the next round of the announcer can be up to 30 s away (it already runs for the other
    // transmitters).
    let already = st.sap_thread.as_ref().is_some_and(|h| !h.is_finished());
    if already {
        let t = &st.txs[i];
        send_sap(t.id(), t.version, &t.sdp(), false);
    }
    ensure_sap_thread(st);
}

/// Stops transmitter `i`: ends its thread, removes its Bonjour record and sends a SAP deletion. Gives true when it ran.
///
/// Why: the API, the batch, the profile and the shutdown stop transmitters through this one function.
fn stop_tx(st: &mut State, i: usize) -> bool {
    let t = &mut st.txs[i];
    let was = t.running.swap(false, Ordering::AcqRel);
    if let Some(h) = t.thread.take() {
        let _ = h.join();
    }
    t.started_at = None;
    bonjour_unregister(t);
    if was {
        send_sap(t.id(), t.version, &t.sdp(), true);
        println!("[AES67] TX {} stopped", t.id());
    }
    was
}

/// Renames transmitter `i` (None: the default name). A real change increases the version. A running transmitter
/// withdraws its old SAP announcement, announces the new one now and registers on Bonjour again.
///
/// Why: the receivers must see the new name at once.
fn rename_tx(st: &mut State, i: usize, name: Option<String>) {
    let t = &mut st.txs[i];
    let name = name.unwrap_or_else(|| t.spec.label.clone());
    if name == t.name {
        return;
    }
    let on = t.running.load(Ordering::Acquire);
    if on {
        send_sap(t.id(), t.version, &t.sdp(), true);
        bonjour_unregister(t);
    }
    println!("[AES67] TX {} renamed {:?} -> {:?}", t.id(), t.name, name);
    t.name = name;
    t.version = t.version.wrapping_add(1);
    if on {
        send_sap(t.id(), t.version, &t.sdp(), false);
        bonjour_register(t);
    }
}

/// Gives the on / off state that a POST asks for: "enabled" when given; nothing for a rename alone; else a toggle
/// (a body with only flow_id).
///
/// Why: the console renames at each routing change. A rename must not switch a transmitter.
pub(crate) fn wanted_on(enabled: Option<bool>, has_name: bool, running: bool) -> Option<bool> {
    match enabled {
        Some(b) => Some(b),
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
    let running = state().lock().unwrap().txs.iter().find(|t| t.id() == id).is_some_and(|t| t.running.load(Ordering::Acquire));
    let has_name = body.contains_key("name") || body.get("quality").is_some_and(|q| !q.is_null());
    wanted_on(body.get("enabled").and_then(Value::as_bool), has_name, running) == Some(true)
}

/// Gives true for a test transmitter: one of the batch, or one that sends a test flow (REF tones, Bit Spitters,
/// arpeggio). Why: TEST MODE holds these (Tap #10); the other transmitters follow the transmit gate only.
pub(crate) fn is_test(spec: &crate::transmitters::Spec) -> bool {
    spec.group.is_some() || wbs_common::profile::test_flow(&spec.flow)
}

/// Gives the reason why this transmitter cannot start now, or None. Why: start_tx asks it as its last check.
fn refuse_spec(spec: &crate::transmitters::Spec) -> Option<String> {
    if is_test(spec) {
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
    let test = id.is_some_and(|id| state().lock().unwrap().txs.iter().any(|t| t.id() == id && is_test(&t.spec)));
    if test {
        wbs_common::profile::refuse_test_signal()
    } else {
        wbs_common::profile::refuse_transmit()
    }
}

/// Gives true when this POST /api/batch body switches the batch on. Why: the plugin refuses it with 409 as above.
pub fn batch_would_start(body: &serde_json::Map<String, Value>) -> bool {
    match body.get("active") {
        Some(Value::Bool(b)) => *b,
        None | Some(Value::Null) => body.get("quality").is_none_or(Value::is_null) && !services::mxl().batch_active(),
        Some(_) => false,
    }
}

/// Serves POST /api/aes67: {"flow_id": "...", "enabled": true|false, "name": "...", "quality": "good|bad|ugly"},
/// or {"all": true|false}, or {"routed_from": {flow: [inputs]}}, or {"tapes": {flow: {text, col}}} (an empty text
/// takes the tape off). Gives the status.
///
/// Why: the XTM switches, renames and impairs the transmitters. Without "enabled", "name" or "quality", the
/// transmitter toggles. An empty (or null) name sets the default name.
pub fn control(body: &serde_json::Map<String, Value>) -> Result<Value, String> {
    control_pick(body, &Pick::default())
}

/// Does `control` and gives the status with only what `pick` asks for. Why: the POST of a TX-8 key reads six keys.
pub fn control_pick(body: &serde_json::Map<String, Value>, pick: &Pick) -> Result<Value, String> {
    apply(body)?;
    Ok(status_pick(pick))
}

/// Does the change of a control body (see `control`). Why: `control` and `control_pick` give different answers.
fn apply(body: &serde_json::Map<String, Value>) -> Result<(), String> {
    if let Some(m) = body.get("tapes") {
        let m = m.as_object().ok_or("tapes: {flow: {text, col}}")?;
        let mut t = tapes().lock().unwrap();
        for (flow, v) in m {
            let text: String = information_line(v["text"].as_str().unwrap_or_default().to_string()).chars().take(48).collect();
            // A colour is one word (#rrggbb, rgb(...) without spaces, a name): no spaces in a=x-wbs-tape's first field.
            let col: String = v["col"].as_str().unwrap_or_default().chars().filter(|c| !c.is_whitespace()).take(32).collect();
            if text.is_empty() { t.remove(flow); } else { t.insert(flow.clone(), (text, col)); }
        }
        if !body.contains_key("flow_id") && !body.contains_key("all") && !body.contains_key("routed_from") {
            drop(t);
            return Ok(());
        }
    }
    if let Some(m) = body.get("routed_from") {
        let m = m.as_object().ok_or("routed_from: {flow: [inputs]}")?;
        let mut r = routed().lock().unwrap();
        for (flow, v) in m {
            let list: Vec<String> = v
                .as_array()
                .ok_or("routed_from: each flow takes a list of inputs")?
                .iter()
                .filter_map(|x| x.as_str())
                .map(|x| information_line(x.to_string()).chars().take(64).collect())
                .filter(|x: &String| !x.is_empty())
                .take(16)
                .collect();
            r.insert(flow.clone(), list);
        }
        if !body.contains_key("flow_id") && !body.contains_key("all") {
            drop(r);
            return Ok(());
        }
    }
    {
        let mut st = state().lock().unwrap();
        if let Some(all) = body.get("all").and_then(|v| v.as_bool()) {
            for i in 0..st.txs.len() {
                if all && st.txs[i].spec.group.is_some() {
                    continue; // Only /api/batch switches the batch on (off: with the rest).
                }
                if all {
                    start_tx(&mut st, i);
                } else {
                    stop_tx(&mut st, i);
                }
            }
        } else {
            let id = body.get("flow_id").and_then(|v| v.as_str()).ok_or("flow_id or all required")?;
            if on_demand(id) {
                adopt(&mut st);
            }
            let i = st.txs.iter().position(|t| t.id() == id).ok_or_else(|| format!("unknown flow {id}"))?;
            let name = match body.get("name") {
                None => None,
                Some(Value::Null) => Some(None),
                Some(Value::String(s)) => Some(sanitize_name(s)),
                Some(_) => return Err("name must be a string".into()),
            };
            let quality = match body.get("quality") {
                None | Some(Value::Null) => None,
                Some(Value::String(s)) => Some(Quality::parse(s).ok_or_else(|| format!("quality: {s} is not good | bad | ugly"))?),
                Some(_) => return Err("quality must be good | bad | ugly".into()),
            };
            let on = wanted_on(
                body.get("enabled").and_then(|v| v.as_bool()),
                name.is_some() || quality.is_some(),
                st.txs[i].running.load(Ordering::Acquire),
            );
            if let Some(q) = quality {
                let idx = Quality::ALL.iter().position(|x| *x == q).unwrap() as u8;
                if st.txs[i].quality.swap(idx, Ordering::AcqRel) != idx {
                    println!("[AES67] TX {} quality {}", st.txs[i].id(), q.name());
                }
            }
            if let Some(n) = name {
                rename_tx(&mut st, i, n);
            }
            match on {
                Some(true) => {
                    services::mxl().wake_generator(&st.txs[i].spec.flow.clone());
                    start_tx(&mut st, i)
                }
                Some(false) => {
                    stop_tx(&mut st, i);
                }
                None => {}
            }
        }
    }
    Ok(())
}

/// Gives the state of the batch: its synths (mxl) and its transmitters, in table order. Why: GET /api/batch.
pub fn batch_status() -> Value {
    let st = state().lock().unwrap();
    let txs: Vec<&Tx> = st.txs.iter().filter(|t| t.spec.group.is_some()).collect();
    json!({
        "active": services::mxl().batch_active(),
        "running": txs.iter().any(|t| t.running.load(Ordering::Acquire)),
        "dry_run": dry_run(),
        "refused": wbs_common::profile::refuse_test_signal(),
        "flows": txs.iter().map(|t| {
            let s = &t.spec;
            json!({
                "flow_id": s.id,
                "name": t.name,
                "multicast_ip": t.group.to_string(),
                "channels": s.channels,
                "sample_rate": s.sample_rate,
                "ptime_ms": ptime_text(s.frames, s.sample_rate).parse::<f64>().unwrap_or(1.0),
                "running": t.running.load(Ordering::Acquire),
                "packets": t.packets.load(Ordering::Relaxed),
                "quality": Quality::from_number(t.quality.load(Ordering::Relaxed)).name(),
                "error": t.error.lock().unwrap().clone(),
            })
        }).collect::<Vec<_>>(),
    })
}

/// Serves POST /api/batch: {"active": true|false, "quality": "good|bad|ugly"?}. Gives the batch state.
///
/// Why: the XTM switches each batch synth and transmitter on (SAP announces each at once) or off (SAP deletions).
/// The quality goes to all of them. Without "active", the batch toggles (except when only the quality is given).
pub fn batch_control(body: &serde_json::Map<String, Value>) -> Result<Value, String> {
    let quality = match body.get("quality") {
        None | Some(Value::Null) => None,
        Some(Value::String(q)) => Some(Quality::parse(q).ok_or_else(|| format!("quality: {q} is not good | bad | ugly"))?),
        Some(_) => return Err("quality must be good | bad | ugly".into()),
    };
    let on = match body.get("active") {
        None | Some(Value::Null) if quality.is_some() => None,
        None | Some(Value::Null) => Some(!services::mxl().batch_active()),
        Some(Value::Bool(b)) => Some(*b),
        Some(_) => return Err("active: true / false".into()),
    };
    // The synths start first, so that the first packets of the transmitters have audio.
    if on == Some(true) {
        services::mxl().set_batch(true);
    }
    {
        let mut st = state().lock().unwrap();
        for i in 0..st.txs.len() {
            if st.txs[i].spec.group.is_none() {
                continue;
            }
            if let Some(q) = quality {
                let idx = Quality::ALL.iter().position(|x| *x == q).unwrap() as u8;
                st.txs[i].quality.store(idx, Ordering::Release);
            }
            match on {
                Some(true) => start_tx(&mut st, i),
                Some(false) => {
                    stop_tx(&mut st, i);
                }
                None => {}
            }
        }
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
    let sap_final_off = std::env::var("WBS_AES67_SAP").map(|v| v.trim() == "0").unwrap_or(false);
    GOODBYE.store(old.announce && !sap_final_off, Ordering::SeqCst);
    if old.transmit && !new.transmit {
        let was = stop_all();
        wbs_log::info("AES67", &format!("transmit off by the profile: {} stopped", was.len()));
    } else if old.announce != new.announce {
        let mut st = state().lock().unwrap();
        for t in st.txs.iter_mut().filter(|t| t.running.load(Ordering::Acquire)) {
            if new.announce {
                send_sap(t.id(), t.version, &t.sdp(), false);
                bonjour_register(t);
            } else {
                send_sap(t.id(), t.version, &t.sdp(), true);
                bonjour_unregister(t);
            }
        }
    }
    GOODBYE.store(false, Ordering::SeqCst);
    if new.transmit && old.test_signal() != new.test_signal() {
        test_mode_changed(new.test_signal());
    }
}

/// The test transmitters that TEST MODE stopped, by id. Why: TEST MODE on starts them again as they were left.
fn held() -> &'static std::sync::Mutex<Vec<String>> {
    static H: std::sync::OnceLock<std::sync::Mutex<Vec<String>>> = std::sync::OnceLock::new();
    H.get_or_init(Default::default)
}

/// Follows TEST MODE: off stops each running test transmitter (with its SAP deletion) and keeps its id; on
/// starts the kept ones again, with the same SDPs.
///
/// Why: Tap #10, a TEST MODE switch that holds the test transmitters and gives them back as they were left.
pub(crate) fn test_mode_changed(on: bool) {
    let mut st = state().lock().unwrap();
    let mut h = held().lock().unwrap();
    if on {
        for id in h.drain(..) {
            if let Some(i) = st.txs.iter().position(|t| t.id() == id) {
                start_tx(&mut st, i);
            }
        }
    } else {
        for i in 0..st.txs.len() {
            if is_test(&st.txs[i].spec) && stop_tx(&mut st, i) {
                h.push(st.txs[i].id().to_string());
            }
        }
        wbs_log::info("AES67", &format!("TEST MODE off: {} test transmitter(s) held", h.len()));
    }
}

/// Stops each transmitter, sends the SAP deletions and withdraws the Bonjour records. Gives the labels that ran.
///
/// Why: the teardown of the patchbay (abandon_ship) and a profile without transmit stop all transmitters.
pub fn stop_all() -> Vec<String> {
    let mut st = state().lock().unwrap();
    let mut out = Vec::new();
    for i in 0..st.txs.len() {
        if stop_tx(&mut st, i) {
            out.push(format!("AES67 TX {}", st.txs[i].spec.label));
        }
    }
    out
}
