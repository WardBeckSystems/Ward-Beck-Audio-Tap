// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The signal information in the SDP (Session Description Protocol) of a transmitter: its source, the song, a line fault, the routing and the
//! signal path, and the watcher that announces a change.
//!
//! Why a separate file: to find what a stream carries is one job, apart from the SDP text (sdp.rs). transmitters.rs and
//! control.rs call `sdp_info`; control.rs keeps `routed`; the aes67 service gives `current_song`.

use crate::quality::Quality;
use crate::sap::send_sap;
use crate::sdp::{channel_lines, SdpInformation};
use crate::transmitters::{state, Describer, Specification, Transmitter};
use crate::{receiver_fold_flow, ENGINE_FLOWS, LOOP_OUTPUTS, RECEIVER_FOLD_OUTPUTS};
use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use wbs_plugin::{path, services};

/// Gives the signal path of the flow that a transmitter sends, source first (wbs_plugin::path).
///
/// Why: the SDP and the API (Application Programming Interface) show where the audio comes from. For a flow that no application describes, the path
/// uses what the XTM (Ward-Beck XTM console) says routes into it, and the flow's own description.
pub fn flow_path(flow: &str) -> Vec<String> {
    path::chain_with(flow, &hop_of)
}

/// Gives the hop of a flow: the hop of the application that makes it, then the Web Router crosspoints onto it
/// (POST routed_from). Why: `flow_path` follows the hops back to the source.
fn hop_of(flow: &str) -> Option<path::Hop> {
    let from = routed().lock().unwrap().get(flow).cloned().unwrap_or_default();
    let mut hop = path::hop(flow);
    if hop.is_none() && from.is_empty() {
        let description = services::mxl().describe(flow).filter(|description| !description.source.is_empty())?;
        return Some(path::Hop::new().step(format!("Generated: {}", description.source)));
    }
    if !from.is_empty() {
        let mut routed_hop = hop.take().unwrap_or_default();
        let output_name = ROUTER_OUTPUTS.iter().position(|output_flow| *output_flow == flow).map(|output_index| format!(" X67-{}", output_index + 1)).unwrap_or_default();
        let step = format!("Web Router{output_name}: crosspoints from {}, summed", from.join(" + "));
        // The master: the router sums into the sound card, and then the edge bridge captures it.
        if flow == ENGINE_FLOWS[0] { routed_hop.steps.insert(0, step) } else { routed_hop.steps.push(step) }
        hop = Some(routed_hop);
    }
    hop
}

/// The outputs of the router, X67-1 … 6, in order. Why: the path names the output of a routed flow.
const ROUTER_OUTPUTS: [&str; 6] = [ENGINE_FLOWS[0], ENGINE_FLOWS[1], ENGINE_FLOWS[2], ENGINE_FLOWS[3], LOOP_OUTPUTS[0].0, LOOP_OUTPUTS[1].0];

/// Gives what the XTM says feeds each MXL (Media eXchange Layer) flow (POST /api/aes67 {"routed_from": {flow: [inputs]}}).
///
/// Why: only the XTM knows its crosspoints. The SDP information and the path show them.
pub(crate) fn routed() -> &'static Mutex<std::collections::HashMap<String, Vec<String>>> {
    static ROUTED: OnceLock<Mutex<std::collections::HashMap<String, Vec<String>>>> = OnceLock::new();
    ROUTED.get_or_init(Default::default)
}

/// Gives the masking tape of each MXL flow, as the XTM posts it (`POST /api/aes67 {"tapes": {flow: {text, col}}}`):
/// (text, colour).
///
/// Why: only the XTM knows the tapes (a turret's name, carried down its rack). The SDP carries them (a=x-wbs-tape and
/// "Tape: …" in the session i=).
pub(crate) fn tapes() -> &'static Mutex<std::collections::HashMap<String, (String, String)>> {
    static TAPES: OnceLock<Mutex<std::collections::HashMap<String, (String, String)>>> = OnceLock::new();
    TAPES.get_or_init(Default::default)
}

/// Gives the song that the browser plays (MPRIS (Media Player Remote Interfacing Specification): "Artist - Title"). The information watcher updates it.
/// Why: the SDP information shows "Playing: …" for a flow that the browser feeds.
fn song() -> &'static Mutex<String> {
    static SONG: OnceLock<Mutex<String>> = OnceLock::new();
    SONG.get_or_init(Default::default)
}

/// Gives the song now: the song of the watcher, asked again when it is more than 3 s old.
///
/// Why: the aes67 service gives it to other plugins (services::aes67().song()), for example the ANC (Ancillary data) metadata.
pub fn current_song() -> String {
    static ASKED_AT: Mutex<Option<std::time::Instant>> = Mutex::new(None);
    let stale = ASKED_AT.lock().unwrap().is_none_or(|asked| asked.elapsed() >= Duration::from_secs(3));
    if stale {
        *ASKED_AT.lock().unwrap() = Some(std::time::Instant::now());
        let now = now_playing();
        *song().lock().unwrap() = now;
    }
    song().lock().unwrap().clone()
}

/// Gives the SDP information of a transmitter: source, song, line fault, network quality `quality`, routing, channels and path.
///
/// Why: a receiver of the stream sees what it carries, in the SDP (sdp-signal-info).
pub(crate) fn sdp_information(specification: &Specification, quality: Quality) -> SdpInformation {
    let description = services::mxl().describe(&specification.flow);
    let from = routed().lock().unwrap().get(&specification.flow).cloned().unwrap_or_default();
    let mut parts = vec![format!("Source: {}", description.as_ref().map(|description| description.source.clone()).filter(|source| !source.is_empty()).or_else(|| receiver_fold_source(&specification.flow)).unwrap_or_else(|| specification.label.clone()))];
    if from.iter().any(|input| input.to_ascii_lowercase().contains("browser") || input.to_ascii_lowercase().contains("tab")) {
        let playing = song().lock().unwrap().clone();
        if !playing.is_empty() {
            parts.push(format!("Playing: {playing}"));
        }
    }
    let tape = tapes().lock().unwrap().get(&specification.flow).cloned();
    if let Some((tape_text, _)) = &tape {
        parts.push(format!("Tape: {tape_text}"));
    }
    if let Some(fault) = description.as_ref().map(|description| description.fault.clone()).filter(|fault| !fault.is_empty()) {
        parts.push(format!("Line fault: {fault}"));
    }
    if quality != Quality::Good {
        parts.push(format!("Network: {}", quality.name()));
    }
    SdpInformation {
        session: parts.join(" · "),
        routed_from: from.join(", "),
        app: path::hop(&specification.flow).and_then(|hop| hop.app),
        tape: tape.map(|(tape_text, colour)| format!("{} {tape_text}", if colour.is_empty() { "-".into() } else { colour })).unwrap_or_default(),
        channels: description.map(|description| channel_lines(&description.channels, specification.channel_first, specification.channels)).unwrap_or_default(),
        path: {
            let mut path_steps = flow_path(&specification.flow);
            if specification.channel_first > 0 || services::mxl().flow_information(&specification.flow).is_some_and(|input| input.channel_count > specification.channels) {
                path_steps.push(format!("Channels {} - {} of it", specification.channel_first + 1, specification.channel_first + specification.channels));
            }
            path_steps
        },
    }
}

/// Gives the source of an RX-8 transmitter: "the AMS-81 fold-down of RX 3: <what it receives>".
/// Why: the fold-down flow has no description of its own (sdp-signal-info).
fn receiver_fold_source(flow: &str) -> Option<String> {
    let receiver_index = (0..RECEIVER_FOLD_OUTPUTS).find(|&receiver_index| receiver_fold_flow(receiver_index) == flow)?;
    let receivers_status = services::receivers().receivers_status();
    let point = &receivers_status[format!("rx{}", receiver_index + 1)]["point"];
    let what = point["label"].as_str().filter(|label| !label.is_empty()).or_else(|| point["ref"].as_str()).unwrap_or("nothing received");
    Some(format!("the AMS-81 fold-down of RX {}: {what}", receiver_index + 1))
}

/// Gives the song that plays, from the session bus (MPRIS), the browser first: "Artist - Title". "" when none.
/// Why: `current_song` and the information watcher.
fn now_playing() -> String {
    let timeout = Duration::from_secs(2);
    let Some(names) = wbs_common::run_command(&["gdbus", "call", "--session", "--dest", "org.freedesktop.DBus", "--object-path", "/org/freedesktop/DBus", "--method", "org.freedesktop.DBus.ListNames"], timeout) else {
        return String::new();
    };
    let mut players: Vec<String> = names.split(['\'', ',']).map(str::trim).filter(|name| name.starts_with("org.mpris.MediaPlayer2.")).map(String::from).collect();
    players.sort_by_key(|name| !(name.contains("chrom") || name.contains("firefox") || name.contains("brave")));
    for player in players {
        let Some(out) = wbs_common::run_command(&["gdbus", "call", "--session", "--dest", &player, "--object-path", "/org/mpris/MediaPlayer2", "--method", "org.freedesktop.DBus.Properties.GetAll", "org.mpris.MediaPlayer2.Player"], timeout) else { continue };
        if !out.contains("'PlaybackStatus': <'Playing'>") {
            continue;
        }
        if let Some(song) = parse_mpris(&out) {
            return song;
        }
    }
    String::new()
}

/// Reads "Artist - Title" from a gdbus GetAll dump. Why: `now_playing`; the tests give a fixed dump.
pub(crate) fn parse_mpris(dump: &str) -> Option<String> {
    let grab = |key: &str| -> Option<String> {
        let start = dump.find(key)? + key.len();
        let rest = &dump[start..];
        let value_start = rest.find('\'')? + 1;
        let end = rest[value_start..].find('\'')?;
        Some(rest[value_start..value_start + end].to_string()).filter(|value| !value.is_empty())
    };
    let title = grab("'xesam:title': <")?;
    Some(match grab("'xesam:artist': <[") {
        Some(artist) => format!("{artist} - {title}"),
        None => title,
    })
}

/// Starts the information watcher one time. Each 3 s it reads the browser's song, then the SDP information of each running
/// transmitter.
///
/// Why: when the information changes (routing, song, generator settings, line fault), the transmitter withdraws its
/// announcement and announces the new SDP with a new version, as a rename does.
pub(crate) fn ensure_information_watch() {
    static WATCH_STARTED: OnceLock<()> = OnceLock::new();
    WATCH_STARTED.get_or_init(|| {
        std::thread::Builder::new()
            .name("aes67-info".into())
            .spawn(|| loop {
                std::thread::sleep(Duration::from_secs(3));
                if wbs_common::is_shutting_down() {
                    return;
                }
                let any = state().lock().unwrap().transmitters.iter().any(|transmitter| transmitter.running.load(Ordering::Acquire));
                if !any {
                    continue;
                }
                let now = now_playing();
                *song().lock().unwrap() = now;
                // The table is held for the copy, and again for the change: the information of each transmitter is made
                // between the two, because it asks the plugins on the signal path (transmitters.rs, `Describer`).
                let copies: Vec<Describer> = {
                    let state_table = state().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                    state_table.transmitters.iter().filter(|transmitter| transmitter.running.load(Ordering::Acquire)).map(Transmitter::describer).collect()
                };
                let made: Vec<(Describer, SdpInformation)> = copies.into_iter().map(|describer| { let information = describer.information(); (describer, information) }).collect();
                let mut state_table = state().lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                for (describer, information) in made {
                    // A transmitter that stopped, or whose name or quality changed meanwhile, is left for the next look.
                    let Some(transmitter) = state_table.transmitters.iter_mut().find(|transmitter| transmitter.id() == describer.id()) else { continue };
                    if !transmitter.running.load(Ordering::Acquire) || !describer.is_of(transmitter) || information == transmitter.information {
                        continue;
                    }
                    send_sap(transmitter.id(), transmitter.version, &transmitter.sdp_with(&transmitter.information), true);
                    transmitter.information = information;
                    transmitter.version = transmitter.version.wrapping_add(1);
                    send_sap(transmitter.id(), transmitter.version, &transmitter.sdp_with(&transmitter.information), false);
                    println!("[AES67] TX {} SDP info: {}", transmitter.id(), transmitter.information.session);
                }
                // A new version must survive a restart: a receiver must not see it go back.
                crate::remembered::persist(&state_table);
            })
            .ok();
    });
}
