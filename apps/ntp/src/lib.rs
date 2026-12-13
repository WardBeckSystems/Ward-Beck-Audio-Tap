// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The NTP status and configuration for the Timing tab (GET /api/ntp).
//!
//! The crate reads the daemon that controls the system clock: chrony (`chronyc -c tracking`) or systemd-timesyncd
//! (`timedatectl`). It only reads. Nothing in this crate changes the clock.
//!
//! User request: the Timing tab shows the NTP state, a log of the answers (the receipts), a cold standby for each
//! server, and the NRC as the primary.
//!
//! Files:
//! - lib.rs: `status()` and `report()` (this file).
//! - nrc.rs: the NRC servers and their detection.
//! - fix.rs: the runtime prompts (sudo commands).
//! - parse.rs: the parsers for command and configuration text.
//! - receipts.rs: the log of NTP answers.
//! - standby.rs: the SNTP probes (cold standby).
//! - plugin.rs: the host plugin.

// The host plugin: the routes, the services and the start (plugin.rs).
pub mod plugin;
pub use plugin::plug;

mod fix;
mod nrc;
mod parse;
mod receipts;
mod standby;

pub use fix::{nrc_fix, poll_fix, POLL_WANT_S};
pub use nrc::{is_nrc, nrc_addrs, uses_nrc, NRC_SERVERS};
pub use parse::{active_lines, parse_chrony_tracking, parse_colon, parse_kv, parse_timespan};
pub use receipts::{receipt_key, receipt_of, receipts_loop};
pub use standby::{parse_sntp, probe, probes_loop, server_names};

use serde_json::{json, Value};
use std::time::Duration;

use nrc::nrc_report;
use wbs_common::run_cmd;

/// The time limit for each command and each SNTP read. Why: a daemon that does not answer must not block a request.
pub(crate) const T: Duration = Duration::from_secs(2);

/// Gives the interface of the default route. This is the interface where timesyncd's link servers apply.
///
/// Why: the timesyncd "this session only" prompt sets the link servers on this interface.
fn default_iface() -> Option<String> {
    let out = run_cmd(&["ip", "route", "show", "default"], T)?;
    let mut it = out.split_whitespace();
    while let Some(w) = it.next() {
        if w == "dev" {
            return it.next().map(String::from);
        }
    }
    None
}

/// Gives each configuration file of the daemon with its active lines: the main file, then the drop-ins in name order.
///
/// Why: the Timing tab shows the settings that the daemon uses.
fn config_files(main: &str, dropin_dirs: &[&str]) -> Vec<Value> {
    let mut files = vec![main.to_string()];
    for dir in dropin_dirs {
        if let Ok(rd) = std::fs::read_dir(dir) {
            let mut v: Vec<String> = rd
                .filter_map(|e| e.ok())
                .map(|e| e.path().display().to_string())
                .filter(|p| p.ends_with(".conf") || p.ends_with(".sources"))
                .collect();
            v.sort();
            files.extend(v);
        }
    }
    files
        .into_iter()
        .filter_map(|f| std::fs::read_to_string(&f).ok().map(|t| json!({"file": f, "lines": active_lines(&t)})))
        .collect()
}

/// Gives GET /api/ntp: the status, the receipts log (newest first) and the standby answer of each server.
///
/// Why: the Timing tab gets all NTP data with one request.
pub fn report() -> Value {
    let mut st = status();
    let q = receipts::RECEIPTS.lock().unwrap_or_else(|e| e.into_inner());
    let p = standby::PROBES.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default();
    if let Some(o) = st.as_object_mut() {
        o.insert("receipts".into(), Value::Array(q.iter().rev().cloned().collect()));
        o.insert("probes".into(), Value::Object(p));
    }
    st
}

/// Reads the NTP daemon now and gives its status: the daemon, the sync state, the server, the NRC state, a runtime
/// prompt (`fix`), the server lists and the configuration.
///
/// Why: `report()`, the receipts and standby loops, and the NTP service of the other plugins use it. chrony comes
/// first; when chrony does not answer, the function reads timesyncd.
pub fn status() -> Value {
    let show = parse_kv(&run_cmd(&["timedatectl", "show"], T).unwrap_or_default());
    let enabled = show.get("NTP").and_then(Value::as_str) == Some("yes");
    let synced = show.get("NTPSynchronized").and_then(Value::as_str) == Some("yes");
    let tz = show.get("Timezone").cloned().unwrap_or(Value::Null);

    if let Some(csv) = run_cmd(&["chronyc", "-c", "tracking"], T).filter(|s| s.contains(',')) {
        let t = parse_chrony_tracking(&csv);
        let sources = run_cmd(&["chronyc", "-c", "sources"], T)
            .unwrap_or_default()
            .lines()
            .filter_map(|l| l.split(',').nth(2).map(String::from))
            .collect::<Vec<_>>();
        let server = t.get("server").and_then(Value::as_str).unwrap_or("").to_string();
        let addrs = nrc_addrs();
        let nrc = is_nrc(&server, &addrs) || sources.iter().any(|s| is_nrc(s, &addrs));
        let primary = is_nrc(&server, &addrs);
        return json!({
            "nrc": nrc,
            "nrc_primary": primary,
            "nrc_servers": nrc_report(&server, &addrs),
            "fix": if primary { Value::Null } else { nrc_fix("chrony", None) },
            "daemon": "chrony",
            "enabled": enabled,
            "synchronized": synced,
            "timezone": tz,
            "status": t,
            "servers": {"sources": sources},
            "config": config_files("/etc/chrony/chrony.conf", &["/etc/chrony/conf.d", "/etc/chrony/sources.d"]),
        });
    }

    let sync = parse_kv(&run_cmd(&["timedatectl", "show-timesync", "--all"], T).unwrap_or_default());
    let st = parse_colon(&run_cmd(&["timedatectl", "timesync-status"], T).unwrap_or_default());
    // "34min 8s (min: 32s; max 34min 8s)" -> "34min 8s". The limits show one time only, under config.
    let pick = |k: &str| match st.get(k).and_then(Value::as_str) {
        Some(v) => json!(v.split(" (").next().unwrap_or(v)),
        None => Value::Null,
    };
    let list = |k: &str| {
        let v = sync.get(k).and_then(Value::as_str).unwrap_or("");
        json!(v.split_whitespace().collect::<Vec<_>>())
    };
    let server = sync.get("ServerName").and_then(Value::as_str).unwrap_or("").to_string();
    let nrc = uses_nrc(&server);
    let iface = default_iface();
    // The NRC prompt comes first. Then the poll prompt, so that the log gets a receipt each 45 s.
    let max_poll = sync.get("PollIntervalMaxUSec").and_then(Value::as_str).unwrap_or("").to_string();
    let slow = parse_timespan(&max_poll).map(|s| s > POLL_WANT_S).unwrap_or(false);
    let fix = if !nrc { nrc_fix("systemd-timesyncd", iface.as_deref()) } else if slow { poll_fix(&max_poll) } else { Value::Null };
    let addrs = nrc_addrs();
    json!({
        "nrc": nrc,
        "nrc_primary": nrc,
        "nrc_servers": nrc_report(&server, &addrs),
        "fix": fix,
        "daemon": if sync.is_empty() { "unknown" } else { "systemd-timesyncd" },
        "enabled": enabled,
        "synchronized": synced,
        "timezone": tz,
        "status": {
            "server": pick("server"),
            // The name that the clock asked for. The address above is the result of the lookup. The XTM lights the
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
        "config": config_files("/etc/systemd/timesyncd.conf", &["/etc/systemd/timesyncd.conf.d"]),
    })
}

/// The unit tests of the parsers, the receipts and the NRC prompts.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::standby::NTP_EPOCH;

    /// Checks that the timesyncd status, the `Key=Value` lines and the active configuration lines parse.
    #[test]
    fn timesyncd_status_and_config_parse() {
        let st = parse_colon("       Server: 185.125.190.58 (ntp.ubuntu.com)\nPoll interval: 34min 8s (min: 32s; max 34min 8s)\n       Offset: +620us\n");
        assert_eq!(st["server"], "185.125.190.58 (ntp.ubuntu.com)");
        assert_eq!(st["poll_interval"], "34min 8s (min: 32s; max 34min 8s)");
        assert_eq!(st["offset"], "+620us");
        let kv = parse_kv("FallbackNTPServers=ntp.ubuntu.com\nSystemNTPServers=\n");
        assert_eq!(kv["FallbackNTPServers"], "ntp.ubuntu.com");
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
        let p = poll_fix("34min 8s");
        assert!(p["options"][0]["command"].as_str().unwrap().contains("PollIntervalMaxSec=45\\n"));
        let f = nrc_fix("systemd-timesyncd", Some("enp12s0"));
        assert_eq!(f["options"][0]["command"], "sudo timedatectl ntp-servers enp12s0 time.nrc.ca time.chu.nrc.ca");
        assert!(f["options"][1]["command"].as_str().unwrap().contains("NTP=time.nrc.ca time.chu.nrc.ca"));
        assert!(nrc_fix("chrony", None)["options"][0]["command"].as_str().unwrap().contains("chronyc add server time.nrc.ca iburst prefer"));
        assert!(nrc_fix("chrony", None)["options"][1]["command"].as_str().unwrap().contains("iburst prefer"));
        // chrony names its sources by address: the NRC's network, or an address of an NRC name.
        let a = vec![("time.nrc.ca".to_string(), vec!["10.0.0.9".to_string()])];
        assert!(is_nrc("132.246.11.237", &a) && is_nrc("10.0.0.9", &a) && !is_nrc("173.206.97.100", &a));
        assert_eq!(nrc_report("10.0.0.9", &a)[0]["primary"], true);
    }

    /// Checks that the receipt key changes with each answer, for timesyncd and for chrony.
    #[test]
    fn a_receipt_is_logged_per_answer() {
        let st = json!({"synchronized": true, "status": {"server": "132.246.11.229 (time.nrc.ca)", "packets": "21", "offset": "-1.292ms", "delay": "28.699ms"}});
        assert_eq!(receipt_key(&st).as_deref(), Some("132.246.11.229 (time.nrc.ca)|21"));
        let r = receipt_of(&st, 5.0, true);
        assert_eq!(r["offset"], "-1.292ms");
        assert_eq!(r["first"], true);
        let chrony = json!({"status": {"server": "1.2.3.4", "ref_time": "1700000000.1"}});
        assert_eq!(receipt_key(&chrony).as_deref(), Some("1.2.3.4|1700000000.1"));
        assert_eq!(receipt_key(&json!({"status": {"server": "x"}})), None);
    }

    /// Checks that an SNTP answer gives the stratum, the delay, the offset and the refid.
    #[test]
    fn an_sntp_answer_parses() {
        let mut r = [0u8; 48];
        r[0] = 0x24; // version 4, server
        r[1] = 2;
        r[2] = 6;
        r[12..16].copy_from_slice(&[132, 246, 11, 229]);
        let t = 1_700_000_000.0f64 + NTP_EPOCH;
        for o in [32usize, 40] {
            r[o..o + 4].copy_from_slice(&(t as u32).to_be_bytes());
        }
        let v = parse_sntp(&r, 1_700_000_000.0 - 0.01, 1_700_000_000.0 + 0.01).unwrap();
        assert_eq!(v["stratum"], "2");
        assert_eq!(v["delay"], "20.000ms");
        assert_eq!(v["offset"], "+0.000ms");
        assert_eq!(v["refid"], "132.246.11.229");
        assert_eq!(server_names(&json!({"servers": {"a": ["x", "y"], "b": ["y", "z"]}})), vec!["x", "y", "z"]);
    }

    /// Checks that the CSV of `chronyc -c tracking` gives the server, the offset and the leap state.
    #[test]
    fn chrony_tracking_csv_parses() {
        let t = parse_chrony_tracking("A9FEA9FE,169.254.169.254,3,1700000000.1,-0.000012,0.000001,0.000020,-2.5,0.0,0.01,0.001,0.0005,64.0,Normal");
        assert_eq!(t["server"], "169.254.169.254");
        assert_eq!(t["offset"], "-12us");
        assert_eq!(t["leap"], "normal");
    }
}

/// The test that needs the network. Why: a normal test run must pass with no network.
#[cfg(test)]
mod live {
    /// Checks one real SNTP query to the NRC. Run it with `cargo test -p wbs-ntp -- --ignored`; it needs the network.
    #[test]
    #[ignore]
    fn a_server_answers() {
        let v = super::probe("time.nrc.ca");
        println!("{v}");
        assert_eq!(v["state"], "standby");
    }
}
