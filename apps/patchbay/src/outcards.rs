// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The named outputs of the console as sound card inputs: WBS MASTER, WBS SUB 1 … 8, WBS AUX 1 … 4, WBS MON SPKR and
//! WBS MON CUE. Any app that records from a sound card (OBS, REAPER, a browser …) finds them in its list.
//!
//! Why: user, 2026-12-16: "there should be in the tap... virtual soundcard", "the named outputs of the console",
//! "should be sources for soundcards to consume", "all virtual sound cards should be WBS not Ward-Beck", "shorter".
//!
//! How (Linux, PipeWire): one 14-channel sink, the output card, carries MASTER, the SUBs and the AUXes. Each name is a
//! remap of its channels. One player feeds the card, so all the names cost one client of the sound server, which has
//! 64. The monitors are remaps of HW 1 and HW 2. The player runs only while an app records from a bus. The sources
//! have their own clock: with no Tap they give silence, and no app hangs on them (REAPER did, 2026-11-25).

use std::io::{BufRead, BufReader, Write};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use wbs_common::{demand, dry_run, shutdown_flag};
use wbs_common::pactl::run_cmd;
use wbs_plugin::buses::OUT_CARD;
use wbs_rackio::{Reader, MAX_BLOCK};

use crate::{load_module, HW1};

/// The streams on the card, in the order of its channels: flow, channels. Why: the bucket of the faders writes them.
const FEED: [(&str, usize); 3] = [("wbs-faders-master", 2), ("wbs-faders-sub", 8), ("wbs-faders-aux", 4)]; // the card carries AUX 1-4 (its 14 channels); AUX 5-8 are on the flow;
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

/// Gives the named outputs, in the order of the console. Why: the cards, the API and the tests read one list.
pub fn outs() -> Vec<Out> {
    let bus = |id: String, label: String, at: usize, channels: usize| Out { id: format!("{PREFIX}{id}"), label, from: OUT_CARD, at: Some(at), channels };
    let mon = |id: &str, label: &str, from: &'static str| Out { id: format!("{PREFIX}{id}"), label: label.into(), from, at: None, channels: 2 };
    let mut v = vec![bus("master".into(), "WBS MASTER".into(), 0, 2)];
    v.extend((1..=8).map(|n| bus(format!("sub{n}"), format!("WBS SUB {n}"), 1 + n, 1)));
    v.extend((1..=4).map(|n| bus(format!("aux{n}"), format!("WBS AUX {n}"), 9 + n, 1)));
    v.push(mon("mon_spkr", "WBS MON SPKR", HW1));
    v.push(mon("mon_cue", "WBS MON CUE", wbs_plugin::buses::HW2));
    v
}

fn aux_map(from: usize, n: usize) -> String {
    (from..from + n).map(|i| format!("aux{i}")).collect::<Vec<_>>().join(",")
}

/// The module arguments of the card. Why: the sound server needs it before the sources.
fn card_args() -> Vec<String> {
    vec![
        "module-null-sink".into(),
        format!("sink_name={OUT_CARD}"),
        format!("channels={CHANNELS}"),
        format!("channel_map={}", aux_map(0, CHANNELS)),
        "sink_properties='device.description=\"WBS internal Outputs\" node.nick=\"WBS internal Outputs\" priority.session=0 priority.driver=0'".into(),
    ]
}

/// The module arguments of one source.
///
/// Why priority 0: a new source must never become the default input of the desktop.
fn source_args(o: &Out) -> Vec<String> {
    let names = if o.channels == 2 { "front-left,front-right" } else { "mono" };
    let master = o.at.map_or(names.to_string(), |a| aux_map(a, o.channels));
    vec![
        "module-remap-source".into(),
        format!("source_name={}", o.id),
        format!("master={}.monitor", o.from),
        format!("channels={}", o.channels),
        format!("channel_map={names}"),
        format!("master_channel_map={master}"),
        "remix=no".into(),
        format!("source_properties='device.description=\"{0}\" node.nick=\"{0}\" device.icon_name=audio-card priority.session=0 priority.driver=0'", o.label),
    ]
}

/// Reads `pactl list short sources`: each of our sources that is there, and if an app records from it.
fn parse(short: &str) -> Vec<(String, bool)> {
    short
        .lines()
        .filter_map(|l| {
            let p: Vec<&str> = l.split('\t').collect();
            (p.len() > 1 && p[1].starts_with(PREFIX)).then(|| (p[1].to_string(), p.last().is_some_and(|s| s.trim() == "RUNNING")))
        })
        .collect()
}

/// The outputs that an app records from now. Why: the API tells it, and the player runs for it.
static IN_USE: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// Gives the answer of GET /api/soundcards: each output, and if an app records from it.
pub fn status() -> Value {
    let used = IN_USE.lock().unwrap_or_else(|e| e.into_inner()).clone();
    json!({"outputs": outs().iter().map(|o| json!({"source": o.id, "label": o.label, "channels": o.channels, "in_use": used.contains(&o.id)})).collect::<Vec<_>>()})
}

/// Makes what is missing of the card and its sources, and gives the state of the sources. Why: a restart of the Tap or
/// of the sound server takes them away.
fn ensure() -> Vec<(String, bool)> {
    let (code, out, _) = run_cmd(&["pactl", "list", "short", "sources"]);
    if code != 0 {
        return Vec::new();
    }
    let there = parse(&out);
    let has_sink = |s: &str| out.lines().any(|l| l.split('\t').nth(1) == Some(&format!("{s}.monitor")));
    // While the patchbay builds its buses there is nothing to remap yet.
    let missing: Vec<Out> = outs().into_iter().filter(|o| !there.iter().any(|t| t.0 == o.id)).collect();
    if missing.is_empty() || !has_sink(HW1) {
        return there;
    }
    if !has_sink(OUT_CARD) {
        load_module(&card_args());
    }
    for o in missing {
        load_module(&source_args(&o));
    }
    parse(&run_cmd(&["pactl", "list", "short", "sources"]).1)
}

/// Plays the three buses into the card while `run` is on. Why: see the file.
fn feed(run: Arc<AtomicBool>) {
    let spawn = || -> Option<Child> {
        Command::new("pacat")
            .args(["--playback", "--raw", &format!("--device={OUT_CARD}"), "--format=float32le", "--rate=48000"])
            .args([format!("--channels={CHANNELS}"), format!("--channel-map={}", aux_map(0, CHANNELS))])
            // 60 ms: at 20 ms a loaded computer gave clicks (test of 2026-12-16).
            // Without dont-reconnect, PipeWire moves the player to the speakers when the card goes (found 2026-12-14).
            .args(["--latency-msec=60", "--property=node.dont-reconnect=true", "--client-name=WBS OUTPUTS"])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .ok()
    };
    // The player is a link of the paths from each bus flow into the card while it plays (wbs_plugin::path::link,
    // the SDP contract). A refused link (feedback): no player.
    let mut links = Vec::new();
    for (id, _) in FEED {
        match wbs_plugin::path::link(&format!("flow:{id}"), OUT_CARD, format!("patchbay WBS OUTPUTS {id} -> {OUT_CARD}: pacat")) {
            Ok(l) => links.push(l),
            Err(e) => {
                println!("[SAFEGUARD] WBS OUTPUTS player not started: {e}");
                return;
            }
        }
    }
    let Some(mut child) = spawn() else { return };
    let mut pipe = child.stdin.take();
    let mut ins: [Option<(Reader, usize)>; 3] = [None, None, None];
    let (mut tried, mut moved) = (None::<Instant>, Instant::now());
    let mut bytes: Vec<u8> = Vec::new();
    while run.load(Ordering::Acquire) && !shutdown_flag().load(Ordering::Relaxed) {
        // Open what is not open, and all again when nothing moves: the faders started again, with new rings.
        if tried.is_none_or(|t| t.elapsed() > Duration::from_secs(1)) && (ins.iter().any(Option::is_none) || moved.elapsed() > Duration::from_secs(1)) {
            tried = Some(Instant::now());
            for (i, (id, _)) in ins.iter_mut().zip(FEED) {
                *i = Reader::open(id).and_then(|r| r.head().map(|h| (r, h)));
            }
        }
        let new = |i: &Option<(Reader, usize)>| i.as_ref().and_then(|(r, c)| r.head().map(|h| (h + r.len() - c) % r.len().max(1)));
        // The bucket writes the three one after the other: take what all of them have.
        let n = ins.iter().filter_map(new).min().unwrap_or(0).min(MAX_BLOCK);
        if n == 0 {
            std::thread::sleep(Duration::from_millis(3));
            continue;
        }
        moved = Instant::now();
        bytes.clear();
        bytes.resize(n * CHANNELS * 4, 0);
        let mut at = 0;
        for (i, (_, width)) in ins.iter_mut().zip(FEED) {
            if let Some((r, c)) = i {
                for (k, ch) in r.read(*c, n).iter().take(width).enumerate() {
                    for (f, v) in ch.iter().take(n).enumerate() {
                        let o = (f * CHANNELS + at + k) * 4;
                        bytes[o..o + 4].copy_from_slice(&v.to_le_bytes());
                    }
                }
                *c = (*c + n) % r.len().max(1);
            }
            at += width;
        }
        if pipe.as_mut().is_none_or(|p| p.write_all(&bytes).is_err()) {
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
    let b = bell.clone();
    wbs_common::spawn_named("outcards-ear", move || loop {
        if let Ok(mut c) = Command::new("pactl").arg("subscribe").env("LC_ALL", "C").stdout(Stdio::piped()).stderr(Stdio::null()).spawn() {
            if let Some(o) = c.stdout.take() {
                for l in BufReader::new(o).lines().map_while(Result::ok) {
                    if l.contains("source-output") || (l.contains("'remove'") && l.contains("module")) {
                        *b.0.lock().unwrap_or_else(|e| e.into_inner()) = true;
                        b.1.notify_one();
                    }
                }
            }
            let _ = c.kill();
            let _ = c.wait();
        }
        std::thread::sleep(Duration::from_secs(2));
    });
    let mut player: Option<(Arc<AtomicBool>, std::thread::JoinHandle<()>)> = None;
    while !shutdown_flag().load(Ordering::Relaxed) {
        let now = ensure();
        let used: Vec<String> = now.into_iter().filter(|s| s.1).map(|s| s.0).collect();
        let want = outs().iter().any(|o| o.at.is_some() && used.contains(&o.id));
        demand::hold("soundcards", !used.is_empty());
        *IN_USE.lock().unwrap_or_else(|e| e.into_inner()) = used;
        if player.as_ref().is_some_and(|p| !want || p.1.is_finished()) {
            if let Some((run, h)) = player.take() {
                run.store(false, Ordering::Release);
                let _ = h.join();
            }
        }
        if want && player.is_none() {
            let run = Arc::new(AtomicBool::new(true));
            let r = run.clone();
            player = Some((run, wbs_common::spawn_named("outcards-play", move || feed(r))));
        }
        // A bell, or 10 s: an app that starts is heard at once. The short wait lets the state of the source settle.
        let g = bell.0.lock().unwrap_or_else(|e| e.into_inner());
        let (mut g, _) = bell.1.wait_timeout_while(g, Duration::from_secs(if want { 2 } else { 10 }), |rung| !*rung).unwrap_or_else(|e| e.into_inner());
        *g = false;
        drop(g);
        std::thread::sleep(Duration::from_millis(150));
    }
    demand::hold("soundcards", false);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_names_are_short_and_cover_the_card_one_time() {
        let v = outs();
        assert_eq!(v.len(), 1 + 8 + 4 + 2);
        assert!(v.iter().all(|o| o.label.starts_with("WBS ") && o.label.len() <= 12 && o.id.starts_with(PREFIX)));
        let mut seen: Vec<usize> = v.iter().filter_map(|o| o.at.map(|a| a..a + o.channels)).flatten().collect();
        seen.sort_unstable();
        assert_eq!(seen, (0..CHANNELS).collect::<Vec<_>>());
        assert_eq!(FEED.iter().map(|f| f.1).sum::<usize>(), CHANNELS);
        let a3 = v.iter().find(|o| o.label == "WBS AUX 3").unwrap();
        let args = source_args(a3).join(" ");
        assert!(args.contains("source_name=wbs_out_aux3 master=wbs_out_card.monitor channels=1 channel_map=mono master_channel_map=aux12 "), "{args}");
        assert!(source_args(&v[13]).join(" ").contains("master=wbs_hw1.monitor channels=2 channel_map=front-left,front-right master_channel_map=front-left,front-right"));
    }

    #[test]
    fn an_app_that_records_is_seen() {
        let out = "1\twbs_hw1.monitor\tPipeWire\tf\tRUNNING\n2\twbs_out_aux1\tPipeWire\tf\tSUSPENDED\n3\twbs_out_sub2\tPipeWire\tf\tRUNNING\n";
        assert_eq!(parse(out), [("wbs_out_aux1".to_string(), false), ("wbs_out_sub2".to_string(), true)]);
    }
}
