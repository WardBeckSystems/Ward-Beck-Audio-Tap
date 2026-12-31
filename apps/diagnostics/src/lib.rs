// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What a tester sends back: GET /api/diagnostics (JSON (JavaScript Object Notation)) and GET /api/diagnostics/bundle (one text file: the report,
//! each recent problem and the end of the log).
//!
//! User request: a report from a machine that nobody here can see. Thus the report gives all that the Tap can find out
//! by itself.
//!
//! Files:
//! - lib.rs: the report, the bundle and the start banner (this file).
//! - support.rs: the support zip (GET /api/support.zip); redact.rs takes the passwords and keys out of it.
//! - sound.rs: the NO SOUND check (GET /api/sound).
//! - sound_clients.rs: who holds each client of the sound server (GET /api/sound?clients=1).
//! - plugin.rs: the host plugin and the routes.

// The host plugin: the routes, the services and the start (plugin.rs).
pub mod plugin;
pub use plugin::plug;
/// What is secret in the support zip, and in the console file (apps/setup).
use wbs_redact as redact;
/// The support zip (GET /api/support.zip).
mod support;
/// NO SOUND: can the Tap reach the sound server (GET /api/sound).
pub mod sound;
/// Who holds the clients of the sound server (GET /api/sound?clients=1).
mod sound_clients;

use serde_json::{json, Value};
use std::time::Instant;

use wbs_common as util;
use wbs_plugin::services;

/// Gives the start time of the Tap. Why: the report gives the uptime.
fn started() -> &'static Instant {
    static START_TIME: std::sync::OnceLock<Instant> = std::sync::OnceLock::new();
    START_TIME.get_or_init(Instant::now)
}

/// Sets the start time. Call it one time when the Tap starts. Why: the uptime counts from the start.
pub fn mark_start() {
    let _ = started();
}

/// The macOS back end: the Core Audio process tap of wbs_sys::process_tap. It is written and builds, but no Mac has
/// played sound through it yet (XTM (Ward-Beck XTM console) issue 7; the test is in Ward-Beck-Audio-Tap issue 31), and the label says so.
const MACOS_BACKEND: &str = "Core Audio process tap (driverless, macOS 14.2+; not yet tested on a Mac)";

/// Gives the audio back end that this build uses on this operating system. Why: the report and the banner name it.
pub fn audio_backend() -> &'static str {
    if cfg!(target_os = "linux") {
        "PipeWire / PulseAudio (pactl, parec, pacat)"
    } else if cfg!(windows) {
        "WASAPI loopback (driverless)"
    } else if cfg!(target_os = "macos") {
        // Name only what the code does. Drop "not yet tested" when a Mac passes the kit test (Tap issue 31).
        MACOS_BACKEND
    } else {
        "none"
    }
}

/// The audio tools that the Tap needs on Linux, space-separated (looked up on PATH only, not connections).
/// Why: `tools` lists them and the start log names a missing one as an error.
const REQUIRED_AUDIO_TOOLS: &str = "pactl parec pacat";

/// Gives the programs that the Tap calls on this operating system, and if each is on PATH.
/// Why: a missing program is a frequent cause of a fault on a tester's machine.
pub fn tools() -> Value {
    // Linux: the names as one string (REQUIRED_AUDIO_TOOLS first). Why: these are only looked up on PATH, never
    // started here; the SDP (Session Description Protocol) contract test takes each such name in quotes as a program that a crate starts.
    let linux = format!("{REQUIRED_AUDIO_TOOLS} pw-cli pw-dump pw-top ip timedatectl chronyc docker setcap getcap");
    let names: Vec<&str> = if cfg!(target_os = "linux") {
        linux.split(' ').collect()
    } else if cfg!(windows) {
        vec!["w32tm", "docker", "powershell"]
    } else {
        vec!["sntp", "systemsetup", "docker"]
    };
    Value::Object(names.iter().map(|name| (name.to_string(), json!(util::which(name)))).collect())
}

/// Gives the capabilities of the binary (`getcap`). Linux only; other operating systems give Null.
/// Why: the PTP (Precision Time Protocol) sniffer needs cap_net_raw; a new install loses it.
fn capabilities() -> Value {
    if !cfg!(target_os = "linux") {
        return Value::Null;
    }
    let executable = std::env::current_exe().map(|path| path.display().to_string()).unwrap_or_default();
    json!(util::run_command(&["getcap", &executable], std::time::Duration::from_secs(2)).unwrap_or_default().trim())
}

/// Gives GET /api/diagnostics: the Tap, the profile, the tools, the capabilities, the sound server, the clients, PTP,
/// SAP (Session Announcement Protocol), NTP (Network Time Protocol), the AES67 (Audio Engineering Society
/// standard 67) transmitters and the recent problems.
///
/// Why: a tester sends this report. The report also gives the time of each part in "timing_ms".
pub fn report() -> Value {
    // Time each part. When the report takes more than 1 second, the log names the slow parts (and "timing_ms" gives them).
    let mut timing = serde_json::Map::new();
    let mut timed = |name: &str, measure: &mut dyn FnMut() -> Value| -> Value {
        let part_start = std::time::Instant::now();
        let value = measure();
        timing.insert(name.into(), json!(part_start.elapsed().as_millis() as u64));
        value
    };
    let report_start = std::time::Instant::now();
    let aoip = timed("aoip", &mut || services::aoip().snapshot());
    let ptp = &aoip["ptp"];
    let host = std::env::var("HOSTNAME")
        .or_else(|_| std::env::var("COMPUTERNAME"))
        .unwrap_or_else(|_| util::run_command(&["hostname"], std::time::Duration::from_secs(2)).unwrap_or_default().trim().to_string());
    let mut report = json!({
        "tap": {
            "version": env!("CARGO_PKG_VERSION"),
            "os": std::env::consts::OS,
            "arch": std::env::consts::ARCH,
            "host": host,
            "uptime_s": started().elapsed().as_secs(),
            "port": util::port(),
            "exe": std::env::current_exe().map(|path| path.display().to_string()).unwrap_or_default(),
            "log_file": wbs_log::log_path().display().to_string(),
            "audio_backend": audio_backend(),
            "shm_base": util::shared_memory_base(),
            "features": services::aoip().features(),
            "site": util::site::json(),
            "tap_page": util::tap_page::source(),
        },
        "profile": util::profile::summary(),
        "tools": timed("tools", &mut tools),
        "capabilities": timed("capabilities", &mut capabilities),
        "sound": timed("sound", &mut sound::sound),
        "clients": wbs_log::clients_json(),
        "ptp": {
            "mode": ptp["mode"], "listening": ptp["listening"], "error": ptp["error"],
            "clocks": ptp["clocks"].as_array().map(|list| list.len()).unwrap_or(0),
            "grandmasters": ptp["grandmasters"],
            "leader": timed("ptp_leader", &mut || json!(services::aoip().ptp_leader().map(|(grandmaster, domain)| json!({"identity": grandmaster, "domain": domain})))),
        },
        "sap": {"listening": aoip["sap"]["listening"], "error": aoip["sap"]["error"], "sessions": aoip["sap"]["sessions"].as_array().map(|list| list.len()).unwrap_or(0)},
        "ntp": timed("ntp", &mut || services::ntp().status()),
        "aes67": timed("aes67", &mut || services::aes67().status())["transmitters"].as_array().map(|transmitters| transmitters.iter().map(|transmitter| json!({"flow": transmitter["flow_id"], "running": transmitter["running"], "error": transmitter["error"], "packets": transmitter["packets"]})).collect::<Vec<_>>()),
        "recent_problems": wbs_log::recent_problems(50),
    });
    if report_start.elapsed() > std::time::Duration::from_secs(1) {
        let parts: Vec<String> = timing.iter().filter(|(_, milliseconds)| milliseconds.as_u64().unwrap_or(0) >= 100).map(|(part_name, milliseconds)| format!("{part_name} {milliseconds} ms")).collect();
        wbs_log::warn("diagnostics", &format!("the report took {} ms: {}", report_start.elapsed().as_millis(), parts.join(", ")));
    }
    if let Some(object) = report.as_object_mut() {
        object.insert("timing_ms".into(), Value::Object(timing));
    }
    report
}

/// Gives one text file for a bug report: the report, then the last 1500 log lines.
/// Why: a tester attaches one file to the report.
pub fn bundle() -> String {
    let (_, lines) = wbs_log::tail_since(0, 1500);
    format!(
        "Ward-Beck Audio Tap diagnostic bundle\nmade {}\n\n== report ==\n{}\n\n== log (last {} lines; full file: {}) ==\n{}\n",
        wbs_log::timestamp(),
        serde_json::to_string_pretty(&report()).unwrap_or_default(),
        lines.len(),
        wbs_log::log_path().display(),
        lines.join("\n")
    )
}

/// Writes the first lines of each log: what runs where, and what is missing.
/// Why: a log from a tester then starts with the version, the operating system, the port and the missing tools.
pub fn startup_banner() {
    mark_start();
    let log = |line: &str| wbs_log::information("start", line);
    log(&format!(
        "Ward-Beck Audio Tap {} on {} {} · port {} · audio: {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH,
        util::port(),
        audio_backend()
    ));
    log(&format!("log file: {}", wbs_log::log_path().display()));
    log(&format!("MXL shared memory: {}", util::shared_memory_base()));
    if let Value::Object(found_tools) = tools() {
        let missing: Vec<&String> = found_tools.iter().filter(|(_, found)| *found == &json!(false)).map(|(tool_name, _)| tool_name).collect();
        let found: Vec<&String> = found_tools.iter().filter(|(_, found)| *found == &json!(true)).map(|(tool_name, _)| tool_name).collect();
        log(&format!("tools found: {}", if found.is_empty() { "none".into() } else { found.iter().map(|tool_name| tool_name.as_str()).collect::<Vec<_>>().join(" ") }));
        // The audio tools are necessary. The Tap uses the other tools when they are there (chrony, docker, ...).
        let (need, optional): (Vec<&&String>, Vec<&&String>) = missing.iter().partition(|line| REQUIRED_AUDIO_TOOLS.split(' ').any(|required| required == line.as_str()));
        if !need.is_empty() {
            wbs_log::error("start", &format!("required tools missing: {} (no audio buses, meters or MXL input without them)", need.iter().map(|tool_name| tool_name.as_str()).collect::<Vec<_>>().join(" ")));
        }
        if !optional.is_empty() {
            log(&format!("optional tools not installed: {}", optional.iter().map(|tool_name| tool_name.as_str()).collect::<Vec<_>>().join(" ")));
        }
    }
    if let Value::String(capability_text) = capabilities() {
        if capability_text.is_empty() {
            wbs_log::warn("start", "no PTP capabilities on this binary (the Timing tab shows the setcap command)");
        } else {
            log(&format!("capabilities: {capability_text}"));
        }
    }
}

/// The unit test of the audio back-end label.
#[cfg(test)]
mod tests {
    use super::*;
    /// Checks that the macOS label names the process tap and says that it is not yet tested (XTM issue 7).
    /// Why: /api/diagnostics on a Mac must not claim more than the Tap has proven.
    #[test]
    fn macos_label_says_untested() {
        assert!(MACOS_BACKEND.starts_with("Core Audio process tap"));
        assert!(MACOS_BACKEND.contains("not yet tested"));
        if cfg!(target_os = "macos") {
            assert_eq!(audio_backend(), MACOS_BACKEND);
        }
        if cfg!(target_os = "linux") {
            assert!(audio_backend().contains("parec,"));
        }
    }

    /// Checks that the tool list still names the required audio tools, one by one (they are one string now).
    #[test]
    fn tools_list_the_required_audio_tools() {
        if cfg!(target_os = "linux") {
            let tool_list = tools();
            for tool_name in REQUIRED_AUDIO_TOOLS.split(' ') {
                assert!(tool_list.get(tool_name).is_some(), "{tool_name} is listed");
            }
        }
    }
}
