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
//! XTM):
//! - Now: stop the other Taps, restart this Tap, and grant the PTP capabilities again if they are lost.
//! - For good: pipewire-pulse accepts 256 clients.
//!
//! The answer stays in a cache for 2 s, because the XTM asks each few seconds.
//!
//! Why a separate file: the sound-server check is one job, apart from the report. lib.rs puts it in the report;
//! plugin.rs gives it at /api/sound.

use serde_json::{json, Value};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use wbs_common as util;

/// The default client limit of pipewire-pulse. Why: `max_clients` uses it when no configuration sets one.
const DEFAULT_MAX: u32 = 64;
/// The fill level of "nearly full". Why: the prompt warns before the server refuses clients.
const NEAR: f64 = 0.85;

/// Another Tap on this machine: its PID, its port, and how many audio programs it runs (each is a PipeWire client).
/// Why: the prompt names the other Taps and stops them.
struct Stray {
    pid: u32,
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
/// Why one string: the SDP contract test (host/tests/sdp_paths.rs) takes each such name in quotes as a program that a
/// crate starts.
#[cfg(target_os = "linux")]
const STREAM_TOOLS: &str = "parec pacat pactl pw-cat pw-record";

/// Tells if process name `c` is an audio stream program (STREAM_TOOLS). Why: the streams that a stray Tap holds.
#[cfg(target_os = "linux")]
fn stream_tool(c: &str) -> bool {
    STREAM_TOOLS.split(' ').any(|t| t == c)
}

/// Tells if process name `c` is the capture program (the first of STREAM_TOOLS). Why: a renamed Tap has one.
#[cfg(target_os = "linux")]
fn capture_tool(c: &str) -> bool {
    STREAM_TOOLS.split(' ').next() == Some(c)
}

/// Finds each other `ward-beck-audio-tap` process (the kernel cuts comm to 15 characters; a rack is `tap-<rack>`).
/// Why: other Taps that still run are the most frequent cause of NO SOUND.
#[cfg(target_os = "linux")]
fn strays() -> Vec<Stray> {
    let me = std::process::id();
    let mut parents: Vec<(u32, u32, String)> = Vec::new(); // (pid, ppid, comm) of each process.
    let Ok(dir) = std::fs::read_dir("/proc") else { return Vec::new() };
    for e in dir.flatten() {
        let Ok(pid) = e.file_name().to_string_lossy().parse::<u32>() else { continue };
        let stat = read(&format!("/proc/{pid}/stat"));
        // The format is "pid (comm) state ppid …". comm can have spaces, so split after the last ')'.
        let Some(close) = stat.rfind(')') else { continue };
        let comm = stat[stat.find('(').map(|i| i + 1).unwrap_or(0)..close].to_string();
        let ppid = stat[close + 1..].split_whitespace().nth(1).and_then(|v| v.parse().ok()).unwrap_or(0);
        parents.push((pid, ppid, comm));
    }
    // This Tap's own processes are no strays: its supervisor and the other racks (racks mode, WBS_RACK_PARENT).
    let sup: Option<u32> = std::env::var("WBS_RACK_PARENT").ok().and_then(|v| v.parse().ok());
    let family = |pid: u32, ppid: u32| ppid == me || sup.is_some_and(|s| pid == s || ppid == s);
    // A Tap by its name (ward-beck-audio, or tap-<rack> for a rack), or a copy with another name that has the Tap's own settings (WBS_PORT) and a parec child.
    let env_of = |pid: u32| std::fs::read(format!("/proc/{pid}/environ")).unwrap_or_default();
    let has_port = |env: &[u8]| env.split(|b| *b == 0).any(|v| v.starts_with(b"WBS_PORT="));
    parents
        .iter()
        .filter(|(pid, ppid, comm)| *pid != me && !family(*pid, *ppid) && (comm.starts_with("ward-beck-audio") || comm.starts_with("tap-") || (!comm.starts_with("node") && !comm.starts_with("bash") && has_port(&env_of(*pid)) && parents.iter().any(|(_, pp, c)| pp == pid && capture_tool(c)))))
        .map(|(pid, _, _)| {
            let env = env_of(*pid);
            let var = |k: &str| {
                env.split(|b| *b == 0)
                    .filter_map(|v| std::str::from_utf8(v).ok())
                    .find_map(|v| v.strip_prefix(&format!("{k}=")).map(str::to_string))
            };
            Stray {
                pid: *pid,
                port: var("WBS_PORT").unwrap_or_else(|| "8467".into()),
                streams: parents.iter().filter(|(_, pp, c)| pp == pid && stream_tool(c)).count(),
                test: var("WBS_DRY_RUN").as_deref() == Some("1"),
            }
        })
        .collect()
}
/// Gives no other Taps on other OSes. Why: the check is for PipeWire on Linux only.
#[cfg(not(target_os = "linux"))]
fn strays() -> Vec<Stray> {
    Vec::new()
}

/// Gives the client limit of pipewire-pulse. A user or system copy of its configuration can set max-clients on
/// unix:native. Why: the check compares the clients with this limit.
fn max_clients() -> u32 {
    let home = std::env::var("HOME").unwrap_or_default();
    for p in [format!("{home}/.config/pipewire/pipewire-pulse.conf"), "/etc/pipewire/pipewire-pulse.conf".into()] {
        let text = read(&p);
        for line in text.lines() {
            let l = line.trim();
            if l.starts_with('#') || !l.contains("unix:native") {
                continue;
            }
            if let Some(n) = l.split("max-clients").nth(1).and_then(|r| r.trim_start_matches([' ', '=']).split_whitespace().next()).and_then(|v| v.parse().ok()) {
                return n;
            }
        }
    }
    DEFAULT_MAX
}

/// Gives the number of clients of the sound server: the open connections on its socket (one for each client).
///
/// Why: the check needs the fill level. On PipeWire 1.0 the client list of pactl shows only pactl (each stream says
/// "Client: n/a"), so the count must come from the socket.
fn clients(t: Duration) -> Option<usize> {
    let sock = format!("{}/pulse/native", std::env::var("XDG_RUNTIME_DIR").unwrap_or_else(|_| format!("/run/user/{}", util::run_cmd(&["id", "-u"], t).unwrap_or_default().trim())));
    util::run_cmd(&["ss", "-xH", "state", "connected"], t).map(|out| out.lines().filter(|l| l.contains(&sock)).count())
}

/// Gives the binary that the service runs (the restart starts it): the installed one, else this one.
/// Why: the prompt grants the capabilities to this binary.
fn installed() -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let p = format!("{home}/.local/bin/ward-beck-audio-tap");
    if std::path::Path::new(&p).exists() { p } else { std::env::current_exe().map(|p| p.display().to_string()).unwrap_or(p) }
}

/// Runs the whole check, with no cache. Why: `sound` calls it when the cache is older than 2 s.
fn check() -> Value {
    if !cfg!(target_os = "linux") {
        return json!({"ok": true, "connected": true, "fix": Value::Null});
    }
    let t = Duration::from_secs(2);
    let connected = matches!(util::run_cmd_full(&["pactl", "info"], t), Some((_, 0)));
    let clients = if connected { clients(t) } else { None };
    let max = max_clients();
    let strays = strays();
    let near = clients.map(|c| c as f64 >= max as f64 * NEAR).unwrap_or(false);
    let caps = !util::run_cmd(&["getcap", &installed()], t).unwrap_or_default().trim().is_empty();
    let fix = if !connected || near { fix(connected, clients, max, &strays, caps) } else { Value::Null };
    json!({
        "ok": connected,
        "connected": connected,
        "clients": clients,
        "max_clients": max,
        "near_limit": near,
        "other_taps": strays.iter().map(|s| json!({"pid": s.pid, "port": s.port, "streams": s.streams, "test": s.test})).collect::<Vec<_>>(),
        "fix": fix,
    })
}

/// Gives the runtime prompt: why there is no sound, the "Now" command, and the "For good" command when the limit is
/// less than 256. Why: the fix needs sudo or a restart, so the user runs it.
fn fix(connected: bool, clients: Option<usize>, max: u32, strays: &[Stray], caps: bool) -> Value {
    let held: usize = strays.iter().map(|s| s.streams).sum();
    let mut why = if connected {
        format!("The sound server has {} of its {max} client slots in use. When they run out it turns the TAP away and every meter, input and output goes silent.", clients.unwrap_or(0))
    } else {
        format!("The sound server (PipeWire's PulseAudio, {max} client slots) is turning the TAP away, so nothing plays and nothing meters.")
    };
    if !strays.is_empty() {
        why.push_str(&format!(
            " {} other TAP{} on this machine hold{} {held} audio stream{}: {}.",
            strays.len(),
            if strays.len() == 1 { "" } else { "s" },
            if strays.len() == 1 { "s" } else { "" },
            if held == 1 { "" } else { "s" },
            strays.iter().map(|s| format!("pid {} on port {}{}", s.pid, s.port, if s.test { " (a test copy)" } else { "" })).collect::<Vec<_>>().join(", ")
        ));
    }
    let restart = "systemctl --user restart ward-beck-audio-tap";
    // A binary that is installed again loses its capabilities. Grant them again with the restart, as the user did.
    let caps_cmd = if caps {
        String::new()
    } else {
        format!("sudo setcap cap_net_raw,cap_net_bind_service,cap_checkpoint_restore+ep {} && ", installed())
    };
    let kill = if strays.is_empty() { String::new() } else { format!("kill {} ; ", strays.iter().map(|s| s.pid.to_string()).collect::<Vec<_>>().join(" ")) };
    let mut options = vec![json!({
        "label": "Now",
        "note": if strays.is_empty() { "restart the TAP: it connects again".to_string() } else { "stop the other TAPs and restart this one".to_string() },
        "command": format!("{kill}{caps_cmd}{restart}"),
    })];
    if max < 256 {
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

/// Gives GET /api/sound: the check, max. one time each 2 s. The log gets one line for each change.
/// Why: the XTM and the report ask often; the log must not repeat the same state.
pub fn sound() -> Value {
    static LAST: Mutex<Option<(Instant, Value)>> = Mutex::new(None);
    let mut g = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((t, v)) = g.as_ref() {
        if t.elapsed() < Duration::from_secs(2) {
            return v.clone();
        }
    }
    let v = check();
    let was = g.as_ref().map(|(_, p)| (p["ok"].clone(), p["near_limit"].clone()));
    let now = (v["ok"].clone(), v["near_limit"].clone());
    if was.as_ref() != Some(&now) {
        if v["ok"] == json!(false) {
            wbs_log::error("sound", &format!("NO SOUND: the sound server turns the TAP away ({})", v["fix"]["why"].as_str().unwrap_or("")));
        } else if v["near_limit"] == json!(true) {
            wbs_log::warn("sound", &format!("sound server nearly full: {} of {} clients", v["clients"], v["max_clients"]));
        } else if was.is_some() {
            wbs_log::info("sound", "the sound server takes the TAP again");
        }
    }
    *g = Some((Instant::now(), v.clone()));
    v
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
    /// Checks that the prompt names the other Taps and gives the kill, setcap and max-clients commands.
    #[test]
    fn the_prompt_names_the_strays_and_the_commands() {
        let s = [Stray { pid: 11, port: "8499".into(), streams: 14, test: true }];
        let f = fix(false, None, 64, &s, false);
        println!("{}", serde_json::to_string_pretty(&f).unwrap());
        assert_eq!(f["title"], "NO SOUND");
        assert!(f["options"][0]["command"].as_str().unwrap().starts_with("kill 11 ; sudo setcap"));
        assert!(f["options"][1]["command"].as_str().unwrap().contains("max-clients = 256"));
        assert!(fix(true, Some(60), 256, &[], true)["options"].as_array().unwrap().len() == 1);
    }
}
