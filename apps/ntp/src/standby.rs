// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The cold standby: the Tap sends its own SNTP (Simple Network Time Protocol) query to each server that the clock can use.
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
use crate::{status, COMMAND_TIMEOUT};

/// The time between two queries to the same server. Why: a standby must stay current with little network load.
const PROBE_EVERY: Duration = Duration::from_secs(120);
/// The seconds from 1900-01-01 (the NTP (Network Time Protocol) epoch) to 1970-01-01. Why: NTP time stamps start at 1900.
pub(crate) const NTP_EPOCH: f64 = 2_208_988_800.0;
/// The last answer of each server, by name. Why: `report()` gives them to GET /api/ntp as `probes`.
pub(crate) static PROBES: Mutex<Option<Map<String, Value>>> = Mutex::new(None);

/// The failed probes in a row of each server, by name. Why: source.rs says that network time is lost after three.
static FAILED: Mutex<Option<Map<String, Value>>> = Mutex::new(None);

/// Notes the answer of one probe, and gives the failed probes in a row of that server. An answer with the state
/// "standby" is a good one.
pub(crate) fn note_probe(name: &str, answer: &Value) -> u64 {
    let mut failed = FAILED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let counts = failed.get_or_insert_with(Map::new);
    let count = if answer["state"] == "standby" { 0 } else { counts.get(name).and_then(Value::as_u64).unwrap_or(0) + 1 };
    counts.insert(name.to_string(), json!(count));
    count
}

/// Gives the failed probes in a row of the server whose name starts `server` or holds it; 0 when it was never asked.
///
/// Why: the status names a server by its name, by its address, or as "address (name)".
pub(crate) fn failed_in_a_row(server: &str) -> u32 {
    if server.is_empty() {
        return 0;
    }
    let failed = FAILED.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let found = failed.as_ref().and_then(|counts| counts.iter().find(|(name, _)| name.contains(server) || server.contains(name.as_str())).and_then(|(_, count)| count.as_u64()));
    found.unwrap_or(0) as u32
}

/// Gives each server named in the status (timesyncd's lists, chrony's sources), one time each.
///
/// Why: `probes_loop` asks each server that the clock can use.
pub fn server_names(daemon_status: &Value) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    if let Some(servers) = daemon_status["servers"].as_object() {
        for list in servers.values() {
            for server in list.as_array().into_iter().flatten().filter_map(Value::as_str) {
                if !server.is_empty() && !out.iter().any(|known| known == server) {
                    out.push(server.to_string());
                }
            }
        }
    }
    out
}

/// Changes an NTP 64-bit time stamp into Unix seconds. Why: `parse_sntp` calculates offset and delay in Unix time.
fn timestamp_seconds(bytes: &[u8]) -> f64 {
    let seconds = u32::from_be_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) as f64;
    let fraction = u32::from_be_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as f64 / 4_294_967_296.0;
    seconds + fraction - NTP_EPOCH
}
/// Changes an NTP 32-bit short format into seconds. Why: the root delay and dispersion use this format.
fn short(bytes: &[u8]) -> f64 {
    u16::from_be_bytes([bytes[0], bytes[1]]) as f64 + u16::from_be_bytes([bytes[2], bytes[3]]) as f64 / 65_536.0
}
/// Writes seconds as milliseconds ("+1.234ms"). Why: the standby values use the same words as the clock's status.
fn milliseconds_text(seconds: f64, sign: bool) -> String {
    let milliseconds = seconds * 1e3;
    if sign { format!("{milliseconds:+.3}ms") } else { format!("{milliseconds:.3}ms") }
}

/// Reads an SNTP answer: offset, delay, stratum, root distance and leap, in the words of the clock's status.
///
/// Why: a standby NTP-RX shows the same fields as the active one. `send_time` and `receive_time` are the send and receive times in
/// Unix seconds. A packet that is not a server answer gives `None`.
pub fn parse_sntp(packet: &[u8], send_time: f64, receive_time: f64) -> Option<Value> {
    if packet.len() < 48 || packet[0] & 7 != 4 {
        return None;
    }
    let (server_receive_time, server_transmit_time) = (timestamp_seconds(&packet[32..40]), timestamp_seconds(&packet[40..48]));
    let stratum = packet[1];
    if stratum == 0 {
        return Some(json!({"state": "kiss-o'-death", "refid": String::from_utf8_lossy(&packet[12..16]).trim_end_matches('\0').to_string()}));
    }
    let offset = ((server_receive_time - send_time) + (server_transmit_time - receive_time)) / 2.0;
    let delay = (receive_time - send_time) - (server_transmit_time - server_receive_time);
    let (root_delay, root_dispersion) = (short(&packet[4..8]), short(&packet[8..12]));
    let refid = if stratum == 1 {
        String::from_utf8_lossy(&packet[12..16]).trim_end_matches('\0').to_string()
    } else {
        format!("{}.{}.{}.{}", packet[12], packet[13], packet[14], packet[15])
    };
    Some(json!({
        "state": "standby",
        "stratum": stratum.to_string(),
        "offset": milliseconds_text(offset, true),
        "delay": milliseconds_text(delay, false),
        "root_distance": milliseconds_text(root_delay / 2.0 + root_dispersion, false),
        "leap": match packet[0] >> 6 { 0 => "normal", 1 => "+1 s", 2 => "-1 s", _ => "unsynced" },
        "refid": refid,
    }))
}

/// Tells if `packet` answers `query`: its origin time is the transmit time of the query. Why: anybody can send a packet
/// with the address of the server, but not with the time that only the server was told.
fn answers(query: &[u8; 48], packet: &[u8]) -> bool {
    packet.get(24..32) == Some(&query[40..48])
}

/// Sends one SNTP query to `name` (UDP (User Datagram Protocol) port 123). Gives the answer, or a `state` that tells what went wrong.
///
/// Why: `probes_loop` uses it for each server. The read times out after `COMMAND_TIMEOUT` (2 seconds).
pub fn probe(name: &str) -> Value {
    use std::net::{ToSocketAddrs, UdpSocket};
    let host = name.split(" (").next().unwrap_or(name).trim();
    let address = match (host, 123).to_socket_addrs().ok().and_then(|mut addresses| addresses.find(|candidate| candidate.is_ipv4())) {
        Some(found) => found,
        None => return json!({"state": "no address"}),
    };
    let socket = match UdpSocket::bind("0.0.0.0:0") {
        Ok(bound) => bound,
        Err(_) => return json!({"state": "no socket"}),
    };
    let _ = socket.set_read_timeout(Some(COMMAND_TIMEOUT));
    let mut query = [0u8; 48];
    query[0] = 0x23; // LI 0, version 4, client mode.
    let send_time = wbs_common::now_seconds();
    let ntp_time = send_time + NTP_EPOCH;
    query[40..44].copy_from_slice(&(ntp_time as u32).to_be_bytes());
    query[44..48].copy_from_slice(&(((ntp_time.fract()) * 4_294_967_296.0) as u32).to_be_bytes());
    // Connected: only the server that was asked can answer.
    if socket.connect(address).and_then(|()| socket.send(&query)).is_err() {
        return json!({"state": "unreachable", "address": address.ip().to_string()});
    }
    let mut answer_bytes = [0u8; 68];
    match socket.recv(&mut answer_bytes) {
        Ok(length) => {
            let receive_time = wbs_common::now_seconds();
            let packet = &answer_bytes[..length];
            let parsed = if answers(&query, packet) { parse_sntp(packet, send_time, receive_time) } else { None };
            let mut answer = parsed.unwrap_or_else(|| json!({"state": "bad answer"}));
            answer["address"] = json!(address.ip().to_string());
            answer["t"] = json!(receive_time);
            answer
        }
        Err(_) => json!({"state": "no answer", "address": address.ip().to_string()}),
    }
}

/// Runs in the background: it asks each server each 120 s and keeps the last answer of each. It does not return.
///
/// Why: the cold standby must have current values for each server, also when no page is open.
pub fn probes_loop() {
    loop {
        // Always ask the two NRC (National Research Council Canada time service) servers (CLK1 and CLK2 of the M4000 rack), also when the clock's lists do not
        // name them.
        let mut names = server_names(&status());
        for server in NRC_SERVERS {
            if !names.iter().any(|known| known == server) {
                names.push(server.to_string());
            }
        }
        for name in names {
            let answer = probe(&name);
            note_probe(&name, &answer);
            if let Some(problem) = answer["state"].as_str().filter(|state| *state != "standby") {
                wbs_log::information("ntp", &format!("standby {name}: {problem}"));
            }
            PROBES.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).get_or_insert_with(Map::new).insert(name, answer);
        }
        std::thread::sleep(PROBE_EVERY);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_answer_to_the_query_is_taken() {
        let mut query = [0u8; 48];
        query[40..48].copy_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        let mut packet = [0u8; 48];
        assert!(!answers(&query, &packet));
        packet[24..32].copy_from_slice(&query[40..48]);
        assert!(answers(&query, &packet));
        assert!(!answers(&query, &packet[..30]));
    }
}
