// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The NTP (Network Time Protocol) status and configuration for the Timing tab (GET /api/ntp).
//!
//! The crate reads the daemon that controls the system clock: chrony (`chronyc -c tracking`) or systemd-timesyncd
//! (`timedatectl`). It only reads. Nothing in this crate changes the clock.
//!
//! User request: the Timing tab shows the NTP state, a log of the answers (the receipts), a cold standby for each
//! server, and the NRC (National Research Council Canada time service) as the primary.
//!
//! Files:
//! - lib.rs: `status()` and `report()` (this file).
//! - nrc.rs: the NRC servers and their detection.
//! - fix.rs: the runtime prompts (sudo commands).
//! - parse.rs: the parsers for command and configuration text.
//! - receipts.rs: the log of NTP answers.
//! - standby.rs: the SNTP (Simple Network Time Protocol) probes (cold standby).
//! - source.rs: which clock the computer follows, and the one alarm when it falls (GET /api/clock-source).
//! - clock_source.rs: the evidence for source.rs, its thread and its file.
//! - plugin.rs: the host plugin.

// The host plugin: the routes, the services and the start (plugin.rs).
pub mod plugin;
pub use plugin::plug;

mod fix;
mod nrc;
mod parse;
mod receipts;
mod standby;
pub mod clock_source;
pub mod source;

pub use fix::{nrc_fix, poll_fix, POLL_WANTED_SECONDS};
pub use nrc::{is_nrc, nrc_addresses, uses_nrc, NRC_SERVERS};
pub use parse::{active_lines, parse_chrony_sources, parse_chrony_tracking, parse_colon, parse_key_values, parse_timespan};
pub use receipts::{receipt_key, receipt_of, receipts_loop};
pub use standby::{parse_sntp, probe, probes_loop, server_names};

use serde_json::{json, Value};
use std::time::Duration;

use nrc::nrc_report;
use wbs_common::run_command;

/// The time limit for each command and each SNTP read. Why: a daemon that does not answer must not block a request.
pub(crate) const COMMAND_TIMEOUT: Duration = Duration::from_secs(2);

/// Gives the interface of the default route. This is the interface where timesyncd's link servers apply.
///
/// Why: the timesyncd "this session only" prompt sets the link servers on this interface.
fn default_interface() -> Option<String> {
    let out = run_command(&["ip", "route", "show", "default"], COMMAND_TIMEOUT)?;
    let mut words = out.split_whitespace();
    while let Some(word) = words.next() {
        if word == "dev" {
            return words.next().map(String::from);
        }
    }
    None
}

/// Gives each configuration file of the daemon with its active lines: the main file, then the drop-ins in name order.
///
/// Why: the Timing tab shows the settings that the daemon uses.
fn configuration_files(main: &str, drop_in_directories: &[&str]) -> Vec<Value> {
    let mut files = vec![main.to_string()];
    for directory in drop_in_directories {
        if let Ok(entries) = std::fs::read_dir(directory) {
            let mut paths: Vec<String> = entries
                .filter_map(|entry| entry.ok())
                .map(|entry| entry.path().display().to_string())
                .filter(|path| path.ends_with(".conf") || path.ends_with(".sources"))
                .collect();
            paths.sort();
            files.extend(paths);
        }
    }
    files
        .into_iter()
        .filter_map(|file| std::fs::read_to_string(&file).ok().map(|text| json!({"file": file, "lines": active_lines(&text)})))
        .collect()
}

/// Gives GET /api/ntp: the status, the receipts log (newest first) and the standby answer of each server.
///
/// Why: the Timing tab gets all NTP data with one request.
pub fn report() -> Value {
    let mut daemon_status = status();
    let receipts = receipts::RECEIPTS.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let probes = standby::PROBES.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).clone().unwrap_or_default();
    if let Some(object) = daemon_status.as_object_mut() {
        object.insert("receipts".into(), Value::Array(receipts.iter().rev().cloned().collect()));
        object.insert("probes".into(), Value::Object(probes));
    }
    daemon_status
}

/// Reads the NTP daemon now and gives its status: the daemon, the sync state, the server, the NRC state, a runtime
/// prompt (`fix`), the server lists and the configuration.
///
/// Why: `report()`, the receipts and standby loops, and the NTP service of the other plugins use it. chrony comes
/// first; when chrony does not answer, the function reads timesyncd.
pub fn status() -> Value {
    let show = parse_key_values(&run_command(&["timedatectl", "show"], COMMAND_TIMEOUT).unwrap_or_default());
    let enabled = show.get("NTP").and_then(Value::as_str) == Some("yes");
    let synced = show.get("NTPSynchronized").and_then(Value::as_str) == Some("yes");
    let timezone = show.get("Timezone").cloned().unwrap_or(Value::Null);

    if let Some(csv) = run_command(&["chronyc", "-c", "tracking"], COMMAND_TIMEOUT).filter(|text| text.contains(',')) {
        let tracking = parse_chrony_tracking(&csv);
        let sources = run_command(&["chronyc", "-c", "sources"], COMMAND_TIMEOUT)
            .unwrap_or_default()
            .lines()
            .filter_map(|line| line.split(',').nth(2).map(String::from))
            .collect::<Vec<_>>();
        let server = tracking.get("server").and_then(Value::as_str).unwrap_or("").to_string();
        let nrc_addresses = nrc_addresses();
        let nrc = is_nrc(&server, &nrc_addresses) || sources.iter().any(|source| is_nrc(source, &nrc_addresses));
        let primary = is_nrc(&server, &nrc_addresses);
        return json!({
            "nrc": nrc,
            "nrc_primary": primary,
            "nrc_servers": nrc_report(&server, &nrc_addresses),
            "fix": if primary { Value::Null } else { nrc_fix("chrony", None) },
            "daemon": "chrony",
            "enabled": enabled,
            "synchronized": synced,
            "timezone": timezone,
            "status": tracking,
            "servers": {"sources": sources},
            "config": configuration_files("/etc/chrony/chrony.conf", &["/etc/chrony/conf.d", "/etc/chrony/sources.d"]),
        });
    }

    let sync = parse_key_values(&run_command(&["timedatectl", "show-timesync", "--all"], COMMAND_TIMEOUT).unwrap_or_default());
    let timesync_status = parse_colon(&run_command(&["timedatectl", "timesync-status"], COMMAND_TIMEOUT).unwrap_or_default());
    // "34min 8s (min: 32s; max 34min 8s)" -> "34min 8s". The limits show one time only, under configuration.
    let pick = |key: &str| match timesync_status.get(key).and_then(Value::as_str) {
        Some(value) => json!(value.split(" (").next().unwrap_or(value)),
        None => Value::Null,
    };
    let list = |key: &str| {
        let servers = sync.get(key).and_then(Value::as_str).unwrap_or("");
        json!(servers.split_whitespace().collect::<Vec<_>>())
    };
    let server = sync.get("ServerName").and_then(Value::as_str).unwrap_or("").to_string();
    let nrc = uses_nrc(&server);
    let interface = default_interface();
    // The NRC prompt comes first. Then the poll prompt, so that the log gets a receipt each 45 s.
    let maximum_poll = sync.get("PollIntervalMaxUSec").and_then(Value::as_str).unwrap_or("").to_string();
    let slow = parse_timespan(&maximum_poll).map(|seconds| seconds > POLL_WANTED_SECONDS).unwrap_or(false);
    let fix = if !nrc { nrc_fix("systemd-timesyncd", interface.as_deref()) } else if slow { poll_fix(&maximum_poll) } else { Value::Null };
    let nrc_addresses = nrc_addresses();
    json!({
        "nrc": nrc,
        "nrc_primary": nrc,
        "nrc_servers": nrc_report(&server, &nrc_addresses),
        "fix": fix,
        "daemon": if sync.is_empty() { "unknown" } else { "systemd-timesyncd" },
        "enabled": enabled,
        "synchronized": synced,
        "timezone": timezone,
        "status": {
            "server": pick("server"),
            // The name that the clock asked for. The address above is the result of the lookup. The XTM (Ward-Beck XTM console) lights the
            // NTP-RX of this server.
            "server_name": if server.is_empty() { Value::Null } else { json!(server) },
            "stratum": pick("stratum"),
            "offset": pick("offset"),
            "delay": pick("delay"),
            "jitter": pick("jitter"),
            "poll_interval": pick("poll_interval"),
            "root_distance": pick("root_distance"),
            "leap": pick("leap"),
            "frequency": pick("frequency"),
            "packets": pick("packet_count"),
        },
        "servers": {
            "system": list("SystemNTPServers"),
            "fallback": list("FallbackNTPServers"),
            "link": list("LinkNTPServers"),
            "runtime": list("RuntimeNTPServers"),
        },
        "poll_min": sync.get("PollIntervalMinUSec").cloned().unwrap_or(Value::Null),
        "poll_max": sync.get("PollIntervalMaxUSec").cloned().unwrap_or(Value::Null),
        "root_distance_max": sync.get("RootDistanceMaxUSec").cloned().unwrap_or(Value::Null),
        "config": configuration_files("/etc/systemd/timesyncd.conf", &["/etc/systemd/timesyncd.conf.d"]),
    })
}

/// The unit tests of the parsers, the receipts and the NRC prompts.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::standby::NTP_EPOCH;

    /// Checks that the timesyncd status, the `Key=Value` lines and the active configuration lines parse.
    #[test]
    fn timesyncd_status_and_configuration_parse() {
        let timesync_status = parse_colon("       Server: 185.125.190.58 (ntp.ubuntu.com)\nPoll interval: 34min 8s (min: 32s; max 34min 8s)\n       Offset: +620us\n");
        assert_eq!(timesync_status["server"], "185.125.190.58 (ntp.ubuntu.com)");
        assert_eq!(timesync_status["poll_interval"], "34min 8s (min: 32s; max 34min 8s)");
        assert_eq!(timesync_status["offset"], "+620us");
        let key_values = parse_key_values("FallbackNTPServers=ntp.ubuntu.com\nSystemNTPServers=\n");
        assert_eq!(key_values["FallbackNTPServers"], "ntp.ubuntu.com");
        assert_eq!(active_lines("#  comment\n[Time]\n\n#NTP=\nNTP=10.0.0.1 pool.ntp.org\n"), vec!["[Time]", "NTP=10.0.0.1 pool.ntp.org"]);
    }

    /// Checks the NRC detection, the time spans and the commands of the poll and NRC prompts.
    #[test]
    fn nrc_is_offered_until_it_is_used() {
        assert!(uses_nrc("time.chu.nrc.ca") && uses_nrc("132.246.11.227 (time.nrc.ca)") && !uses_nrc("ntp.ubuntu.com"));
        assert_eq!(parse_timespan("34min 8s"), Some(2048.0));
        assert_eq!(parse_timespan("45s"), Some(45.0));
        assert_eq!(parse_timespan("500ms"), Some(0.5));
        assert_eq!(parse_timespan(""), None);
        let poll_prompt = poll_fix("34min 8s");
        assert!(poll_prompt["options"][0]["command"].as_str().unwrap().contains("PollIntervalMaxSec=45\\n"));
        let nrc_prompt = nrc_fix("systemd-timesyncd", Some("enp12s0"));
        assert_eq!(nrc_prompt["options"][0]["command"], "sudo timedatectl ntp-servers enp12s0 time.nrc.ca time.chu.nrc.ca");
        assert!(nrc_prompt["options"][1]["command"].as_str().unwrap().contains("NTP=time.nrc.ca time.chu.nrc.ca"));
        assert!(nrc_fix("chrony", None)["options"][0]["command"].as_str().unwrap().contains("chronyc add server time.nrc.ca iburst prefer"));
        assert!(nrc_fix("chrony", None)["options"][1]["command"].as_str().unwrap().contains("iburst prefer"));
        // chrony names its sources by address: the NRC's network, or an address of an NRC name.
        let addresses = vec![("time.nrc.ca".to_string(), vec!["10.0.0.9".to_string()])];
        assert!(is_nrc("132.246.11.237", &addresses) && is_nrc("10.0.0.9", &addresses) && !is_nrc("173.206.97.100", &addresses));
        assert_eq!(nrc_report("10.0.0.9", &addresses)[0]["primary"], true);
    }

    /// Checks that the receipt key changes with each answer, for timesyncd and for chrony.
    #[test]
    fn a_receipt_is_logged_per_answer() {
        let daemon_status = json!({"synchronized": true, "status": {"server": "132.246.11.229 (time.nrc.ca)", "packets": "21", "offset": "-1.292ms", "delay": "28.699ms"}});
        assert_eq!(receipt_key(&daemon_status).as_deref(), Some("132.246.11.229 (time.nrc.ca)|21"));
        let receipt = receipt_of(&daemon_status, 5.0, true);
        assert_eq!(receipt["offset"], "-1.292ms");
        assert_eq!(receipt["first"], true);
        let chrony = json!({"status": {"server": "1.2.3.4", "ref_time": "1700000000.1"}});
        assert_eq!(receipt_key(&chrony).as_deref(), Some("1.2.3.4|1700000000.1"));
        assert_eq!(receipt_key(&json!({"status": {"server": "x"}})), None);
    }

    /// Checks that an SNTP answer gives the stratum, the delay, the offset and the refid.
    #[test]
    fn an_sntp_answer_parses() {
        let mut packet = [0u8; 48];
        packet[0] = 0x24; // version 4, server
        packet[1] = 2;
        packet[2] = 6;
        packet[12..16].copy_from_slice(&[132, 246, 11, 229]);
        let seconds = 1_700_000_000.0f64 + NTP_EPOCH;
        for offset in [32usize, 40] {
            packet[offset..offset + 4].copy_from_slice(&(seconds as u32).to_be_bytes());
        }
        let answer = parse_sntp(&packet, 1_700_000_000.0 - 0.01, 1_700_000_000.0 + 0.01).unwrap();
        assert_eq!(answer["stratum"], "2");
        assert_eq!(answer["delay"], "20.000ms");
        assert_eq!(answer["offset"], "+0.000ms");
        assert_eq!(answer["refid"], "132.246.11.229");
        assert_eq!(server_names(&json!({"servers": {"a": ["x", "y"], "b": ["y", "z"]}})), vec!["x", "y", "z"]);
    }

    /// The answer of `chronyc -c sources` keeps the mode, the selection and the name of each source: a reference
    /// clock that is selected, a server that is a candidate, a server that cannot be reached.
    #[test]
    fn chrony_sources_keep_mode_selection_and_name() {
        let answer = "#,*,PHC0,0,4,377,13,0.000000112,0.000000097,0.000000351\n^,+,132.246.11.229,2,6,377,35,-0.000012345,-0.000023456,0.000345678\n^,?,time.example.net,0,10,0,-,0.0,0.0,0.0\n\nbad line\n";
        let sources = parse_chrony_sources(answer);
        let shown: Vec<(char, char, &str)> = sources.iter().map(|source| (source.mode, source.state, source.name.as_str())).collect();
        assert_eq!(shown, vec![('#', '*', "PHC0"), ('^', '+', "132.246.11.229"), ('^', '?', "time.example.net")]);
        let evidence = source::Evidence { service: "chrony".into(), chrony: sources, ptp_state: "locked".into(), ..source::Evidence::default() };
        assert_eq!(source::in_use(&evidence), source::Source::Ptp);
        assert!(parse_chrony_sources("").is_empty());
    }

    /// Three failed probes in a row of the server say that network time is lost; one good answer starts again.
    #[test]
    fn failed_probes_are_counted_in_a_row() {
        let name = "time.lost.example";
        assert_eq!(standby::failed_in_a_row(name), 0);
        for wanted in 1..=3 {
            assert_eq!(standby::note_probe(name, &json!({"state": "no answer"})), wanted);
        }
        assert_eq!(standby::failed_in_a_row("192.0.2.7 (time.lost.example)"), 3, "the status names it with its address");
        assert_eq!(standby::note_probe(name, &json!({"state": "standby"})), 0);
        assert_eq!(standby::failed_in_a_row(name), 0);
        assert_eq!(standby::failed_in_a_row(""), 0);
    }

    /// Checks that the CSV (Comma-Separated Values) of `chronyc -c tracking` gives the server, the offset and the leap state.
    #[test]
    fn chrony_tracking_csv_parses() {
        let tracking = parse_chrony_tracking("A9FEA9FE,169.254.169.254,3,1700000000.1,-0.000012,0.000001,0.000020,-2.5,0.0,0.01,0.001,0.0005,64.0,Normal");
        assert_eq!(tracking["server"], "169.254.169.254");
        assert_eq!(tracking["offset"], "-12us");
        assert_eq!(tracking["leap"], "normal");
    }
}

/// The test that needs the network. Why: a normal test run must pass with no network.
#[cfg(test)]
mod live {
    /// Checks one real SNTP query to the NRC. Run it with `cargo test -p wbs-ntp -- --ignored`; it needs the network.
    #[test]
    #[ignore]
    fn a_server_answers() {
        let answer = super::probe("time.nrc.ca");
        println!("{answer}");
        assert_eq!(answer["state"], "standby");
    }
}
