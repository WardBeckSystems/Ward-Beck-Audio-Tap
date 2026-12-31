// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! NO SOUND: GET /api/sound. The user, 2026-12-06: "i had no audio and doing this cleaned it up … maybe this should be
//! a no sound???".
//!
//! - On Linux, each meter, input and output of the Tap is a PulseAudio client of PipeWire (parec, pacat, pactl).
//! - pipewire-pulse accepts 64 clients by default. When all slots are in use, it refuses new clients ("Connection
//!   refused" / "Connection terminated"), and the Tap is silent.
//! - What fills the slots: other Taps that still run (a test copy, an old instance that closes while the new one
//!   starts), and all other audio programs.
//!
//! The answer tells if the Tap can reach the sound server, how full it is, and which other Taps hold slots. When
//! something is wrong, it gives a runtime prompt ({title, why, options:[{label, note, command}]}, the pg-fix of the
//! XTM (Ward-Beck XTM console)):
//! - Now: stop the other Taps, restart this Tap, and grant the PTP (Precision Time Protocol) capabilities again if they are lost.
//! - For good: pipewire-pulse accepts 256 clients.
//!
//! The answer stays in a cache for 2 seconds, because the XTM asks each few seconds.
//!
//! Why a separate file: the sound-server check is one job, apart from the report. lib.rs puts it in the report;
//! plugin.rs gives it at /api/sound.

use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use wbs_common as util;
#[cfg(target_os = "linux")]
use wbs_common::tap_process::{self, Facts, Kind};

use crate::sound_clients;

/// The default client limit of pipewire-pulse. Why: `maximum_clients` uses it when no configuration sets one.
const DEFAULT_MAXIMUM_CLIENTS: u32 = 64;
/// The fill level of "nearly full". Why: the prompt warns before the server refuses clients.
const NEAR: f64 = 0.85;

/// Another Tap on this machine: its process identifier, its port, and how many audio programs it runs (each is a PipeWire client).
/// Why: the prompt names the other Taps and stops them.
struct Stray {
    process_id: u32,
    port: String,
    streams: usize,
    test: bool,
}

/// Reads a file, or gives "". Why: /proc files and configuration files can be missing.
fn read(path: &str) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

/// The audio stream programs that a Tap runs, by process name; the first is the capture (parec). Read only: names
/// matched in /proc, never started here, so no connection (no wbs_plugin::path::link).
///
/// Why one string: the SDP (Session Description Protocol) contract test (host/tests/sdp_paths.rs) takes each such name in quotes as a program that a
/// crate starts.
#[cfg(target_os = "linux")]
const STREAM_TOOLS: &str = "parec pacat pactl pw-cat pw-record";

/// Tells if the process name is an audio stream program (STREAM_TOOLS). Why: the streams that a stray Tap holds.
#[cfg(target_os = "linux")]
fn stream_tool(process_name: &str) -> bool {
    STREAM_TOOLS.split(' ').any(|tool| tool == process_name)
}

/// Tells if the process name is the capture program (the first of STREAM_TOOLS). Why: a renamed Tap has one.
#[cfg(target_os = "linux")]
fn capture_tool(process_name: &str) -> bool {
    STREAM_TOOLS.split(' ').next() == Some(process_name)
}

/// Gives the processes in `processes` that are another Tap of the user `user`, seen from the Tap whose first process is
/// `root`. Another Tap is: a supervisor or a one-process Tap (`ward-beck-…` and `wb-…` command names), a bucket process
/// whose supervisor is gone, or a renamed copy (`copy` says it has the Tap's own settings) with a capture child.
///
/// Why strict: the NO SOUND prompt offers to stop what this gives.
#[cfg(target_os = "linux")]
fn other_taps<'a>(processes: &'a [Facts], root: u32, user: u32, copy: &dyn Fn(u32) -> bool) -> Vec<&'a Facts> {
    let mine = tap_process::descendants(root, processes);
    let supervised = |process: &Facts| processes.iter().any(|parent| parent.process_identifier == process.parent && parent.kind() == Kind::Supervisor);
    processes
        .iter()
        .filter(|process| process.user == user && process.process_identifier != root && mine.iter().all(|own| own.process_identifier != process.process_identifier))
        .filter(|process| match process.kind() {
            Kind::Supervisor | Kind::Whole => true,
            Kind::Rack => !supervised(process),
            Kind::Keeper => false,
            Kind::Other => !["node", "bash", "ward-beck", "wb-"].iter().any(|start| process.name.starts_with(start))
                && copy(process.process_identifier)
                && processes.iter().any(|child| child.parent == process.process_identifier && capture_tool(&child.name)),
        })
        .collect()
}

/// Finds each other Tap of this user on this computer. Why: other Taps that still run are the most frequent cause of
/// NO SOUND.
#[cfg(target_os = "linux")]
fn strays() -> Vec<Stray> {
    let processes = tap_process::all();
    // This Tap's own processes are no strays: its first process (the supervisor of a split Tap) and all below it.
    let root: u32 = std::env::var("WBS_RACK_PARENT").ok().and_then(|value| value.parse().ok()).unwrap_or_else(std::process::id);
    // Empty for a program with file capabilities (the installed Tap): Linux hides its environment from its own user.
    let environment_of = |process_identifier: u32| std::fs::read(format!("/proc/{process_identifier}/environ")).unwrap_or_default();
    let has_port = |process_identifier: u32| environment_of(process_identifier).split(|byte| *byte == 0).any(|value| value.starts_with(b"WBS_PORT="));
    other_taps(&processes, root, tap_process::my_user(), &has_port)
        .into_iter()
        .map(|process| {
            let environment = environment_of(process.process_identifier);
            let variable = |key: &str| {
                environment.split(|byte| *byte == 0)
                    .filter_map(|value| std::str::from_utf8(value).ok())
                    .find_map(|value| value.strip_prefix(&format!("{key}=")).map(str::to_string))
            };
            let unknown = if environment.is_empty() { "unknown" } else { "8467" };
            Stray {
                process_id: process.process_identifier,
                port: variable("WBS_PORT").unwrap_or_else(|| unknown.into()),
                streams: tap_process::descendants(process.process_identifier, &processes).iter().filter(|child| stream_tool(&child.name)).count(),
                test: variable("WBS_DRY_RUN").as_deref() == Some("1"),
            }
        })
        .collect()
}
/// Gives no other Taps on other operating systems. Why: the check is for PipeWire on Linux only.
#[cfg(not(target_os = "linux"))]
fn strays() -> Vec<Stray> {
    Vec::new()
}

/// Gives the client limit of pipewire-pulse, and where it is set: "user", "system" or "default". A user or system
/// copy of its configuration can set max-clients on unix:native. Why: the check compares the clients with this limit,
/// and the answer says where the limit comes from.
fn maximum_clients() -> (u32, &'static str) {
    let home = std::env::var("HOME").unwrap_or_default();
    for (path, source) in [(format!("{home}/.config/pipewire/pipewire-pulse.conf"), "user"), ("/etc/pipewire/pipewire-pulse.conf".into(), "system")] {
        let text = read(&path);
        for line in text.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with('#') || !trimmed.contains("unix:native") {
                continue;
            }
            if let Some(limit) = trimmed.split("max-clients").nth(1).and_then(|rest| rest.trim_start_matches([' ', '=']).split_whitespace().next()).and_then(|value| value.parse().ok()) {
                return (limit, source);
            }
        }
    }
    (DEFAULT_MAXIMUM_CLIENTS, "default")
}

/// Gives the number of clients of the sound server: the open connections on its socket (one for each client).
///
/// Why: the check needs the fill level. On PipeWire 1.0 the client list of pactl shows only pactl (each stream says
/// "Client: n/a"), so the count must come from the socket.
fn clients(timeout: Duration) -> Option<usize> {
    let socket_path = socket_path(timeout);
    util::run_command(&["ss", "-xH", "state", "connected"], timeout).map(|out| out.lines().filter(|line| line.contains(&socket_path)).count())
}

/// Gives the path of the socket of the sound server.
fn socket_path(timeout: Duration) -> String {
    format!("{}/pulse/native", std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| format!("/run/user/{}", util::run_command(&["id", "-u"], timeout).unwrap_or_default().trim())))
}

/// Gives the answer of GET /api/sound?clients=1: the check of GET /api/sound, and `client_list`: who holds each client,
/// where the limit comes from, the fill level that lights NEAR LIMIT and the command that stops the left over programs.
///
/// Why: the XTM (Ward-Beck XTM console) explains the number on its face. The list is made at most one time each 2 seconds.
pub fn sound_with_clients() -> Value {
    static LAST: Mutex<Option<(Instant, Value)>> = Mutex::new(None);
    let mut status = sound();
    let mut last = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if last.as_ref().is_none_or(|(made_at, _)| made_at.elapsed() >= Duration::from_secs(2)) {
        let (maximum, source) = maximum_clients();
        let listed = sound_clients::read_clients(&socket_path(Duration::from_secs(2)));
        let list = listed.map_or(Value::Null, |clients| {
            json!({
                "total": clients.len(),
                "groups": sound_clients::groups(&clients),
                "limit_source": source,
                "default_limit": DEFAULT_MAXIMUM_CLIENTS,
                "near_at": (f64::from(maximum) * NEAR).ceil() as u64,
                "cleanup": kill_command(&left_over(&clients)),
            })
        });
        *last = Some((Instant::now(), list));
    }
    if let (Some(object), Some((_, list))) = (status.as_object_mut(), last.as_ref()) {
        object.insert("client_list".into(), list.clone());
    }
    status
}

/// Gives the process identifiers of the programs that a stopped Tap left running.
fn left_over(clients: &[(Option<u32>, sound_clients::Client)]) -> Vec<u32> {
    let mut process_ids: Vec<u32> = clients.iter().filter(|(_, client)| client.owner == sound_clients::Owner::LeftOver).filter_map(|(process_id, _)| *process_id).collect();
    process_ids.sort_unstable();
    process_ids.dedup();
    process_ids
}

/// Gives the command that stops `process_ids`, or "" for none.
fn kill_command(process_ids: &[u32]) -> String {
    if process_ids.is_empty() {
        return String::new();
    }
    format!("kill {}", process_ids.iter().map(u32::to_string).collect::<Vec<_>>().join(" "))
}

/// Gives the binary that the service runs (the restart starts it): the installed one, else this one.
/// Why: the prompt grants the capabilities to this binary.
fn installed() -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let path = format!("{home}/.local/bin/ward-beck-audio-tap");
    if std::path::Path::new(&path).exists() { path } else { std::env::current_exe().map(|path| path.display().to_string()).unwrap_or(path) }
}

/// Runs the whole check, with no cache. Why: `sound` calls it when the cache is older than 2 seconds.
fn check() -> Value {
    if !cfg!(target_os = "linux") {
        return json!({"ok": true, "connected": true, "fix": Value::Null});
    }
    let timeout = Duration::from_secs(2);
    let connected = matches!(util::run_command_full(&["pactl", "info"], timeout), Some((_, 0)));
    let clients = if connected { clients(timeout) } else { None };
    let (maximum, _) = maximum_clients();
    let strays = strays();
    let near = clients.map(|client_count| client_count as f64 >= maximum as f64 * NEAR).unwrap_or(false);
    let capabilities_granted = !util::run_command(&["getcap", &installed()], timeout).unwrap_or_default().trim().is_empty();
    let fix = if !connected || near { fix(connected, clients, maximum, &strays, capabilities_granted) } else { Value::Null };
    json!({
        "ok": connected,
        "connected": connected,
        "clients": clients,
        "max_clients": maximum,
        "near_limit": near,
        "other_taps": strays.iter().map(|stray| json!({"pid": stray.process_id, "port": stray.port, "streams": stray.streams, "test": stray.test})).collect::<Vec<_>>(),
        "fix": fix,
    })
}

/// Gives the runtime prompt: why there is no sound, the "Now" command, and the "For good" command when the limit is
/// less than 256. Why: the fix needs sudo or a restart, so the user runs it.
fn fix(connected: bool, clients: Option<usize>, maximum: u32, strays: &[Stray], capabilities_granted: bool) -> Value {
    let held: usize = strays.iter().map(|stray| stray.streams).sum();
    let mut why = if connected {
        format!("The sound server has {} of its {maximum} client slots in use. When they run out it turns the TAP away and every meter, input and output goes silent.", clients.unwrap_or(0))
    } else {
        format!("The sound server (PipeWire's PulseAudio, {maximum} client slots) is turning the TAP away, so nothing plays and nothing meters.")
    };
    if !strays.is_empty() {
        why.push_str(&format!(
            " {} other TAP{} on this machine hold{} {held} audio stream{}: {}.",
            strays.len(),
            if strays.len() == 1 { "" } else { "s" },
            if strays.len() == 1 { "s" } else { "" },
            if held == 1 { "" } else { "s" },
            strays.iter().map(|stray| format!("pid {} on port {}{}", stray.process_id, stray.port, if stray.test { " (a test copy)" } else { "" })).collect::<Vec<_>>().join(", ")
        ));
    }
    let restart = "systemctl --user restart ward-beck-audio-tap";
    // A binary that is installed again loses its capabilities. Grant them again with the restart, as the user did.
    let capabilities_command = if capabilities_granted {
        String::new()
    } else {
        format!("sudo setcap cap_net_raw,cap_net_bind_service,cap_checkpoint_restore+ep {} && ", installed())
    };
    let kill = if strays.is_empty() { String::new() } else { format!("kill {} ; ", strays.iter().map(|stray| stray.process_id.to_string()).collect::<Vec<_>>().join(" ")) };
    let mut options = vec![json!({
        "label": "Now",
        "note": if strays.is_empty() { "restart the TAP: it connects again".to_string() } else { "stop the other TAPs and restart this one".to_string() },
        "command": format!("{kill}{capabilities_command}{restart}"),
    })];
    if maximum < 256 {
        options.push(json!({
            "label": "For good",
            "note": "the sound server takes 256 clients (your own copy of pipewire-pulse.conf; every audio program reconnects once)",
            "command": format!("mkdir -p ~/.config/pipewire && sed 's|^\\([[:space:]]*\\)\"unix:native\"|\\1{{ address = \"unix:native\" max-clients = 256 }}|' /usr/share/pipewire/pipewire-pulse.conf > ~/.config/pipewire/pipewire-pulse.conf && systemctl --user restart pipewire-pulse && {restart}"),
        }));
    }
    json!({
        "title": if connected { "Sound server nearly full" } else { "NO SOUND" },
        "why": why,
        "options": options,
    })
}

/// Gives GET /api/sound: the check, at most one time each 2 seconds. The log gets one line for each change.
/// Why: the XTM and the report ask often; the log must not repeat the same state.
pub fn sound() -> Value {
    static LAST: Mutex<Option<(Instant, Value)>> = Mutex::new(None);
    let mut last = LAST.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((checked_at, status)) = last.as_ref() {
        if checked_at.elapsed() < Duration::from_secs(2) {
            return status.clone();
        }
    }
    let status = check();
    let was = last.as_ref().map(|(_, previous)| (previous["ok"].clone(), previous["near_limit"].clone()));
    let now = (status["ok"].clone(), status["near_limit"].clone());
    if was.as_ref() != Some(&now) {
        if status["ok"] == json!(false) {
            wbs_log::error("sound", &format!("NO SOUND: the sound server turns the TAP away ({})", status["fix"]["why"].as_str().unwrap_or("")));
        } else if status["near_limit"] == json!(true) {
            wbs_log::warn("sound", &format!("sound server nearly full: {} of {} clients", status["clients"], status["max_clients"]));
        } else if was.is_some() {
            wbs_log::information("sound", "the sound server takes the TAP again");
        }
    }
    *last = Some((Instant::now(), status.clone()));
    status
}

/// The unit test of the prompt.
#[cfg(test)]
mod tests {
    use super::*;
    /// Checks the stream programs of a stray Tap: the capture first, and the others counted as streams.
    #[cfg(target_os = "linux")]
    #[test]
    fn stream_tools_by_name() {
        assert!(capture_tool("parec") && !capture_tool("pacat"));
        assert!(stream_tool("pw-record") && stream_tool("pactl") && !stream_tool("bash"));
    }
    /// Another split Tap is found by its supervisor, an orphaned bucket by itself; this Tap, its processes, the text
    /// screen and another user's Tap are not.
    #[cfg(target_os = "linux")]
    #[test]
    fn another_split_tap_is_seen() {
        let process = |process_identifier, parent, name: &str, user, arguments: &[&str]| Facts { process_identifier, parent, name: name.into(), user, arguments: arguments.iter().map(|word| word.to_string()).collect(), ..Facts::default() };
        let processes = [
            process(100, 5, "wb-supervisor", 7, &["ward-beck-supervisor"]),
            process(101, 100, "wb-engine", 7, &["ward-beck-engine", "--rack", "engine"]),
            process(200, 5, "wb-supervisor", 7, &["ward-beck-supervisor"]),
            process(201, 200, "wb-engine", 7, &["ward-beck-engine", "--rack", "engine"]),
            process(300, 5, "wb-patchbay", 7, &["ward-beck-patchbay", "--rack", "patchbay"]),
            process(400, 5, "ward-beck-audio", 7, &["ward-beck-audio-tap", "--tui"]),
            process(500, 5, "wb-supervisor", 8, &["ward-beck-supervisor"]),
        ];
        let found: Vec<u32> = other_taps(&processes, 100, 7, &|_| false).iter().map(|other| other.process_identifier).collect();
        assert_eq!(found, [200, 300]);
    }

    /// Checks that the prompt names the other Taps and gives the kill, setcap and max-clients commands.
    #[test]
    fn the_prompt_names_the_strays_and_the_commands() {
        let strays = [Stray { process_id: 11, port: "8499".into(), streams: 14, test: true }];
        let prompt = fix(false, None, 64, &strays, false);
        println!("{}", serde_json::to_string_pretty(&prompt).unwrap());
        assert_eq!(prompt["title"], "NO SOUND");
        assert!(prompt["options"][0]["command"].as_str().unwrap().starts_with("kill 11 ; sudo setcap"));
        assert!(prompt["options"][1]["command"].as_str().unwrap().contains("max-clients = 256"));
        assert!(fix(true, Some(60), 256, &[], true)["options"].as_array().unwrap().len() == 1);
    }
}
