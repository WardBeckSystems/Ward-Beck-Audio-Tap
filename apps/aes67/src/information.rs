// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The signal information in the SDP of a transmitter: its source, the song, a line fault, the routing and the
//! signal path, and the watcher that announces a change.
//!
//! Why a separate file: to find what a stream carries is one job, apart from the SDP text (sdp.rs). transmitters.rs and
//! control.rs call `sdp_info`; control.rs keeps `routed`; the aes67 service gives `current_song`.

use crate::quality::Quality;
use crate::sap::send_sap;
use crate::sdp::{channel_lines, SdpInformation};
use crate::transmitters::{state, Spec};
use crate::{receiver_fold_flow, ENGINE_FLOWS, LOOP_OUTPUTS, RECEIVER_FOLD_OUTPUTS};
use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use wbs_plugin::{path, services};

/// Gives the signal path of the flow that a transmitter sends, source first (wbs_plugin::path).
///
/// Why: the SDP and the API show where the audio comes from. For a flow that no application describes, the path
/// uses what the XTM says routes into it, and the flow's own description.
pub fn flow_path(flow: &str) -> Vec<String> {
    path::chain_with(flow, &hop_of)
}

/// Gives the hop of a flow: the hop of the application that makes it, then the Web Router crosspoints onto it
/// (POST routed_from). Why: `flow_path` follows the hops back to the source.
fn hop_of(flow: &str) -> Option<path::Hop> {
    let from = routed().lock().unwrap().get(flow).cloned().unwrap_or_default();
    let mut h = path::hop(flow);
    if h.is_none() && from.is_empty() {
        let d = services::mxl().describe(flow).filter(|d| !d.source.is_empty())?;
        return Some(path::Hop::new().step(format!("Generated: {}", d.source)));
    }
    if !from.is_empty() {
        let mut r = h.take().unwrap_or_default();
        let x = ROUTER_OUTS.iter().position(|f| *f == flow).map(|k| format!(" X67-{}", k + 1)).unwrap_or_default();
        let step = format!("Web Router{x}: crosspoints from {}, summed", from.join(" + "));
        // The master: the router sums into the sound card, and then the edge bridge captures it.
        if flow == ENGINE_FLOWS[0] { r.steps.insert(0, step) } else { r.steps.push(step) }
        h = Some(r);
    }
    h
}

/// The outputs of the router, X67-1 … 6, in order. Why: the path names the output of a routed flow.
const ROUTER_OUTS: [&str; 6] = [ENGINE_FLOWS[0], ENGINE_FLOWS[1], ENGINE_FLOWS[2], ENGINE_FLOWS[3], LOOP_OUTPUTS[0].0, LOOP_OUTPUTS[1].0];

/// Gives what the XTM says feeds each MXL flow (POST /api/aes67 {"routed_from": {flow: [inputs]}}).
///
/// Why: only the XTM knows its crosspoints. The SDP info and the path show them.
pub(crate) fn routed() -> &'static Mutex<std::collections::HashMap<String, Vec<String>>> {
    static R: OnceLock<Mutex<std::collections::HashMap<String, Vec<String>>>> = OnceLock::new();
    R.get_or_init(Default::default)
}

/// Gives the masking tape of each MXL flow, as the XTM posts it (POST /api/aes67 {"tapes": {flow: {text, col}}}):
/// (text, colour).
///
/// Why: only the XTM knows the tapes (a turret's name, carried down its rack). The SDP carries them (a=x-wbs-tape and
/// "Tape: …" in the session i=).
pub(crate) fn tapes() -> &'static Mutex<std::collections::HashMap<String, (String, String)>> {
    static T: OnceLock<Mutex<std::collections::HashMap<String, (String, String)>>> = OnceLock::new();
    T.get_or_init(Default::default)
}

/// Gives the song that the browser plays (MPRIS: "Artist - Title"). The info watcher updates it.
/// Why: the SDP info shows "Playing: …" for a flow that the browser feeds.
fn song() -> &'static Mutex<String> {
    static S: OnceLock<Mutex<String>> = OnceLock::new();
    S.get_or_init(Default::default)
}

/// Gives the song now: the song of the watcher, asked again when it is more than 3 s old.
///
/// Why: the aes67 service gives it to other plugins (services::aes67().song()), for example the ANC metadata.
pub fn current_song() -> String {
    static AT: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let stale = AT.lock().unwrap().is_none_or(|t| t.elapsed() >= Duration::from_secs(3));
    if stale {
        *AT.lock().unwrap() = Some(std::time::Instant::now());
        let now = now_playing();
        *song().lock().unwrap() = now;
    }
    song().lock().unwrap().clone()
}

/// Gives the SDP info of a transmitter: source, song, line fault, network quality `q`, routing, channels and path.
///
/// Why: a receiver of the stream sees what it carries, in the SDP (sdp-signal-info).
pub(crate) fn sdp_info(spec: &Spec, q: Quality) -> SdpInformation {
    let desc = services::mxl().describe(&spec.flow);
    let from = routed().lock().unwrap().get(&spec.flow).cloned().unwrap_or_default();
    let mut parts = vec![format!("Source: {}", desc.as_ref().map(|d| d.source.clone()).filter(|s| !s.is_empty()).or_else(|| rx8_source(&spec.flow)).unwrap_or_else(|| spec.label.clone()))];
    if from.iter().any(|f| f.to_ascii_lowercase().contains("browser") || f.to_ascii_lowercase().contains("tab")) {
        let sng = song().lock().unwrap().clone();
        if !sng.is_empty() {
            parts.push(format!("Playing: {sng}"));
        }
    }
    let tape = tapes().lock().unwrap().get(&spec.flow).cloned();
    if let Some((t, _)) = &tape {
        parts.push(format!("Tape: {t}"));
    }
    if let Some(f) = desc.as_ref().map(|d| d.fault.clone()).filter(|f| !f.is_empty()) {
        parts.push(format!("Line fault: {f}"));
    }
    if q != Quality::Good {
        parts.push(format!("Network: {}", q.name()));
    }
    SdpInformation {
        session: parts.join(" · "),
        routed_from: from.join(", "),
        app: path::hop(&spec.flow).and_then(|h| h.app),
        tape: tape.map(|(t, c)| format!("{} {t}", if c.is_empty() { "-".into() } else { c })).unwrap_or_default(),
        channels: desc.map(|d| channel_lines(&d.channels, spec.channel_first, spec.channels)).unwrap_or_default(),
        path: {
            let mut p = flow_path(&spec.flow);
            if spec.channel_first > 0 || services::mxl().flow_info(&spec.flow).is_some_and(|f| f.channel_count > spec.channels) {
                p.push(format!("Channels {} - {} of it", spec.channel_first + 1, spec.channel_first + spec.channels));
            }
            p
        },
    }
}

/// Gives the source of an RX-8 transmitter: "the AMS-81 fold-down of RX 3: <what it receives>".
/// Why: the fold-down flow has no description of its own (sdp-signal-info).
fn rx8_source(flow: &str) -> Option<String> {
    let n = (0..RECEIVER_FOLD_OUTPUTS).find(|&n| receiver_fold_flow(n) == flow)?;
    let st = services::receivers().receivers_status();
    let point = &st[format!("rx{}", n + 1)]["point"];
    let what = point["label"].as_str().filter(|l| !l.is_empty()).or_else(|| point["ref"].as_str()).unwrap_or("nothing received");
    Some(format!("the AMS-81 fold-down of RX {}: {what}", n + 1))
}

/// Gives the song that plays, from the session bus (MPRIS), the browser first: "Artist - Title". "" when none.
/// Why: `current_song` and the info watcher.
fn now_playing() -> String {
    let t = Duration::from_secs(2);
    let Some(names) = wbs_common::run_cmd(&["gdbus", "call", "--session", "--dest", "org.freedesktop.DBus", "--object-path", "/org/freedesktop/DBus", "--method", "org.freedesktop.DBus.ListNames"], t) else {
        return String::new();
    };
    let mut players: Vec<String> = names.split(['\'', ',']).map(str::trim).filter(|n| n.starts_with("org.mpris.MediaPlayer2.")).map(String::from).collect();
    players.sort_by_key(|n| !(n.contains("chrom") || n.contains("firefox") || n.contains("brave")));
    for p in players {
        let Some(out) = wbs_common::run_cmd(&["gdbus", "call", "--session", "--dest", &p, "--object-path", "/org/mpris/MediaPlayer2", "--method", "org.freedesktop.DBus.Properties.GetAll", "org.mpris.MediaPlayer2.Player"], t) else { continue };
        if !out.contains("'PlaybackStatus': <'Playing'>") {
            continue;
        }
        if let Some(s) = parse_mpris(&out) {
            return s;
        }
    }
    String::new()
}

/// Reads "Artist - Title" from a gdbus GetAll dump. Why: `now_playing`; the tests give a fixed dump.
pub(crate) fn parse_mpris(out: &str) -> Option<String> {
    let grab = |key: &str| -> Option<String> {
        let i = out.find(key)? + key.len();
        let rest = &out[i..];
        let q = rest.find('\'')? + 1;
        let end = rest[q..].find('\'')?;
        Some(rest[q..q + end].to_string()).filter(|s| !s.is_empty())
    };
    let title = grab("'xesam:title': <")?;
    Some(match grab("'xesam:artist': <[") {
        Some(a) => format!("{a} - {title}"),
        None => title,
    })
}

/// Starts the info watcher one time. Each 3 s it reads the browser's song, then the SDP info of each running
/// transmitter.
///
/// Why: when the info changes (routing, song, generator settings, line fault), the transmitter withdraws its
/// announcement and announces the new SDP with a new version, as a rename does.
pub(crate) fn ensure_info_watch() {
    static W: OnceLock<()> = OnceLock::new();
    W.get_or_init(|| {
        std::thread::Builder::new()
            .name("aes67-info".into())
            .spawn(|| loop {
                std::thread::sleep(Duration::from_secs(3));
                if wbs_common::is_shutting_down() {
                    return;
                }
                let any = state().lock().unwrap().txs.iter().any(|t| t.running.load(Ordering::Acquire));
                if !any {
                    continue;
                }
                let now = now_playing();
                *song().lock().unwrap() = now;
                let mut st = state().lock().unwrap();
                for t in st.txs.iter_mut().filter(|t| t.running.load(Ordering::Acquire)) {
                    let info = sdp_info(&t.spec, Quality::from_number(t.quality.load(Ordering::Relaxed)));
                    if info == t.info {
                        continue;
                    }
                    send_sap(t.id(), t.version, &t.sdp_with(&t.info), true);
                    t.info = info;
                    t.version = t.version.wrapping_add(1);
                    send_sap(t.id(), t.version, &t.sdp(), false);
                    println!("[AES67] TX {} SDP info: {}", t.id(), t.info.session);
                }
            })
            .ok();
    });
}
