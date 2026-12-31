// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The named outputs of the console as sound card inputs: `WBS MASTER`, `WBS SUB 1` … `8`, `WBS AUX 1` … `4`, `WBS MON SPKR` and
//! `WBS MON CUE`. Any app that records from a sound card (OBS (Open Broadcaster Software), REAPER, a browser …) finds them in its list.
//!
//! Why: user, 2026-12-16: "there should be in the tap... virtual soundcard", "the named outputs of the console",
//! "should be sources for soundcards to consume", "all virtual sound cards should be WBS not Ward-Beck", "shorter".
//!
//! How (Linux, PipeWire): one 14-channel sink, the output card, carries MASTER, the SUBs and the AUXes. Each name is a
//! remap of its channels. One player feeds the card, so all the names cost one client of the sound server, which has
//! 64. The monitors are remaps of hardware 1 and hardware 2. The player runs only while an app records from a bus. The sources
//! have their own clock: with no Tap they give silence, and no app hangs on them (REAPER did, 2026-11-25).

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use wbs_common::{demand, dry_run, shutdown_flag};
use wbs_common::pactl::run_command;
use wbs_plugin::buses::OUT_CARD;
use wbs_rackio::{Reader, MAXIMUM_BLOCK};

use crate::{load_module, HW1};

/// The streams on the card, in the order of its channels: flow, channels. Why: the bucket of the faders writes them.
const FEED: [(&str, usize); 3] = [("wbs-faders-master", 2), ("wbs-faders-sub", 8), ("wbs-faders-aux", 4)]; // the card carries auxiliary 1-4 (its 14 channels); auxiliary 5-8 are on the flow;
/// The channels of the card.
const CHANNELS: usize = 14;
/// The start of the name of each source. Why: the meters and the pickers of the Tap leave these sources out.
pub const PREFIX: &str = "wbs_out_";

/// One named output.
#[derive(Clone, Debug, PartialEq)]
pub struct Out {
    /// The source name in PipeWire.
    pub id: String,
    /// What the app shows.
    pub label: String,
    /// The sink whose monitor it takes, and the first channel on the card (None: a stereo monitor).
    pub from: &'static str,
    pub at: Option<usize>,
    pub channels: usize,
}

/// Gives the named outputs, in the order of the console. Why: the cards, the API (Application Programming Interface) and the tests read one list.
pub fn outputs() -> Vec<Out> {
    let bus = |id: String, label: String, at: usize, channels: usize| Out { id: format!("{PREFIX}{id}"), label, from: OUT_CARD, at: Some(at), channels };
    let monitor = |id: &str, label: &str, from: &'static str| Out { id: format!("{PREFIX}{id}"), label: label.into(), from, at: None, channels: 2 };
    let mut list = vec![bus("master".into(), "WBS MASTER".into(), 0, 2)];
    list.extend((1..=8).map(|number| bus(format!("sub{number}"), format!("WBS SUB {number}"), 1 + number, 1)));
    list.extend((1..=4).map(|number| bus(format!("aux{number}"), format!("WBS AUX {number}"), 9 + number, 1)));
    list.push(monitor("mon_spkr", "WBS MON SPKR", HW1));
    list.push(monitor("mon_cue", "WBS MON CUE", wbs_plugin::buses::HW2));
    list
}

fn auxiliary_map(from: usize, count: usize) -> String {
    (from..from + count).map(|index| format!("aux{index}")).collect::<Vec<_>>().join(",")
}

/// The module arguments of the card. Why: the sound server needs it before the sources.
fn card_arguments() -> Vec<String> {
    vec![
        "module-null-sink".into(),
        format!("sink_name={OUT_CARD}"),
        format!("channels={CHANNELS}"),
        format!("channel_map={}", auxiliary_map(0, CHANNELS)),
        "sink_properties='device.description=\"WBS internal Outputs\" node.nick=\"WBS internal Outputs\" priority.session=0 priority.driver=0'".into(),
    ]
}

/// The module arguments of one source.
///
/// Why priority 0: a new source must never become the default input of the desktop.
fn source_arguments(output: &Out) -> Vec<String> {
    let names = if output.channels == 2 { "front-left,front-right" } else { "mono" };
    let master = output.at.map_or(names.to_string(), |first| auxiliary_map(first, output.channels));
    vec![
        "module-remap-source".into(),
        format!("source_name={}", output.id),
        format!("master={}.monitor", output.from),
        format!("channels={}", output.channels),
        format!("channel_map={names}"),
        format!("master_channel_map={master}"),
        "remix=no".into(),
        format!("source_properties='device.description=\"{0}\" node.nick=\"{0}\" device.icon_name=audio-card priority.session=0 priority.driver=0'", output.label),
    ]
}

/// Reads `pactl list short sources`: each of our sources that is there, and if an app records from it.
fn parse(short: &str) -> Vec<(String, bool)> {
    short
        .lines()
        .filter_map(|line| {
            let parts: Vec<&str> = line.split('\t').collect();
            (parts.len() > 1 && parts[1].starts_with(PREFIX)).then(|| (parts[1].to_string(), parts.last().is_some_and(|state| state.trim() == "RUNNING")))
        })
        .collect()
}

/// The outputs that an app records from now. Why: the API tells it, and the player runs for it.
static IN_USE: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Gives the answer of GET /api/soundcards: each output, and if an app records from it.
pub fn status() -> Value {
    let used = IN_USE.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone();
    json!({"outputs": outputs().iter().map(|output| json!({"source": output.id, "label": output.label, "channels": output.channels, "in_use": used.contains(&output.id)})).collect::<Vec<_>>()})
}

/// Makes what is missing of the card and its sources, and gives the state of the sources. Why: a restart of the Tap or
/// of the sound server takes them away.
fn ensure() -> Vec<(String, bool)> {
    let (code, out, _) = run_command(&["pactl", "list", "short", "sources"]);
    if code != 0 {
        return Vec::new();
    }
    let there = parse(&out);
    let has_sink = |sink: &str| out.lines().any(|line| line.split('\t').nth(1) == Some(&format!("{sink}.monitor")));
    // While the patchbay builds its buses there is nothing to remap yet.
    let missing: Vec<Out> = outputs().into_iter().filter(|output| !there.iter().any(|present| present.0 == output.id)).collect();
    if missing.is_empty() || !has_sink(HW1) {
        return there;
    }
    if !has_sink(OUT_CARD) {
        load_module(&card_arguments());
    }
    for output in missing {
        load_module(&source_arguments(&output));
    }
    parse(&run_command(&["pactl", "list", "short", "sources"]).1)
}

/// Plays the three buses into the card while `run` is on. Why: see the file.
fn feed(run: Arc<AtomicBool>) {
    let spawn = || -> Option<Child> {
        Command::new("pacat")
            .args(["--playback", "--raw", &format!("--device={OUT_CARD}"), "--format=float32le", "--rate=48000"])
            .args([format!("--channels={CHANNELS}"), format!("--channel-map={}", auxiliary_map(0, CHANNELS))])
            // 60 milliseconds: at 20 milliseconds a loaded computer gave clicks (test of 2026-12-16).
            // Without dont-reconnect, PipeWire moves the player to the speakers when the card goes (found 2026-12-14).
            .args(["--latency-msec=60", "--property=node.dont-reconnect=true", "--client-name=WBS OUTPUTS"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()
    };
    // The player is a link of the paths from each bus flow into the card while it plays (wbs_plugin::path::link,
    // the SDP (Session Description Protocol) contract). A refused link (feedback): no player.
    let mut links = Vec::new();
    for (id, _) in FEED {
        match wbs_plugin::path::link(&format!("flow:{id}"), OUT_CARD, format!("patchbay WBS OUTPUTS {id} -> {OUT_CARD}: pacat")) {
            Ok(link) => links.push(link),
            Err(error) => {
                println!("[SAFEGUARD] WBS OUTPUTS player not started: {error}");
                return;
            }
        }
    }
    let Some(mut child) = spawn() else { return };
    let mut pipe = child.stdin.take();
    let mut inputs: [Option<(Reader, usize)>; 3] = [None, None, None];
    let (mut tried, mut moved) = (None::<Instant>, Instant::now());
    let mut bytes: Vec<u8> = Vec::new();
    while run.load(Ordering::Acquire) && !shutdown_flag().load(Ordering::Relaxed) {
        // Open what is not open, and all again when nothing moves: the faders started again, with new rings.
        if tried.is_none_or(|time| time.elapsed() > Duration::from_secs(1)) && (inputs.iter().any(Option::is_none) || moved.elapsed() > Duration::from_secs(1)) {
            tried = Some(Instant::now());
            for (input, (id, _)) in inputs.iter_mut().zip(FEED) {
                *input = Reader::open(id).and_then(|reader| reader.head().map(|head| (reader, head)));
            }
        }
        let new = |input: &Option<(Reader, usize)>| input.as_ref().and_then(|(reader, cursor)| reader.head().map(|head| (head + reader.ring_length() - cursor) % reader.ring_length().max(1)));
        // The bucket writes the three one after the other: take what all of them have.
        let frames = inputs.iter().filter_map(new).min().unwrap_or(0).min(MAXIMUM_BLOCK);
        if frames == 0 {
            std::thread::sleep(Duration::from_millis(3));
            continue;
        }
        moved = Instant::now();
        bytes.clear();
        bytes.resize(frames * CHANNELS * 4, 0);
        let mut at = 0;
        for (input, (_, width)) in inputs.iter_mut().zip(FEED) {
            if let Some((reader, cursor)) = input {
                for (channel_index, channel) in reader.read(*cursor, frames).iter().take(width).enumerate() {
                    for (frame, sample) in channel.iter().take(frames).enumerate() {
                        let offset = (frame * CHANNELS + at + channel_index) * 4;
                        bytes[offset..offset + 4].copy_from_slice(&sample.to_le_bytes());
                    }
                }
                *cursor = (*cursor + frames) % reader.ring_length().max(1);
            }
            at += width;
        }
        if pipe.as_mut().is_none_or(|stdin| stdin.write_all(&bytes).is_err()) {
            break; // the card went: the next look makes it again, and starts a player
        }
    }
    drop(pipe);
    let _ = child.kill();
    let _ = child.wait();
    drop(links);
}

/// Keeps the card and its sources there, and plays the buses while an app records one. It runs until shutdown.
///
/// Why `pactl subscribe`: it tells when an app starts or stops to record, so nothing polls the sound server.
pub fn worker() {
    if cfg!(test) || !cfg!(target_os = "linux") || dry_run() {
        return;
    }
    let bell: Arc<(Mutex<bool>, Condvar)> = Arc::default();
    let ear_bell = bell.clone();
    wbs_common::spawn_named("outcards-ear", move || loop {
        let mut command = Command::new("pactl");
        command.arg("subscribe").env("LC_ALL", "C").stdout(Stdio::piped()).stderr(Stdio::null());
        // It holds a client of the sound server: it must not run on after the Tap.
        wbs_sys::die_with_parent(&mut command);
        if let Ok(mut child) = command.spawn() {
            if let Some(stdout) = child.stdout.take() {
                for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                    if line.contains("source-output") || (line.contains("'remove'") && line.contains("module")) {
                        *ear_bell.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = true;
                        ear_bell.1.notify_one();
                    }
                }
            }
            let _ = child.kill();
            let _ = child.wait();
        }
        std::thread::sleep(Duration::from_secs(2));
    });
    let mut player: Option<(Arc<AtomicBool>, std::thread::JoinHandle<()>)> = None;
    while !shutdown_flag().load(Ordering::Relaxed) {
        let now = ensure();
        let used: Vec<String> = now.into_iter().filter(|source| source.1).map(|source| source.0).collect();
        let want = outputs().iter().any(|output| output.at.is_some() && used.contains(&output.id));
        demand::hold("soundcards", !used.is_empty());
        *IN_USE.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) = used;
        if player.as_ref().is_some_and(|running| !want || running.1.is_finished()) {
            if let Some((run, handle)) = player.take() {
                run.store(false, Ordering::Release);
                let _ = handle.join();
            }
        }
        if want && player.is_none() {
            let run = Arc::new(AtomicBool::new(true));
            let running = run.clone();
            player = Some((run, wbs_common::spawn_named("outcards-play", move || feed(running))));
        }
        // A bell, or 10 s: an app that starts is heard at once. The short wait lets the state of the source settle.
        let rung = bell.0.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let (mut rung_guard, _) = bell.1.wait_timeout_while(rung, Duration::from_secs(if want { 2 } else { 10 }), |rung| !*rung).unwrap_or_else(|poisoned| poisoned.into_inner());
        *rung_guard = false;
        drop(rung_guard);
        std::thread::sleep(Duration::from_millis(150));
    }
    demand::hold("soundcards", false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_are_short_and_cover_the_card_one_time() {
        let outputs = outputs();
        assert_eq!(outputs.len(), 1 + 8 + 4 + 2);
        assert!(outputs.iter().all(|output| output.label.starts_with("WBS ") && output.label.len() <= 12 && output.id.starts_with(PREFIX)));
        let mut seen: Vec<usize> = outputs.iter().filter_map(|output| output.at.map(|first| first..first + output.channels)).flatten().collect();
        seen.sort_unstable();
        assert_eq!(seen, (0..CHANNELS).collect::<Vec<_>>());
        assert_eq!(FEED.iter().map(|feed| feed.1).sum::<usize>(), CHANNELS);
        let auxiliary_3 = outputs.iter().find(|output| output.label == "WBS AUX 3").unwrap();
        let arguments = source_arguments(auxiliary_3).join(" ");
        assert!(arguments.contains("source_name=wbs_out_aux3 master=wbs_out_card.monitor channels=1 channel_map=mono master_channel_map=aux12 "), "{arguments}");
        assert!(source_arguments(&outputs[13]).join(" ").contains("master=wbs_hw1.monitor channels=2 channel_map=front-left,front-right master_channel_map=front-left,front-right"));
    }

    #[test]
    fn an_app_that_records_is_seen() {
        let out = "1\twbs_hw1.monitor\tPipeWire\tf\tRUNNING\n2\twbs_out_aux1\tPipeWire\tf\tSUSPENDED\n3\twbs_out_sub2\tPipeWire\tf\tRUNNING\n";
        assert_eq!(parse(out), [("wbs_out_aux1".to_string(), false), ("wbs_out_sub2".to_string(), true)]);
    }
}
