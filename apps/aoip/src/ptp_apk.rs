// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The built-in PTP (Precision Time Protocol) source: the APK (APK.audio (the two-rack APK.audio layout and site)) sniffer (crate apkaudio-ptp), its rows, its events and its fix prompt.
//!
//! Why a separate file: the sniffer is one PTP source job (the default). lib.rs starts `run_ptp_apk`; the tests
//! call `apk_rows`, `ptp_offset`, `ptp_events` and `apk_fix` with fixed data.

use crate::ptp_announced::{row_key, AnnouncedTimescales};
use crate::ptp_capture::run_captures;
use crate::ptp_rows::parse_ptp_discovery;
use crate::registry::registry;
use crate::{PTP_MAXIMUM_CLOCKS, PTP_SOURCE_BURST, PTP_SOURCE_PER_SECOND};
use apkaudio_ptp::diagnostics::Diagnostics;
use apkaudio_ptp::message::PtpMessage;
use apkaudio_ptp::monitor::ClockTable;
use wbs_sdp::limit::SourceLimiter;
use apkaudio_ptp::flow::PortKey;
use apkaudio_ptp::message::format_clock_id;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::net::Ipv4Addr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wbs_common::now_seconds;

/// The time after which a clock that the sniffer does not hear leaves the table (clock_timeout_s of apk-ptp).
///
/// Why: a clock that stops sends nothing.
const APK_CLOCK_TIMEOUT: Duration = Duration::from_secs(30);

/// Changes the clocks of the snapshot_json of apk-ptp into the discovery rows that `parse_ptp_discovery` reads.
///
/// Why: the built-in sniffer and the MQTT (Message Queuing Telemetry Transport) topic then share one mapping to the clocks contract. `vendor` gives the
/// vendor of a clock id (MAC lookup). `announced_timescale` gives the ptpTimescale flag of the last Announce of a
/// clock row, or None when the clock sent no Announce (ptp_announced.rs).
pub fn apk_rows(snapshot: &Value, vendor: &dyn Fn(&str) -> Option<String>, announced_timescale: &dyn Fn(&Value) -> Option<bool>) -> Value {
    let rows: Vec<Value> = snapshot["clocks"]
        .as_array()
        .map(|clocks| {
            clocks.iter()
                .map(|clock| {
                    let id = clock["clock_id"].as_str().unwrap_or("");
                    let source = clock["source"].as_str().unwrap_or("");
                    // A UDP (User Datagram Protocol) clock has the IP (Internet Protocol) of the sender. A gPTP (Layer 2) clock has only a MAC.
                    let address = source.parse::<Ipv4Addr>().ok().map(|_| json!(source)).unwrap_or(Value::Null);
                    json!({
                        "clock_id": id,
                        "variant": clock["variant"],
                        "domain": clock["domain"],
                        "subdomain": clock["subdomain"],
                        "vendor": vendor(id),
                        "ip": address,
                        "grandmaster": clock["grandmaster"].as_str().unwrap_or("-"),
                        "role": clock["role"],
                        "priority1": clock["priority1"],
                        "priority2": clock["priority2"],
                        "gm_class": clock["gm_class"],
                        "gm_accuracy": clock["gm_accuracy"],
                        "steps_removed": clock["steps_removed"],
                        "time_source": clock["time_source"],
                        "sync_health": clock["diagnostics"]["verdict"],
                        "messages": clock["messages"],
                        "interface": clock["interface"],
                        "ptp_offset": ptp_offset(&clock["diagnostics"], announced_timescale(clock)),
                        "_row_state": "online",
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    Value::Array(rows)
}

/// Gives the PTP time minus the clock of this host (which NTP (Network Time Protocol) sets), from the apparent offset of the sniffer.
///
/// Why: the Timing tab shows how far the host clock is from PTP. The apparent offset is (host - master) plus some µs
/// of network and capture delay. Thus PTP - NTP is its negative. Null until the sniffer timed a Sync/Follow_Up pair.
///
/// `ptp_timescale` is true only when the last Announce of the clock set the ptpTimescale flag (`announced_timescale`).
/// The `ptp_timescale` of the diagnostics is not used: the sniffer crate reads it from the Sync, where the flag has
/// no meaning (XTM.WBSps.ca#280).
pub fn ptp_offset(diagnostics: &Value, announced_timescale: Option<bool>) -> Value {
    let Some(apparent) = diagnostics["apparent_offset_ns"].as_f64() else {
        return Value::Null;
    };
    json!({
        "ptp_minus_ntp_ns": -apparent,
        "spread_ns": diagnostics["offset_spread_ns"],
        "drift_ns_per_s": diagnostics["drift_ns_per_s"],
        "samples": diagnostics["offset_samples"],
        "ptp_timescale": announced_timescale == Some(true),
        "utc_offset_applied": diagnostics["utc_offset_applied"],
    })
}

/// Gives what changed between two clock lists: clocks heard or gone, new leaders, contested or settled domains,
/// class or priority changes. Each event is {kind, text, port, domain, version}.
///
/// One clock is one version, variant, domain and identity, on any network port: a clock that two ports hear is one
/// clock, and a change of port is not an event (Tap #60). `PortWatch` tells of a port that lost its clock.
///
/// Why: the Timing tab shows a log of the PTP changes.
pub fn ptp_events(previous: &[Value], now: &[Value]) -> Vec<Value> {
    let key = |clock: &Value| {
        format!("{}|{}|{}|{}", clock["version"], wbs_values::text_of(&clock["variant"]), wbs_values::text_of(&clock["domain"]), clock["clock_identity"].as_str().unwrap_or(""))
    };
    let name = |clock: &Value| {
        let port = clock["interface"].as_str().map(|previous_clock| format!(" on {previous_clock}")).unwrap_or_default();
        format!("PTPv{} domain {}{port}", clock["version"], wbs_values::text_of(&clock["domain"]))
    };
    let event = |kind: &str, text: String, clock: &Value| {
        json!({"kind": kind, "text": text, "port": clock["interface"], "domain": clock["domain"], "version": clock["version"]})
    };
    // The rows of one clock (one for each of its own ports) become the first: the leader's row comes first.
    let once = |rows: &[Value]| -> Vec<(String, Value)> {
        let mut seen = std::collections::HashSet::new();
        rows.iter().map(|clock| (key(clock), clock)).filter(|(clock_key, _)| seen.insert(clock_key.clone())).map(|(clock_key, clock)| (clock_key, clock.clone())).collect()
    };
    let (previous, now) = (once(previous), once(now));
    let old: HashMap<&str, &Value> = previous.iter().map(|(clock_key, clock)| (clock_key.as_str(), clock)).collect();
    let new: std::collections::HashSet<&str> = now.iter().map(|(clock_key, _)| clock_key.as_str()).collect();
    let mut out = Vec::new();
    for (clock_key, clock) in &now {
        let id = clock["clock_identity"].as_str().unwrap_or("");
        match old.get(clock_key.as_str()) {
            None => {
                out.push(event("heard", format!("{id} heard ({}, {})", name(clock), clock["network"].as_str().unwrap_or("")), clock));
                if clock["is_grandmaster"] == true {
                    out.push(event("leader", format!("{id} leads {}", name(clock)), clock));
                }
            }
            Some(previous_clock) => {
                if clock["is_grandmaster"] == true && previous_clock["is_grandmaster"] != true {
                    out.push(event("leader", format!("{id} became leader of {}", name(clock)), clock));
                }
                if clock["is_grandmaster"] != true && previous_clock["is_grandmaster"] == true {
                    out.push(event("follower", format!("{id} stopped leading {}", name(clock)), clock));
                }
                if clock["sync_health"] == "contested" && previous_clock["sync_health"] != "contested" {
                    out.push(event("contested", format!("{id}: {} is contested (two leaders)", name(clock)), clock));
                }
                if previous_clock["sync_health"] == "contested" && clock["sync_health"] != "contested" {
                    out.push(event("settled", format!("{id}: {} settled", name(clock)), clock));
                }
                for (field, label) in [("priority1", "priority1"), ("clock_class", "class")] {
                    if !previous_clock[field].is_null() && !clock[field].is_null() && previous_clock[field] != clock[field] {
                        out.push(event("changed", format!("{id} {label} {} → {}", previous_clock[field], clock[field]), clock));
                    }
                }
            }
        }
    }
    for (clock_key, clock) in &previous {
        if !new.contains(clock_key.as_str()) {
            out.push(event("gone", format!("{} gone ({})", clock["clock_identity"].as_str().unwrap_or(""), name(clock)), clock));
        }
    }
    out
}

/// The most grandmasters that one election (one NIC (Network Interface Card), domain and variant) keeps. Why: one clock can name a new
/// grandmaster in each Announce, and the sniffer would keep each one.
const APK_MAXIMUM_CLAIMS: usize = 32;

/// Tells if the sniffer can take a message of the clock `key`: a known clock, or a table with room.
fn admit_clock(table: &ClockTable, key: &PortKey) -> bool {
    table.clocks.contains_key(key) || table.clocks.len() < PTP_MAXIMUM_CLOCKS
}

/// Tells if the elections can take `message`, heard on `interface`: no Announce, a known grandmaster, or an election
/// with room.
fn admit_claim(diagnostics: &Diagnostics, interface: &str, message: &PtpMessage) -> bool {
    let Some(announce) = &message.announce else { return true };
    diagnostics
        .election
        .domains
        .get(&(interface.to_string(), message.domain, message.variant))
        .is_none_or(|election| election.claims.len() < APK_MAXIMUM_CLAIMS || election.claims.contains_key(&announce.grandmaster_identity))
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
const PTP_EVENTS_MAXIMUM: usize = 200;

/// Gives the runtime prompt for a sniffer that cannot open its sockets, or None.
///
/// Why: only the user can grant the capabilities or open the firewall (it needs sudo). The prompt gives the
/// command. A permission problem comes first; a blocked UDP path comes next.
pub fn apk_fix(problems: &[String], udp_blocked: bool, executable: &str) -> Option<Value> {
    let permission_problem = problems.iter().any(|problem| {
        let lowercase = problem.to_lowercase();
        lowercase.contains("permission") || lowercase.contains("not permitted") || lowercase.contains("cap_net")
    });
    if permission_problem {
        return Some(json!({
            "title": "Let the TAP listen for PTP clocks",
            "why": "PTP uses UDP ports 319/320 and gPTP raw Ethernet, which need two capabilities on the TAP program \
                    (the third, cap_checkpoint_restore, gives the processes of a split TAP their 444nnn PIDs). \
                    Granting them needs your password, so run this in a terminal.",
            "options": [
                {"label": "Grant and restart", "note": "kept until the TAP is reinstalled (install.sh grants it again)",
                 "command": format!("sudo setcap cap_net_raw,cap_net_bind_service,cap_checkpoint_restore+ep {executable} && systemctl --user restart ward-beck-audio-tap")},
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
        Some(problems.iter().map(|problem| problem.lines().next().unwrap_or("")).collect::<Vec<_>>().join("; "))
    }
}

/// One network interface as the sniffer names it: the name, the index, the hardware address and the IPv4 address.
type SnifferInterface = (String, u32, [u8; 6], std::net::Ipv4Addr);

/// Opens the sockets of the sniffer on each interface but the local only ones, such as Wi-Fi. Why: the sniffer crate joins
/// by itself, so the gate of the joins (wbs-net) does not see it (Ward-Beck-Audio-Tap#183).
fn open_transports() -> apkaudio_ptp::monitor::Transports {
    use apkaudio_ptp::{monitor::Transports, net};
    if !wbs_net::any_local_only() {
        return Transports::open();
    }
    let interfaces = net::list_interfaces().unwrap_or_default().into_iter().filter(|(_, index, _, _)| !wbs_net::is_local_only(*index)).collect();
    let system_may_pick = wbs_net::refuse_join_on_address(net::PTP_PRIMARY_GROUP, std::net::Ipv4Addr::UNSPECIFIED).is_none();
    open_transports_on(interfaces, system_may_pick)
}

/// Opens the sockets of the sniffer on the given interfaces only.
///
/// Why no UDP (User Datagram Protocol) when the system may not pick: `UdpCapture::open` of the sniffer crate also joins on the
/// interface that the system picks, and that one is local only here. The capture of raw Ethernet stays. A later version of
/// the crate has `Transports::open_on`, which joins on the given interfaces alone; then this function can go.
fn open_transports_on(interfaces: Vec<SnifferInterface>, system_may_pick: bool) -> apkaudio_ptp::monitor::Transports {
    use apkaudio_ptp::{monitor::Transports, net};
    let mut problems = Vec::new();
    let mut udp = Vec::new();
    if system_may_pick {
        for port in [net::PORT_EVENT, net::PORT_GENERAL] {
            match net::UdpCapture::open(port, &interfaces) {
                Ok(capture) => udp.push(capture),
                Err(error) => problems.push(format!("UDP port {port} unavailable ({}): PTPv1 and PTPv2 over UDP will not be seen", net::explain_error(&error))),
            }
        }
    } else {
        problems.push("the system would listen for PTP on an interface that is local only, such as Wi-Fi: PTPv1 and PTPv2 over UDP will not be seen".into());
    }
    let layer_2 = net::L2Capture::open(&interfaces)
        .map_err(|error| problems.push(format!("raw capture unavailable ({}): gPTP and PTPv2 over Ethernet will not be seen", net::explain_error(&error))))
        .ok();
    Transports { udp, layer_2, interfaces, problems }
}

/// Runs the built-in sniffer until the stop. Each second, it writes the rows, events and fix into the registry.
///
/// Why: the default PTP source (AOIP_PTP_MODE=apk). `start` runs it in its own thread. When no transport opens, it
/// tries again after 10 s.
pub(crate) fn run_ptp_apk(stop: Arc<AtomicBool>) {
    use apkaudio_ptp::flow::FlowTracker;
    use apkaudio_ptp::monitor::Observation;
    use apkaudio_ptp::version_1;
    use apkaudio_ptp::report::{snapshot_json, Counters};

    let executable = std::env::current_exe().map(|path| path.display().to_string()).unwrap_or_else(|_| "ward-beck-audio-tap".into());
    #[cfg(feature = "vendors")]
    let vendors = apkaudio_maclookup::MacVendors::start();
    #[cfg(feature = "vendors")]
    let vendor = |id: &str| vendors.vendor(id);
    #[cfg(not(feature = "vendors"))]
    let vendor = |_: &str| -> Option<String> { None };
    // A live switch to the profile `local` (Tap #9) stops the sniffer: no PTP is heard from the network.
    let off = || stop.load(Ordering::Relaxed) || !wbs_common::profile::receive();
    while !off() {
        let transports = open_transports();
        let open = transports.any_open();
        {
            let mut registry_guard = registry();
            registry_guard.mqtt.connected = open;
            registry_guard.mqtt.fix = apk_fix(&transports.problems, false, &executable);
            registry_guard.mqtt.error = apk_error(&transports.problems, registry_guard.mqtt.fix.is_some());
        }
        if !open {
            // No transport is open. Try again later (usually a setcap and a restart repair it).
            wbs_sys::wait_or_stopped(&stop, 10.0);
            continue;
        }
        // The Tap does not use the pairs that the tracker finds. With no wait time, it keeps one open exchange at most,
        // and a flood of messages cannot make it grow.
        let mut tracker = FlowTracker::new(Duration::ZERO);
        let mut limiter = SourceLimiter::new(PTP_SOURCE_BURST, PTP_SOURCE_PER_SECOND);
        let mut table = ClockTable::default();
        let mut ports = PortWatch::default();
        let mut announced = AnnouncedTimescales::default();
        let mut diagnostics = Diagnostics::default();
        let mut counts = Counters::default();
        let mut last = Instant::now();
        let started = Instant::now();
        run_captures(
            &transports,
            &mut tracker,
            |observation| {
                if let Some(observation) = observation {
                    counts.total += 1;
                    match observation {
                        Observation::V2(message, _, metadata) => {
                            if metadata.port.is_some() { counts.udp += 1 } else { counts.l2 += 1 }
                            let key = PortKey::of(&message);
                            if !limiter.admit(&metadata.source, started.elapsed().as_secs_f64()) || !admit_clock(&table, &key) {
                                return;
                            }
                            table.record(&message, &metadata);
                            announced.hear(&message);
                            ports.hear(key, &metadata.interface, metadata.at);
                            if admit_claim(&diagnostics, &metadata.interface, &message) {
                                diagnostics.observe(&message, &metadata);
                            }
                        }
                        Observation::V1(message, metadata) => {
                            counts.udp += 1;
                            let key = PortKey {
                                clock_identity: version_1::uuid_as_clock_identity(&message.source_uuid),
                                port_number: message.source_port_id,
                                domain: version_1::subdomain_as_domain(&message.subdomain),
                                variant: apkaudio_ptp::message::Variant::V1,
                            };
                            if limiter.admit(&metadata.source, started.elapsed().as_secs_f64()) && admit_clock(&table, &key) {
                                table.record_v1(&message, &metadata);
                            }
                        }
                        Observation::Undecodable { .. } => counts.undecodable += 1,
                    }
                    return;
                }
                if last.elapsed() < Duration::from_secs(1) {
                    return;
                }
                last = Instant::now();
                table.clocks.retain(|_, clock| clock.last_seen.elapsed() < APK_CLOCK_TIMEOUT);
                // The measurements of a clock that left the table go with it.
                diagnostics.retain_ports(|key| table.clocks.contains_key(key));
                announced.retain(|key| table.clocks.contains_key(key));
                let timescales = announced.by_row();
                let snapshot: Value = serde_json::from_str(&snapshot_json(
                    &table,
                    &diagnostics,
                    &transports,
                    &counts,
                    started.elapsed().as_secs_f64(),
                ))
                .unwrap_or(Value::Null);
                // Why the socket too: with no UDP socket, nothing can arrive, and the firewall is not the reason.
                let blocked = !transports.udp.is_empty() && snapshot["counts"]["udp_blocked"].as_bool().unwrap_or(false);
                let rows = parse_ptp_discovery(&apk_rows(&snapshot, &vendor, &|clock| row_key(clock).and_then(|key| timescales.get(&key).copied()))).unwrap_or_default();
                {
                    let mut registry_guard = registry();
                    let at = now_seconds();
                    for mut event in ptp_events(&registry_guard.mqtt_rows, &rows).into_iter().chain(ports.lost(last)) {
                        // Each change goes into the Tap's log, where the console reads it (LOGGING); the XTM (Ward-Beck XTM console) has no
                        // EVENTS module any more (user, 2026-12-13: retire the EVENTS module, its messages to the log).
                        let text = event["text"].as_str().unwrap_or("");
                        match event["kind"].as_str() {
                            Some("gone" | "contested" | "port-lost") => wbs_log::warn("ptp", text),
                            _ => wbs_log::information("ptp", text),
                        }
                        event["t"] = json!(at);
                        registry_guard.mqtt.events.push_back(event);
                    }
                    while registry_guard.mqtt.events.len() > PTP_EVENTS_MAXIMUM {
                        registry_guard.mqtt.events.pop_front();
                    }
                    registry_guard.mqtt_rows = rows;
                    registry_guard.mqtt.messages = counts.total;
                    registry_guard.mqtt.updated = Some(now_seconds());
                    registry_guard.mqtt.fix = apk_fix(&transports.problems, blocked, &executable);
                }
                // The registry lock is free again. This remembers a lock with no page open (node_clock.rs).
                crate::clock_status();
            },
            off,
        );
    }
    let mut registry_guard = registry();
    registry_guard.mqtt.connected = false;
    registry_guard.mqtt.fix = None;
}

/// The unit tests of the watch of the network ports.
#[cfg(test)]
mod tests {
    use super::*;
    use apkaudio_ptp::message::Variant;

    /// Where the system would pick a local only interface, no UDP socket opens, and the reason is told.
    #[test]
    fn no_udp_where_the_system_would_pick_a_local_only_interface() {
        let transports = open_transports_on(Vec::new(), false);
        assert!(transports.udp.is_empty());
        assert!(transports.problems[0].contains("local only"));
        assert!(apk_fix(&transports.problems[..1], false, "tap").is_none());
    }

    /// Runs the real sniffer for WBS_PTP_LIVE_SECONDS (30 with no value) and prints each change of this node's clock
    /// state. It needs a PTPv2 grandmaster on the network and the right to bind ports 319 and 320. It fails when the
    /// node never locked; with WBS_PTP_LIVE_EXPECT_LOST=1 it also fails when the last state is not `lost` (stop the
    /// grandmaster while it runs). Run it with --ignored --nocapture; TEST.md has the steps with linuxptp.
    #[test]
    #[ignore = "needs a PTPv2 grandmaster and ports 319 and 320"]
    fn live_grandmaster_locks_this_node() {
        let seconds = std::env::var("WBS_PTP_LIVE_SECONDS").ok().and_then(|text| text.parse::<u64>().ok()).unwrap_or(30);
        let stop = Arc::new(AtomicBool::new(false));
        let sniffer_stop = stop.clone();
        let sniffer = std::thread::spawn(move || run_ptp_apk(sniffer_stop));
        let (mut states, started) = (Vec::<String>::new(), Instant::now());
        while started.elapsed() < Duration::from_secs(seconds) {
            std::thread::sleep(Duration::from_secs(1));
            let status = crate::clock_status();
            let state = status["state"].as_str().unwrap_or("").to_string();
            if states.last() != Some(&state) {
                println!("{:>3} s: {state}, offset {} nanoseconds, grandmaster {}, message {}", started.elapsed().as_secs(), status["offset_nanoseconds"], status["grandmaster"], status["message"]);
                states.push(state);
            }
        }
        println!("last: {}", crate::clock_status());
        stop.store(true, Ordering::Relaxed);
        let _ = sniffer.join();
        assert!(states.iter().any(|state| state == "locked"), "never locked: {states:?}");
        if std::env::var("WBS_PTP_LIVE_EXPECT_LOST").as_deref() == Ok("1") {
            assert_eq!(states.last().map(String::as_str), Some("lost"), "{states:?}");
        }
    }

    /// Makes the key of a gPTP clock, from its own port `port_number`.
    fn clock(port_number: u16) -> PortKey {
        PortKey { clock_identity: [0, 0x0A, 0x92, 0xFF, 0xFE, 1, 0x56, 0xA3], port_number, domain: 0, variant: Variant::Gptp }
    }

    /// Runs the watch from second `from` to `to`, where each port in `hear` hears the clock each second.
    fn run(watch: &mut PortWatch, start: Instant, from: u64, to: u64, hear: &[&str]) -> Vec<String> {
        (from..to)
            .flat_map(|second| {
                let at = start + Duration::from_secs(second);
                for (port_index, port) in hear.iter().enumerate() {
                    watch.hear(clock(port_index as u16 + 1), port, at);
                }
                watch.lost(at).into_iter().map(|event| event["text"].as_str().unwrap().to_string()).collect::<Vec<_>>()
            })
            .collect()
    }

    #[test]
    fn the_clock_table_and_the_elections_have_a_maximum() {
        let (mut table, mut diagnostics) = (ClockTable::default(), Diagnostics::default());
        for number in 0..PTP_MAXIMUM_CLOCKS as u16 + 50 {
            // An Announce whose sender and grandmaster are new each time.
            let mut payload = vec![0u8; 64];
            (payload[0], payload[1]) = (0x0B, 0x02);
            payload[2..4].copy_from_slice(&64u16.to_be_bytes());
            payload[26..28].copy_from_slice(&number.to_be_bytes());
            payload[59..61].copy_from_slice(&number.to_be_bytes());
            let message = apkaudio_ptp::message::parse(&payload, Variant::V2Udp).unwrap();
            let metadata = apkaudio_ptp::monitor::Meta { source: "10.0.0.1".into(), port: Some(320), interface: "udp".into(), at: Instant::now(), wall: std::time::SystemTime::now() };
            if admit_clock(&table, &PortKey::of(&message)) {
                table.record(&message, &metadata);
            }
            if admit_claim(&diagnostics, &metadata.interface, &message) {
                diagnostics.observe(&message, &metadata);
            }
        }
        assert_eq!(table.clocks.len(), PTP_MAXIMUM_CLOCKS);
        assert_eq!(diagnostics.election.domains.values().map(|election| election.claims.len()).sum::<usize>(), APK_MAXIMUM_CLAIMS);
    }

    #[test]
    fn a_port_that_loses_the_clock_is_told_one_time() {
        let (mut watch, start) = (PortWatch::default(), Instant::now());
        assert!(run(&mut watch, start, 0, 100, &["enp5s0f0", "enp12s0"]).is_empty());
        assert!(run(&mut watch, start, 100, 159, &["enp5s0f0"]).is_empty(), "less than a minute");
        let line = "00-0A-92-FF-FE-01-56-A3 not heard on enp12s0 for a minute (PTPv2 domain 0), still heard on enp5s0f0";
        assert_eq!(run(&mut watch, start, 159, 600, &["enp5s0f0"]), [line]);
        // The path comes back and goes again: one more line.
        assert!(run(&mut watch, start, 600, 610, &["enp5s0f0", "enp12s0"]).is_empty());
        assert_eq!(run(&mut watch, start, 610, 900, &["enp5s0f0"]), [line]);
    }

    #[test]
    fn a_clock_gone_from_both_ports_is_not_a_lost_port() {
        let (mut watch, start) = (PortWatch::default(), Instant::now());
        run(&mut watch, start, 0, 10, &["enp5s0f0", "enp12s0"]);
        assert!(run(&mut watch, start, 10, 200, &[]).is_empty(), "ptp_events tells that the clock is gone");
        assert!(watch.heard.is_empty());
    }
}
