// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The passive PTP source: a read-only MQTT subscription to the discovery topic of apk-ptp (AOIP_PTP_MODE=mqtt).
//!
//! Why a separate file: the MQTT client is one job. It has its own small MQTT 3.1.1 framing, so that the Tap needs
//! no MQTT library. lib.rs starts `run_ptp_mqtt`.

use crate::ptp_rows::parse_ptp_discovery;
use crate::registry::registry;
use crate::{be16, config, py};
use serde_json::Value;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wbs_common::now_f64;

/// Encodes an MQTT string (a 2-byte length, then the bytes). Why: CONNECT and SUBSCRIBE.
pub(crate) fn mqtt_str(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut v = (b.len() as u16).to_be_bytes().to_vec();
    v.extend_from_slice(b);
    v
}

/// Makes an MQTT packet: the type byte, the remaining length (variable length), the body.
///
/// Why: the client sends CONNECT, SUBSCRIBE and PINGREQ without an MQTT library.
pub(crate) fn mqtt_packet(ptype: u8, body: &[u8]) -> Vec<u8> {
    let mut n = body.len();
    let mut out = vec![ptype];
    loop {
        let d = (n % 128) as u8;
        n /= 128;
        out.push(d | if n != 0 { 0x80 } else { 0 });
        if n == 0 {
            break;
        }
    }
    out.extend_from_slice(body);
    out
}

/// An MQTT read error: a timeout before a packet, or a failure. Why: the session continues after a timeout only.
enum MqttErr {
    Timeout,
    Fail(String),
}

/// Makes Timeout from a socket timeout, else Fail with the OS error. Why: `?` on the socket reads.
impl From<io::Error> for MqttErr {
    fn from(e: io::Error) -> Self {
        if py::is_timeout(&e) { MqttErr::Timeout } else { MqttErr::Fail(py::os_error(&e)) }
    }
}

/// Reads one MQTT packet: (type byte, body). A timeout before the first byte gives Timeout. When a packet has
/// started, the function reads it to the end.
///
/// Why: the session loop must check the stop flag between packets, but must not cut a packet.
fn mqtt_read(sock: &mut TcpStream, stop: &AtomicBool) -> Result<(u8, Vec<u8>), MqttErr> {
    /// Reads exactly `k` bytes. Why: each part of the packet has a known length.
    fn need(sock: &mut TcpStream, k: usize, started: bool, stop: &AtomicBool) -> Result<Vec<u8>, MqttErr> {
        let mut buf = vec![0u8; k];
        let mut got = 0;
        while got < k {
            match sock.read(&mut buf[got..]) {
                Ok(0) => return Err(MqttErr::Fail("broker closed the connection".into())),
                Ok(n) => got += n,
                Err(e) if py::is_timeout(&e) => {
                    if !started && got == 0 {
                        return Err(MqttErr::Timeout);
                    }
                    if stop.load(Ordering::Relaxed) {
                        return Err(MqttErr::Fail("stopped".into()));
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e.into()),
            }
        }
        Ok(buf)
    }
    let head = need(sock, 1, false, stop)?[0];
    let (mut mult, mut length) = (1usize, 0usize);
    loop {
        let d = need(sock, 1, true, stop)?[0];
        length += (d & 0x7F) as usize * mult;
        if d & 0x80 == 0 {
            break;
        }
        mult *= 128;
        if mult > 128 * 128 * 128 * 128 {
            return Err(MqttErr::Fail("malformed remaining length".into()));
        }
    }
    let body = if length > 0 { need(sock, length, true, stop)? } else { vec![] };
    Ok((head, body))
}

/// Connects to the broker (5 s timeout for each address). Gives the last error. Why: `mqtt_session`.
fn mqtt_connect(host: &str, port: u16) -> Result<TcpStream, String> {
    let addrs: Vec<SocketAddr> = (host, port).to_socket_addrs().map_err(|e| py::os_error(&e))?.collect();
    let mut last = "getaddrinfo returns an empty list".to_string();
    for a in addrs {
        match TcpStream::connect_timeout(&a, Duration::from_secs(5)) {
            Ok(s) => return Ok(s),
            Err(e) => last = py::os_error(&e),
        }
    }
    Err(last)
}

/// Runs one MQTT session: CONNECT, SUBSCRIBE to the topic, then reads each PUBLISH into the registry until the stop
/// or an error. Sends PINGREQ each 30 s.
///
/// Why: the passive PTP source. A successful connect sets `backoff` back to 1 s.
fn mqtt_session(stop: &AtomicBool, backoff: &mut f64) -> Result<(), String> {
    let cfg = config();
    let mut sock = mqtt_connect(&cfg.mqtt_host, cfg.mqtt_port)?;
    let io_err = |e: io::Error| py::os_error(&e);
    sock.set_read_timeout(Some(Duration::from_secs(5))).map_err(io_err)?;
    sock.set_write_timeout(Some(Duration::from_secs(5))).map_err(io_err)?;
    let cid = format!("wbs-aoip-ptp-{}", std::process::id());
    let mut body = mqtt_str("MQTT");
    body.extend_from_slice(&[4, 0x02]);
    body.extend_from_slice(&60u16.to_be_bytes());
    body.extend(mqtt_str(&cid));
    sock.write_all(&mqtt_packet(0x10, &body)).map_err(io_err)?; // CONNECT with a clean session.
    let (head, ack) = match mqtt_read(&mut sock, stop) {
        Ok(p) => p,
        Err(MqttErr::Timeout) => return Err("timed out".into()),
        Err(MqttErr::Fail(s)) => return Err(s),
    };
    if head >> 4 != 2 || ack.len() < 2 || ack[1] != 0 {
        let code = if ack.len() > 1 { ack[1].to_string() } else { "?".into() };
        return Err(format!("CONNACK refused ({code})"));
    }
    let mut sub = 1u16.to_be_bytes().to_vec();
    sub.extend(mqtt_str(&cfg.ptp_topic));
    sub.push(0);
    sock.write_all(&mqtt_packet(0x82, &sub)).map_err(io_err)?;
    {
        let mut r = registry();
        r.mqtt.connected = true;
        r.mqtt.error = None;
    }
    *backoff = 1.0;
    let mut last_ping = Instant::now();
    sock.set_read_timeout(Some(Duration::from_secs(1))).map_err(io_err)?;
    while !stop.load(Ordering::Relaxed) {
        if last_ping.elapsed() > Duration::from_secs(30) {
            sock.write_all(b"\xc0\x00").map_err(io_err)?; // PINGREQ.
            last_ping = Instant::now();
        }
        let (head, body) = match mqtt_read(&mut sock, stop) {
            Ok(p) => p,
            Err(MqttErr::Timeout) => continue,
            Err(MqttErr::Fail(s)) => return Err(s),
        };
        if head >> 4 != 3 {
            continue; // Only a PUBLISH is used.
        }
        if body.len() < 2 {
            return Err("unpack requires a buffer of 2 bytes".into());
        }
        let tlen = be16(&body, 0) as usize;
        let off = 2 + tlen + if (head >> 1) & 3 != 0 { 2 } else { 0 };
        let payload = body.get(off..).unwrap_or(&[]);
        let rows = match std::str::from_utf8(payload)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(t).ok())
            .and_then(|v| parse_ptp_discovery(&v).ok())
        {
            Some(r) => r,
            None => continue,
        };
        let mut r = registry();
        r.mqtt_rows = rows;
        r.mqtt.messages += 1;
        r.mqtt.updated = Some(now_f64());
    }
    Ok(())
}

/// Subscribes to the topic (QoS 0, read-only) and keeps the newest retained discovery list. Connects again after an
/// error, with a backoff of 1 s to 30 s.
///
/// Why: the PTP source of AOIP_PTP_MODE=mqtt. `start` runs it in its own thread.
pub(crate) fn run_ptp_mqtt(stop: Arc<AtomicBool>) {
    let cfg = config();
    let mut backoff = 1.0f64;
    while !stop.load(Ordering::Relaxed) {
        if let Err(e) = mqtt_session(&stop, &mut backoff) {
            let mut r = registry();
            r.mqtt.connected = false;
            r.mqtt.error = Some(format!("MQTT {}:{} {}: {}", cfg.mqtt_host, cfg.mqtt_port, cfg.ptp_topic, e));
        }
        py::wait(&stop, backoff);
        backoff = (backoff * 2.0).min(30.0);
    }
}
