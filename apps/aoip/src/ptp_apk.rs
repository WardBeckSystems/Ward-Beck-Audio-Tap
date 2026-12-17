// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The built-in PTP source: the APK sniffer (crate apkaudio-ptp), its rows, its events and its fix prompt.
//!
//! Why a separate file: the sniffer is one PTP source job (the default). lib.rs starts `run_ptp_apk`; the tests
//! call `apk_rows`, `ptp_offset`, `ptp_events` and `apk_fix` with fixed data.

use crate::ptp_rows::parse_ptp_discovery;
use crate::registry::registry;
use crate::py;
use apkaudio_ptp::flow::PortKey;
use apkaudio_ptp::message::format_clock_id;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wbs_common::now_f64;

/// The time after which a clock that the sniffer does not hear leaves the table (clock_timeout_s of apk-ptp).
///
/// Why: a clock that stops sends nothing.
const APK_CLOCK_TIMEOUT: Duration = Duration::from_secs(30);

/// Changes the clocks of the snapshot_json of apk-ptp into the discovery rows that `parse_ptp_discovery` reads.
///
/// Why: the built-in sniffer and the MQTT topic then share one mapping to the clocks contract. `vendor` gives the
/// vendor of a clock id (MAC lookup).
pub fn apk_rows(snapshot: &Value, vendor: &dyn Fn(&str) -> Option<String>) -> Value {
    let rows: Vec<Value> = snapshot["clocks"]
        .as_array()
        .map(|cs| {
            cs.iter()
                .map(|c| {
                    let id = c["clock_id"].as_str().unwrap_or("");
                    let src = c["source"].as_str().unwrap_or("");
                    // A UDP clock has the IP of the sender. A gPTP (Layer 2) clock has only a MAC.
                    let ip = src.parse::<Ipv4Addr>().ok().map(|_| json!(src)).unwrap_or(Value::Null);
                    json!({
                        "clock_id": id,
                        "variant": c["variant"],
                        "domain": c["domain"],
                        "subdomain": c["subdomain"],
                        "vendor": vendor(id),
                        "ip": ip,
                        "grandmaster": c["grandmaster"].as_str().unwrap_or("-"),
                        "role": c["role"],
                        "priority1": c["priority1"],
                        "priority2": c["priority2"],
                        "gm_class": c["gm_class"],
                        "gm_accuracy": c["gm_accuracy"],
                        "steps_removed": c["steps_removed"],
                        "time_source": c["time_source"],
                        "sync_health": c["diagnostics"]["verdict"],
                        "messages": c["messages"],
                        "interface": c["interface"],
                        "ptp_offset": ptp_offset(&c["diagnostics"]),
                        "_row_state": "online",
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Value::Array(rows)
}

/// Gives the PTP time minus the clock of this host (which NTP sets), from the apparent offset of the sniffer.
///
/// Why: the Timing tab shows how far the host clock is from PTP. The apparent offset is (host - master) plus some µs
/// of network and capture delay. Thus PTP - NTP is its negative. Null until the sniffer timed a Sync/Follow_Up pair.
pub fn ptp_offset(diag: &Value) -> Value {
    let Some(apparent) = diag["apparent_offset_ns"].as_f64() else {
        return Value::Null;
    };
    json!({
        "ptp_minus_ntp_ns": -apparent,
        "spread_ns": diag["offset_spread_ns"],
        "drift_ns_per_s": diag["drift_ns_per_s"],
        "samples": diag["offset_samples"],
        "ptp_timescale": diag["ptp_timescale"],
        "utc_offset_applied": diag["utc_offset_applied"],
    })
}

/// Gives what changed between two clock lists: clocks heard or gone, new leaders, contested or settled domains,
/// class or priority changes. Each event is {kind, text, port, domain, version}.
///
/// One clock is one version, variant, domain and identity, on any network port: a clock that two ports hear is one
/// clock, and a change of port is not an event (Tap #60). `PortWatch` tells of a port that lost its clock.
///
/// Why: the Timing tab shows a log of the PTP changes.
pub fn ptp_events(prev: &[Value], now: &[Value]) -> Vec<Value> {
    let key = |c: &Value| {
        format!("{}|{}|{}|{}", c["version"], py::str_of(&c["variant"]), py::str_of(&c["domain"]), c["clock_identity"].as_str().unwrap_or(""))
    };
    let name = |c: &Value| {
        let port = c["interface"].as_str().map(|p| format!(" on {p}")).unwrap_or_default();
        format!("PTPv{} domain {}{port}", c["version"], py::str_of(&c["domain"]))
    };
    let ev = |kind: &str, text: String, c: &Value| {
        json!({"kind": kind, "text": text, "port": c["interface"], "domain": c["domain"], "version": c["version"]})
    };
    // The rows of one clock (one for each of its own ports) become the first: the leader's row comes first.
    let once = |rows: &[Value]| -> Vec<(String, Value)> {
        let mut seen = std::collections::HashSet::new();
        rows.iter().map(|c| (key(c), c)).filter(|(k, _)| seen.insert(k.clone())).map(|(k, c)| (k, c.clone())).collect()
    };
    let (prev, now) = (once(prev), once(now));
    let old: HashMap<&str, &Value> = prev.iter().map(|(k, c)| (k.as_str(), c)).collect();
    let new: std::collections::HashSet<&str> = now.iter().map(|(k, _)| k.as_str()).collect();
    let mut out = Vec::new();
    for (k, c) in &now {
        let id = c["clock_identity"].as_str().unwrap_or("");
        match old.get(k.as_str()) {
            None => {
                out.push(ev("heard", format!("{id} heard ({}, {})", name(c), c["network"].as_str().unwrap_or("")), c));
                if c["is_grandmaster"] == true {
                    out.push(ev("leader", format!("{id} leads {}", name(c)), c));
                }
            }
            Some(p) => {
                if c["is_grandmaster"] == true && p["is_grandmaster"] != true {
                    out.push(ev("leader", format!("{id} became leader of {}", name(c)), c));
                }
                if c["is_grandmaster"] != true && p["is_grandmaster"] == true {
                    out.push(ev("follower", format!("{id} stopped leading {}", name(c)), c));
                }
                if c["sync_health"] == "contested" && p["sync_health"] != "contested" {
                    out.push(ev("contested", format!("{id}: {} is contested (two leaders)", name(c)), c));
                }
                if p["sync_health"] == "contested" && c["sync_health"] != "contested" {
                    out.push(ev("settled", format!("{id}: {} settled", name(c)), c));
                }
                for (k, label) in [("priority1", "priority1"), ("clock_class", "class")] {
                    if !p[k].is_null() && !c[k].is_null() && p[k] != c[k] {
                        out.push(ev("changed", format!("{id} {label} {} → {}", p[k], c[k]), c));
                    }
                }
            }
        }
    }
    for (k, c) in &prev {
        if !new.contains(k.as_str()) {
            out.push(ev("gone", format!("{} gone ({})", c["clock_identity"].as_str().unwrap_or(""), name(c)), c));
        }
    }
    out
}

/// The time after which a network port that does not hear a clock any more is a lost path. Why: Tap #60, one minute.
const PORT_LOST: Duration = Duration::from_secs(60);

/// When each network port last heard each clock.
///
/// Why: the clock table keeps one port for each clock. When a clock comes in on two ports and one goes dead, the clock
/// stays, and only this watch knows that a path is lost (Tap #60).
#[derive(Default)]
pub(crate) struct PortWatch {
    /// (clock, network port) → the last message, and whether the loss is told. The clock's own port number is 0.
    heard: HashMap<(PortKey, String), (Instant, bool)>,
}

impl PortWatch {
    /// Notes that the network port `port` heard `clock` at `at`. Why: the sniffer calls it for each message.
    pub(crate) fn hear(&mut self, clock: PortKey, port: &str, at: Instant) {
        self.heard.insert((PortKey { port_number: 0, ..clock }, port.to_string()), (at, false));
    }

    /// Gives one event for each network port that has not heard a clock for PORT_LOST while another port hears it.
    /// It forgets a clock that no port hears: `ptp_events` tells that it is gone.
    pub(crate) fn lost(&mut self, now: Instant) -> Vec<Value> {
        let age = |at: &Instant| now.saturating_duration_since(*at);
        let alive: HashMap<PortKey, String> = self
            .heard
            .iter()
            .filter(|(_, (at, _))| age(at) < APK_CLOCK_TIMEOUT)
            .map(|((clock, port), _)| (*clock, port.clone()))
            .collect();
        self.heard.retain(|(clock, _), _| alive.contains_key(clock));
        let mut out = Vec::new();
        for ((clock, port), (at, told)) in &mut self.heard {
            if *told || age(at) < PORT_LOST {
                continue;
            }
            *told = true;
            let id = format_clock_id(&clock.clock_identity).replace(':', "-");
            out.push(json!({
                "kind": "port-lost", "port": port, "domain": clock.domain, "version": 2,
                "text": format!("{id} not heard on {port} for a minute (PTPv2 domain {}), still heard on {}", clock.domain, alive[clock]),
            }));
        }
        out
    }
}

/// The number of the newest PTP events that the registry keeps. Why: the Timing tab log has a limit.
const PTP_EVENTS_MAX: usize = 200;

/// Gives the runtime prompt for a sniffer that cannot open its sockets, or None.
///
/// Why: only the user can grant the capabilities or open the firewall (it needs sudo). The prompt gives the
/// command. A permission problem comes first; a blocked UDP path comes next.
pub fn apk_fix(problems: &[String], udp_blocked: bool, exe: &str) -> Option<Value> {
    let perm = problems.iter().any(|p| {
        let l = p.to_lowercase();
        l.contains("permission") || l.contains("not permitted") || l.contains("cap_net")
    });
    if perm {
        return Some(json!({
            "title": "Let the TAP listen for PTP clocks",
            "why": "PTP uses UDP ports 319/320 and gPTP raw Ethernet, which need two capabilities on the TAP program \
                    (the third, cap_checkpoint_restore, gives the processes of a split TAP their 444nnn PIDs). \
                    Granting them needs your password, so run this in a terminal.",
            "options": [
                {"label": "Grant and restart", "note": "kept until the TAP is reinstalled (install.sh grants it again)",
                 "command": format!("sudo setcap cap_net_raw,cap_net_bind_service,cap_checkpoint_restore+ep {exe} && systemctl --user restart ward-beck-audio-tap")},
            ],
        }));
    }
    if udp_blocked {
        return Some(json!({
            "title": "Allow PTP through the firewall",
            "why": "gPTP arrives on raw Ethernet but nothing reaches UDP 319/320: the host firewall is dropping PTPv1/PTPv2.",
            "options": [
                {"label": "This session only", "note": "gone at the next reboot",
                 "command": "sudo iptables -I INPUT -p udp -d 224.0.1.129 --dport 319:320 -j ACCEPT"},
                {"label": "Permanently", "note": "saved as a UFW rule",
                 "command": "sudo ufw allow proto udp to 224.0.1.129 port 319:320"},
            ],
        }));
    }
    None
}

/// Gives one short line for the status bar, or None. Why: the fix prompt holds the long procedure.
fn apk_error(problems: &[String], has_fix: bool) -> Option<String> {
    if problems.is_empty() {
        None
    } else if has_fix {
        Some("no permission to listen for PTP (UDP 319/320, raw Ethernet)".into())
    } else {
        Some(problems.iter().map(|p| p.lines().next().unwrap_or("")).collect::<Vec<_>>().join("; "))
    }
}

/// Runs the built-in sniffer until the stop. Each second, it writes the rows, events and fix into the registry.
///
/// Why: the default PTP source (AOIP_PTP_MODE=apk). `start` runs it in its own thread. When no transport opens, it
/// tries again after 10 s.
pub(crate) fn run_ptp_apk(stop: Arc<AtomicBool>) {
    use apkaudio_ptp::diagnostics::Diagnostics;
    use apkaudio_ptp::flow::FlowTracker;
    use apkaudio_ptp::monitor::{self, ClockTable, Observation, Transports};
    use apkaudio_ptp::report::{snapshot_json, Counters};

    let exe = std::env::current_exe().map(|p| p.display().to_string()).unwrap_or_else(|_| "ward-beck-audio-tap".into());
    #[cfg(feature = "vendors")]
    let vendors = apkaudio_maclookup::MacVendors::start();
    #[cfg(feature = "vendors")]
    let vendor = |id: &str| vendors.vendor(id);
    #[cfg(not(feature = "vendors"))]
    let vendor = |_: &str| -> Option<String> { None };
    // A live switch to the profile `local` (Tap #9) stops the sniffer: no PTP is heard from the network.
    let off = || stop.load(Ordering::Relaxed) || !wbs_common::profile::receive();
    while !off() {
        let transports = Transports::open();
        let open = transports.any_open();
        {
            let mut r = registry();
            r.mqtt.connected = open;
            r.mqtt.fix = apk_fix(&transports.problems, false, &exe);
            r.mqtt.error = apk_error(&transports.problems, r.mqtt.fix.is_some());
        }
        if !open {
            // No transport is open. Try again later (usually a setcap and a restart repair it).
            py::wait(&stop, 10.0);
            continue;
        }
        let mut tracker = FlowTracker::default();
        let mut table = ClockTable::default();
        let mut ports = PortWatch::default();
        let mut diagnostics = Diagnostics::default();
        let mut counts = Counters::default();
        let mut last = Instant::now();
        let started = Instant::now();
        monitor::run_paced(
            &transports,
            &mut tracker,
            |obs| {
                if let Some(obs) = obs {
                    counts.total += 1;
                    match obs {
                        Observation::V2(msg, _, meta) => {
                            if meta.port.is_some() { counts.udp += 1 } else { counts.l2 += 1 }
                            table.record(&msg, &meta);
                            ports.hear(PortKey::of(&msg), &meta.interface, meta.at);
                            diagnostics.observe(&msg, &meta);
                        }
                        Observation::V1(msg, meta) => {
                            counts.udp += 1;
                            table.record_v1(&msg, &meta);
                        }
                        Observation::Undecodable { .. } => counts.undecodable += 1,
                    }
                    return;
                }
                if last.elapsed() < Duration::from_secs(1) {
                    return;
                }
                last = Instant::now();
                table.clocks.retain(|_, c| c.last_seen.elapsed() < APK_CLOCK_TIMEOUT);
                let snap: Value = serde_json::from_str(&snapshot_json(
                    &table,
                    &diagnostics,
                    &transports,
                    &counts,
                    started.elapsed().as_secs_f64(),
                ))
                .unwrap_or(Value::Null);
                let blocked = snap["counts"]["udp_blocked"].as_bool().unwrap_or(false);
                let rows = parse_ptp_discovery(&apk_rows(&snap, &vendor)).unwrap_or_default();
                let mut r = registry();
                let at = now_f64();
                for mut e in ptp_events(&r.mqtt_rows, &rows).into_iter().chain(ports.lost(last)) {
                    // Each change goes into the Tap's log, where the console reads it (LOGGING); the XTM has no
                    // EVENTS module any more (user, 2026-12-13: retire the EVENTS module, its messages to the log).
                    let text = e["text"].as_str().unwrap_or("");
                    match e["kind"].as_str() {
                        Some("gone" | "contested" | "port-lost") => wbs_log::warn("ptp", text),
                        _ => wbs_log::info("ptp", text),
                    }
                    e["t"] = json!(at);
                    r.mqtt.events.push_back(e);
                }
                while r.mqtt.events.len() > PTP_EVENTS_MAX {
                    r.mqtt.events.pop_front();
                }
                r.mqtt_rows = rows;
                r.mqtt.messages = counts.total;
                r.mqtt.updated = Some(now_f64());
                r.mqtt.fix = apk_fix(&transports.problems, blocked, &exe);
            },
            off,
        );
    }
    let mut r = registry();
    r.mqtt.connected = false;
    r.mqtt.fix = None;
}

/// The unit tests of the watch of the network ports.
#[cfg(test)]
mod tests {
    use super::*;
    use apkaudio_ptp::message::Variant;

    /// Makes the key of a gPTP clock, from its own port `port_number`.
    fn clock(port_number: u16) -> PortKey {
        PortKey { clock_identity: [0, 0x0A, 0x92, 0xFF, 0xFE, 1, 0x56, 0xA3], port_number, domain: 0, variant: Variant::Gptp }
    }

    /// Runs the watch from second `from` to `to`, where each port in `hear` hears the clock each second.
    fn run(w: &mut PortWatch, t0: Instant, from: u64, to: u64, hear: &[&str]) -> Vec<String> {
        (from..to)
            .flat_map(|s| {
                let at = t0 + Duration::from_secs(s);
                for (n, p) in hear.iter().enumerate() {
                    w.hear(clock(n as u16 + 1), p, at);
                }
                w.lost(at).into_iter().map(|e| e["text"].as_str().unwrap().to_string()).collect::<Vec<_>>()
            })
            .collect()
    }

    #[test]
    fn a_port_that_loses_the_clock_is_told_one_time() {
        let (mut w, t0) = (PortWatch::default(), Instant::now());
        assert!(run(&mut w, t0, 0, 100, &["enp5s0f0", "enp12s0"]).is_empty());
        assert!(run(&mut w, t0, 100, 159, &["enp5s0f0"]).is_empty(), "less than a minute");
        let line = "00-0A-92-FF-FE-01-56-A3 not heard on enp12s0 for a minute (PTPv2 domain 0), still heard on enp5s0f0";
        assert_eq!(run(&mut w, t0, 159, 600, &["enp5s0f0"]), [line]);
        // The path comes back and goes again: one more line.
        assert!(run(&mut w, t0, 600, 610, &["enp5s0f0", "enp12s0"]).is_empty());
        assert_eq!(run(&mut w, t0, 610, 900, &["enp5s0f0"]), [line]);
    }

    #[test]
    fn a_clock_gone_from_both_ports_is_not_a_lost_port() {
        let (mut w, t0) = (PortWatch::default(), Instant::now());
        run(&mut w, t0, 0, 10, &["enp5s0f0", "enp12s0"]);
        assert!(run(&mut w, t0, 10, 200, &[]).is_empty(), "ptp_events tells that the clock is gone");
        assert!(w.heard.is_empty());
    }
}
