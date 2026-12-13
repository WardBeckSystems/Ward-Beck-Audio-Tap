// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The cold standby: the Tap sends its own SNTP query to each server that the clock can use.
//!
//! The user, 2026-12-09: "this should capture the values here anyway so there is still a cold standby", "it should
//! get it". The Tap asks each server once each `PROBE_EVERY`. A standby NTP-RX then shows what that server gives. The
//! clock's own choice of server does not change.
//!
//! Why a separate file: the SNTP client is one job with its own thread and store. `plugin.rs` starts `probes_loop`;
//! `report()` in lib.rs reads `PROBES`.

use serde_json::{json, Map, Value};
use std::sync::Mutex;
use std::time::Duration;

use crate::nrc::NRC_SERVERS;
use crate::{status, T};

/// The time between two queries to the same server. Why: a standby must stay current with little network load.
const PROBE_EVERY: Duration = Duration::from_secs(120);
/// The seconds from 1900-01-01 (the NTP epoch) to 1970-01-01. Why: NTP time stamps start at 1900.
pub(crate) const NTP_EPOCH: f64 = 2_208_988_800.0;
/// The last answer of each server, by name. Why: `report()` gives them to GET /api/ntp as `probes`.
pub(crate) static PROBES: Mutex<Option<Map<String, Value>>> = Mutex::new(None);

/// Gives each server named in the status (timesyncd's lists, chrony's sources), one time each.
///
/// Why: `probes_loop` asks each server that the clock can use.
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

/// Changes an NTP 64-bit time stamp into Unix seconds. Why: `parse_sntp` calculates offset and delay in Unix time.
fn ts(b: &[u8]) -> f64 {
    let sec = u32::from_be_bytes([b[0], b[1], b[2], b[3]]) as f64;
    let frac = u32::from_be_bytes([b[4], b[5], b[6], b[7]]) as f64 / 4_294_967_296.0;
    sec + frac - NTP_EPOCH
}
/// Changes an NTP 32-bit short format into seconds. Why: the root delay and dispersion use this format.
fn short(b: &[u8]) -> f64 {
    u16::from_be_bytes([b[0], b[1]]) as f64 + u16::from_be_bytes([b[2], b[3]]) as f64 / 65_536.0
}
/// Writes seconds as milliseconds ("+1.234ms"). Why: the standby values use the same words as the clock's status.
fn ms(s: f64, sign: bool) -> String {
    let v = s * 1e3;
    if sign { format!("{v:+.3}ms") } else { format!("{v:.3}ms") }
}

/// Reads an SNTP answer: offset, delay, stratum, root distance and leap, in the words of the clock's status.
///
/// Why: a standby NTP-RX shows the same fields as the active one. `t1` and `t4` are the send and receive times in
/// Unix seconds. A packet that is not a server answer gives `None`.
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

/// Sends one SNTP query to `name` (UDP port 123). Gives the answer, or a `state` that tells what went wrong.
///
/// Why: `probes_loop` uses it for each server. The read times out after `T` (2 s).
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
    q[0] = 0x23; // LI 0, version 4, client mode.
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

/// Runs in the background: it asks each server each 120 s and keeps the last answer of each. It does not return.
///
/// Why: the cold standby must have current values for each server, also when no page is open.
pub fn probes_loop() {
    loop {
        // Always ask the two NRC servers (CLK1 and CLK2 of the M4000 rack), also when the clock's lists do not
        // name them.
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
