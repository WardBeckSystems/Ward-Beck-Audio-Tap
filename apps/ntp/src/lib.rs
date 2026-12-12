// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! NTP status and configuration for the Timing tab (GET /api/ntp).
//!
//! Reads whichever daemon disciplines the system clock: chrony (`chronyc -c tracking`)
//! or systemd-timesyncd (`timedatectl`). Read-only: nothing here changes the clock.

// Plugged into the host: routes, services and start-up (plugin.rs).
pub mod plugin;
pub use plugin::plug;

use serde_json::{json, Map, Value};
use std::collections::VecDeque;
use std::sync::Mutex;
use std::time::Duration;

use wbs_common::run_cmd;

const T: Duration = Duration::from_secs(2);

/// National Research Council Canada: the official Canadian time servers.
pub const NRC_SERVERS: [&str; 2] = ["time.nrc.ca", "time.chu.nrc.ca"];

/// Is this machine taking its time from the NRC?
pub fn uses_nrc(server: &str) -> bool {
    server.to_lowercase().contains("nrc.ca")
}

/// The NRC's servers' addresses (resolved again every ten minutes): chrony names its sources by address, so the NRC
/// is known by these, and by its own network 132.246.0.0/16.
static NRC_ADDRS: Mutex<Option<(std::time::Instant, Vec<(String, Vec<String>)>)>> = Mutex::new(None);

pub fn nrc_addrs() -> Vec<(String, Vec<String>)> {
    use std::net::ToSocketAddrs;
    let mut g = NRC_ADDRS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, v)) = g.as_ref() {
        if at.elapsed() < Duration::from_secs(600) && v.iter().any(|(_, a)| !a.is_empty()) {
            return v.clone();
        }
    }
    let v: Vec<(String, Vec<String>)> = NRC_SERVERS
        .iter()
        .map(|n| {
            let mut a: Vec<String> = format!("{n}:123").to_socket_addrs().map(|it| it.map(|s| s.ip().to_string()).collect()).unwrap_or_default();
            a.dedup();
            (n.to_string(), a)
        })
        .collect();
    *g = Some((std::time::Instant::now(), v.clone()));
    v
}

/// Is this server (a name or an address) the NRC's?
pub fn is_nrc(server: &str, addrs: &[(String, Vec<String>)]) -> bool {
    let s = server.split_whitespace().next().unwrap_or("");
    uses_nrc(server) || s.starts_with("132.246.") || addrs.iter().any(|(_, a)| a.iter().any(|x| x == s))
}

/// The NRC's servers for the report: each name, its addresses, and whether the clock follows it now (the primary:
/// user, 2026-12-12: "the NRC should always be the one with the receipts on the time line ... always the primary").
fn nrc_report(server: &str, addrs: &[(String, Vec<String>)]) -> Value {
    let s = server.split_whitespace().next().unwrap_or("");
    Value::Array(addrs.iter().map(|(n, a)| json!({"name": n, "addresses": a, "primary": server.contains(n.as_str()) || a.iter().any(|x| x == s)})).collect())
}

/// The interface the default route leaves by (where timesyncd's link servers apply).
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

/// How often the TAP wants timesyncd to ask its server (seconds).
pub const POLL_WANT_S: f64 = 45.0;

/// systemd time span ("34min 8s", "45s", "1h 2min", "500ms") in seconds.
pub fn parse_timespan(v: &str) -> Option<f64> {
    let mut total = 0.0;
    let mut any = false;
    for tok in v.split_whitespace() {
        let i = tok.find(|c: char| !(c.is_ascii_digit() || c == '.'))?;
        let n: f64 = tok[..i].parse().ok()?;
        total += n * match &tok[i..] {
            "us" | "usec" => 1e-6,
            "ms" | "msec" => 1e-3,
            "s" | "sec" => 1.0,
            "min" | "m" => 60.0,
            "h" | "hr" => 3600.0,
            "d" => 86400.0,
            _ => return None,
        };
        any = true;
    }
    any.then_some(total)
}

/// The runtime prompt that makes timesyncd poll every 45 s (it needs sudo, so the user runs it).
pub fn poll_fix(max_now: &str) -> Value {
    let want = POLL_WANT_S as u64;
    json!({
        "title": format!("Poll the NTP server every {want} s"),
        "why": format!("timesyncd backs off to {max_now} between polls once the clock is steady, so the NTP log only gets a line that often. \
                        Capping the poll interval at {want} s needs your password, so run this in a terminal."),
        "options": [{"label": "Permanently", "note": "saved as /etc/systemd/timesyncd.conf.d/poll.conf",
            "command": format!("sudo mkdir -p /etc/systemd/timesyncd.conf.d && printf '[Time]\\nPollIntervalMinSec=32\\nPollIntervalMaxSec={want}\\n' | sudo tee /etc/systemd/timesyncd.conf.d/poll.conf && sudo systemctl restart systemd-timesyncd")}],
    })
}

/// The runtime prompt that points NTP at the NRC (it needs sudo, so the user runs it).
pub fn nrc_fix(daemon: &str, iface: Option<&str>) -> Value {
    let servers = NRC_SERVERS.join(" ");
    let mut options = Vec::new();
    if daemon == "chrony" {
        // prefer: chrony follows the NRC whenever it answers, the other servers only stand in for it
        options.push(json!({"label": "This session only", "note": "until chrony restarts",
            "command": NRC_SERVERS.iter().map(|s| format!("sudo chronyc add server {s} iburst prefer")).collect::<Vec<_>>().join(" && ")}));
        options.push(json!({"label": "Permanently", "note": "saved as /etc/chrony/sources.d/nrc.sources (NRC preferred)",
            "command": format!("printf 'server %s iburst prefer\\n' {servers} | sudo tee /etc/chrony/sources.d/nrc.sources && sudo systemctl restart chrony")}));
    } else {
        if let Some(i) = iface {
            options.push(json!({"label": "This session only", "note": format!("link servers on {i}, gone at the next reboot"),
                "command": format!("sudo timedatectl ntp-servers {i} {servers}")}));
        }
        options.push(json!({"label": "Permanently", "note": "saved as /etc/systemd/timesyncd.conf.d/nrc.conf",
            "command": format!("sudo mkdir -p /etc/systemd/timesyncd.conf.d && printf '[Time]\\nNTP={servers}\\n' | sudo tee /etc/systemd/timesyncd.conf.d/nrc.conf && sudo systemctl restart systemd-timesyncd")}));
    }
    json!({
        "title": "Make the NRC the primary",
        "why": format!("Canada's official time comes from the National Research Council ({}): the clock should follow it, \
                        the other servers only stand in. Changing the NTP servers needs your password, so run one of these in a terminal.", NRC_SERVERS.join(", ")),
        "options": options,
    })
}

/// `Key=Value` lines (timedatectl show / show-timesync) into a map.
pub fn parse_kv(text: &str) -> Map<String, Value> {
    text.lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.trim().to_string(), json!(v.trim())))
        .collect()
}

/// `Name: value` lines (timedatectl timesync-status) into a map, keys lower_snake.
pub fn parse_colon(text: &str) -> Map<String, Value> {
    text.lines()
        .filter_map(|l| l.split_once(": "))
        .map(|(k, v)| (k.trim().to_lowercase().replace(' ', "_"), json!(v.trim())))
        .collect()
}

/// The lines a config file actually sets: no comments, no blanks.
pub fn active_lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty() && !l.starts_with('#') && !l.starts_with(';'))
        .map(String::from)
        .collect()
}

/// Every config file for the daemon (main file, then drop-ins in name order).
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

/// chronyc -c tracking (CSV) into the status fields.
pub fn parse_chrony_tracking(csv: &str) -> Map<String, Value> {
    let f: Vec<&str> = csv.trim().split(',').collect();
    let mut m = Map::new();
    if f.len() < 14 {
        return m;
    }
    let secs = |s: &str| s.parse::<f64>().ok();
    let us = |s: &str| secs(s).map(|v| format!("{:+.0}us", v * 1e6));
    m.insert("server".into(), json!(f[1]));
    m.insert("server_name".into(), json!(f[1])); // the source chrony follows, as its sources list names it
    m.insert("stratum".into(), json!(f[2]));
    m.insert("ref_time".into(), json!(f[3])); // changes on every update the server sends
    m.insert("offset".into(), json!(us(f[4])));
    m.insert("jitter".into(), json!(us(f[6])));
    m.insert("frequency".into(), json!(format!("{}ppm", f[7])));
    m.insert("root_distance".into(), json!(secs(f[10]).zip(secs(f[11])).map(|(d, e)| format!("{:.3}ms", (d / 2.0 + e) * 1e3))));
    m.insert("poll_interval".into(), json!(format!("{}s", f[12])));
    m.insert("leap".into(), json!(f[13].to_lowercase()));
    m
}

// ---------------------------------------------------------------------------
// Receipts: every NTP answer the clock took, as the TAP saw it
// ---------------------------------------------------------------------------

const RECEIPTS_MAX: usize = 200;
const RECEIPT_EVERY: Duration = Duration::from_secs(10);
static RECEIPTS: Mutex<VecDeque<Value>> = Mutex::new(VecDeque::new());

/// What changes when a new answer arrives: timesyncd's packet count, chrony's reference time.
pub fn receipt_key(st: &Value) -> Option<String> {
    let s = st.get("status")?;
    let k = s.get("packets").or_else(|| s.get("ref_time"))?;
    let k = match k { Value::String(v) => v.clone(), Value::Null => return None, v => v.to_string() };
    Some(format!("{}|{}", s.get("server").and_then(Value::as_str).unwrap_or(""), k))
}

/// The receipt for a status: when, from whom, and what the clock made of it.
pub fn receipt_of(st: &Value, t: f64, first: bool) -> Value {
    let s = &st["status"];
    let g = |k: &str| s.get(k).cloned().unwrap_or(Value::Null);
    json!({
        "t": t, "first": first, "server": g("server"), "stratum": g("stratum"),
        "offset": g("offset"), "delay": g("delay"), "jitter": g("jitter"),
        "poll": g("poll_interval"), "packets": g("packets"), "synchronized": st["synchronized"],
    })
}

/// Background: watch the NTP daemon and log each answer it takes (the Timing tab's NTP log).
pub fn receipts_loop() {
    let mut last: Option<String> = None;
    loop {
        let st = status();
        if let Some(key) = receipt_key(&st) {
            if last.as_deref() != Some(key.as_str()) {
                let r = receipt_of(&st, wbs_common::now_f64(), last.is_none());
                wbs_log::info(
                    "ntp",
                    &format!(
                        "{} {} offset {} delay {} (stratum {})",
                        if last.is_none() { "last answer" } else { "answer" },
                        r["server"].as_str().unwrap_or("?"),
                        r["offset"].as_str().unwrap_or("?"),
                        r["delay"].as_str().unwrap_or("?"),
                        r["stratum"].as_str().unwrap_or("?")
                    ),
                );
                let mut q = RECEIPTS.lock().unwrap_or_else(|e| e.into_inner());
                q.push_back(r);
                while q.len() > RECEIPTS_MAX {
                    q.pop_front();
                }
                last = Some(key);
            }
        }
        std::thread::sleep(RECEIPT_EVERY);
    }
}

// ── cold standby (user, 2026-12-09: "this should capture the values here anyway so there is still a cold standby",
//    "it should get it"): every server the clock could use is asked by the TAP itself, one SNTP query each every
//    PROBE_EVERY, so a standby NTP-RX shows what that server would give. The clock's own choice is not touched.

const PROBE_EVERY: Duration = Duration::from_secs(120);
const NTP_EPOCH: f64 = 2_208_988_800.0;
static PROBES: Mutex<Option<Map<String, Value>>> = Mutex::new(None);

/// Every server named in the status (timesyncd's lists, chrony's sources), once each.
pub fn server_names(st: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(m) = st["servers"].as_object() {
        for v in m.values() {
            for s in v.as_array().into_iter().flatten().filter_map(Value::as_str) {
                if !s.is_empty() && !out.iter().any(|o| o == s) {
                    out.push(s.to_string());
                }
            }
        }
    }
    out
}

fn ts(b: &[u8]) -> f64 {
    let sec = u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as f64;
    let frac = u32::from_be_bytes([b[4], b[5], b[6], b[7]]) as f64 / 4_294_967_296.0;
    sec + frac - NTP_EPOCH
}
fn short(b: &[u8]) -> f64 {
    u16::from_be_bytes([b[0], b[1]]) as f64 + u16::from_be_bytes([b[2], b[3]]) as f64 / 65_536.0
}
fn ms(s: f64, sign: bool) -> String {
    let v = s * 1e3;
    if sign { format!("{v:+.3}ms") } else { format!("{v:.3}ms") }
}

/// What an SNTP answer says, as the clock's own status words it (offset, delay, stratum, root distance, leap).
pub fn parse_sntp(r: &[u8], t1: f64, t4: f64) -> Option<Value> {
    if r.len() < 48 || r[0] & 7 != 4 {
        return None;
    }
    let (t2, t3) = (ts(&r[32..40]), ts(&r[40..48]));
    let stratum = r[1];
    if stratum == 0 {
        return Some(json!({"state": "kiss-o'-death", "refid": String::from_utf8_lossy(&r[12..16]).trim_end_matches('\0').to_string()}));
    }
    let offset = ((t2 - t1) + (t3 - t4)) / 2.0;
    let delay = (t4 - t1) - (t3 - t2);
    let (root_delay, root_disp) = (short(&r[4..8]), short(&r[8..12]));
    let refid = if stratum == 1 {
        String::from_utf8_lossy(&r[12..16]).trim_end_matches('\0').to_string()
    } else {
        format!("{}.{}.{}.{}", r[12], r[13], r[14], r[15])
    };
    Some(json!({
        "state": "standby",
        "stratum": stratum.to_string(),
        "offset": ms(offset, true),
        "delay": ms(delay, false),
        "root_distance": ms(root_delay / 2.0 + root_disp, false),
        "leap": match r[0] >> 6 { 0 => "normal", 1 => "+1 s", 2 => "-1 s", _ => "unsynced" },
        "refid": refid,
    }))
}

/// One SNTP query to `name` (port 123): its answer, or what went wrong.
pub fn probe(name: &str) -> Value {
    use std::net::{ToSocketAddrs, UdpSocket};
    let host = name.split(" (").next().unwrap_or(name).trim();
    let addr = match (host, 123).to_socket_addrs().ok().and_then(|mut a| a.find(|x| x.is_ipv4())) {
        Some(a) => a,
        None => return json!({"state": "no address"}),
    };
    let sock = match UdpSocket::bind("0.0.0.0:0") {
        Ok(s) => s,
        Err(_) => return json!({"state": "no socket"}),
    };
    let _ = sock.set_read_timeout(Some(T));
    let mut q = [0u8; 48];
    q[0] = 0x23; // LI 0, version 4, client
    let t1 = wbs_common::now_f64();
    let n = t1 + NTP_EPOCH;
    q[40..44].copy_from_slice(&(n as u32).to_be_bytes());
    q[44..48].copy_from_slice(&(((n.fract()) * 4_294_967_296.0) as u32).to_be_bytes());
    if sock.send_to(&q, addr).is_err() {
        return json!({"state": "unreachable", "address": addr.ip().to_string()});
    }
    let mut r = [0u8; 68];
    match sock.recv_from(&mut r) {
        Ok((len, _)) => {
            let t4 = wbs_common::now_f64();
            let mut v = parse_sntp(&r[..len], t1, t4).unwrap_or_else(|| json!({"state": "bad answer"}));
            v["address"] = json!(addr.ip().to_string());
            v["t"] = json!(t4);
            v
        }
        Err(_) => json!({"state": "no answer", "address": addr.ip().to_string()}),
    }
}

/// Ask every server now and then (cold standby), keep the last answer of each.
pub fn probes_loop() {
    loop {
        // the NRC's two servers always (CLK1 / CLK2 of the M4000 rack), whatever the clock's lists say
        let mut names = server_names(&status());
        for n in NRC_SERVERS {
            if !names.iter().any(|x| x == n) {
                names.push(n.to_string());
            }
        }
        for name in names {
            let v = probe(&name);
            if let Some(err) = v["state"].as_str().filter(|s| *s != "standby") {
                wbs_log::info("ntp", &format!("standby {name}: {err}"));
            }
            PROBES.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Map::new).insert(name, v);
        }
        std::thread::sleep(PROBE_EVERY);
    }
}

/// GET /api/ntp: the status, the receipts log (newest first) and each server's standby answer.
pub fn report() -> Value {
    let mut st = status();
    let q = RECEIPTS.lock().unwrap_or_else(|e| e.into_inner());
    let p = PROBES.lock().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default();
    if let Some(o) = st.as_object_mut() {
        o.insert("receipts".into(), Value::Array(q.iter().rev().cloned().collect()));
        o.insert("probes".into(), Value::Object(p));
    }
    st
}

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
    // "34min 8s (min: 32s; max 34min 8s)" -> "34min 8s": the limits are shown once, under config.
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
    // NRC first; then a poll interval that lets the log see a receipt every 45 s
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
            // the name the clock asked for (the IP above is what it resolved to): the XTM lights that server's NTP-RX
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

#[cfg(test)]
mod tests {
    use super::*;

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
        // chrony names its sources by address: the NRC's network, or an address its names resolve to
        let a = vec![("time.nrc.ca".to_string(), vec!["10.0.0.9".to_string()])];
        assert!(is_nrc("132.246.11.237", &a) && is_nrc("10.0.0.9", &a) && !is_nrc("173.206.97.100", &a));
        assert_eq!(nrc_report("10.0.0.9", &a)[0]["primary"], true);
    }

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

    #[test]
    fn chrony_tracking_csv_parses() {
        let t = parse_chrony_tracking("A9FEA9FE,169.254.169.254,3,1700000000.1,-0.000012,0.000001,0.000020,-2.5,0.0,0.01,0.001,0.0005,64.0,Normal");
        assert_eq!(t["server"], "169.254.169.254");
        assert_eq!(t["offset"], "-12us");
        assert_eq!(t["leap"], "normal");
    }
}

#[cfg(test)]
mod live {
    /// cargo test -p wbs-ntp -- --ignored: one real SNTP query (needs the network)
    #[test]
    #[ignore]
    fn a_server_answers() {
        let v = super::probe("time.nrc.ca");
        println!("{v}");
        assert_eq!(v["state"], "standby");
    }
}
