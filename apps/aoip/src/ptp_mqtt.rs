// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The passive PTP (Precision Time Protocol) source: a read-only MQTT (Message Queuing Telemetry Transport) subscription to the discovery topic of apk-ptp (AOIP_PTP_MODE=mqtt).
//!
//! Why a separate file: the MQTT client is one job. It has its own small MQTT 3.1.1 framing, so that the Tap needs
//! no MQTT library. lib.rs starts `run_ptp_mqtt`.

use crate::ptp_rows::parse_ptp_discovery;
use crate::registry::registry;
use crate::{big_endian_unsigned_16, configuration, PTP_MAXIMUM_CLOCKS};
use serde_json::Value;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};
use wbs_common::now_seconds;

/// Encodes an MQTT string (a 2-byte length, then the bytes). Why: CONNECT and SUBSCRIBE.
pub(crate) fn mqtt_string(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut encoded = (bytes.len() as u16).to_be_bytes().to_vec();
    encoded.extend_from_slice(bytes);
    encoded
}

/// Makes an MQTT packet: the type byte, the remaining length (variable length), the body.
///
/// Why: the client sends CONNECT, SUBSCRIBE and PINGREQ without an MQTT library.
pub(crate) fn mqtt_packet(packet_type: u8, body: &[u8]) -> Vec<u8> {
    let mut remaining = body.len();
    let mut out = vec![packet_type];
    loop {
        let digit = (remaining % 128) as u8;
        remaining /= 128;
        out.push(digit | if remaining != 0 { 0x80 } else { 0 });
        if remaining == 0 {
            break;
        }
    }
    out.extend_from_slice(body);
    out
}

/// An MQTT read error: a timeout before a packet, or a failure. Why: the session continues after a timeout only.
enum MqttError {
    Timeout,
    Fail(String),
}

/// Makes Timeout from a socket timeout, else Fail with the OS error. Why: `?` on the socket reads.
impl From<io::Error> for MqttError {
    fn from(error: io::Error) -> Self {
        if wbs_sys::is_timeout(&error) { MqttError::Timeout } else { MqttError::Fail(error.to_string()) }
    }
}

/// The longest MQTT (Message Queuing Telemetry Transport) packet that the Tap takes from the broker: 4 mebibytes.
/// Why: the length comes from the broker and the Tap makes the space before the bytes arrive; the protocol allows 256
/// mebibytes.
const LONGEST_PACKET: usize = 4 << 20;

/// Reads one MQTT packet: (type byte, body). A timeout before the first byte gives Timeout. When a packet has
/// started, the function reads it to the end.
///
/// Why: the session loop must check the stop flag between packets, but must not cut a packet.
fn mqtt_read(socket: &mut TcpStream, stop: &AtomicBool) -> Result<(u8, Vec<u8>), MqttError> {
    /// Reads exactly `k` bytes. Why: each part of the packet has a known length.
    fn need(socket: &mut TcpStream, byte_count: usize, started: bool, stop: &AtomicBool) -> Result<Vec<u8>, MqttError> {
        let mut buffer = vec![0u8; byte_count];
        let mut got = 0;
        while got < byte_count {
            match socket.read(&mut buffer[got..]) {
                Ok(0) => return Err(MqttError::Fail("broker closed the connection".into())),
                Ok(read_count) => got += read_count,
                Err(error) if wbs_sys::is_timeout(&error) => {
                    if !started && got == 0 {
                        return Err(MqttError::Timeout);
                    }
                    if stop.load(Ordering::Relaxed) {
                        return Err(MqttError::Fail("stopped".into()));
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error.into()),
            }
        }
        Ok(buffer)
    }
    let head = need(socket, 1, false, stop)?[0];
    let (mut multiplier, mut length) = (1usize, 0usize);
    loop {
        let digit = need(socket, 1, true, stop)?[0];
        length += (digit & 0x7F) as usize * multiplier;
        if digit & 0x80 == 0 {
            break;
        }
        multiplier *= 128;
        if multiplier > 128 * 128 * 128 * 128 {
            return Err(MqttError::Fail("malformed remaining length".into()));
        }
    }
    if length > LONGEST_PACKET {
        return Err(MqttError::Fail(format!("a packet of {length} bytes is too long")));
    }
    let body = if length > 0 { need(socket, length, true, stop)? } else { vec![] };
    Ok((head, body))
}

/// Connects to the broker (5 s timeout for each address). Gives the last error. Why: `mqtt_session`.
fn mqtt_connect(host: &str, port: u16) -> Result<TcpStream, String> {
    let addresses: Vec<SocketAddr> = (host, port).to_socket_addrs().map_err(|error| error.to_string())?.collect();
    let mut last = "getaddrinfo returns an empty list".to_string();
    for address in addresses {
        match TcpStream::connect_timeout(&address, Duration::from_secs(5)) {
            Ok(stream) => return Ok(stream),
            Err(error) => last = error.to_string(),
        }
    }
    Err(last)
}

/// Runs one MQTT session: CONNECT, SUBSCRIBE to the topic, then reads each PUBLISH into the registry until the stop
/// or an error. Sends PINGREQ each 30 s.
///
/// Why: the passive PTP source. A successful connect sets `backoff` back to 1 s.
fn mqtt_session(stop: &AtomicBool, backoff: &mut f64) -> Result<(), String> {
    let configuration_now = configuration();
    let mut socket = mqtt_connect(&configuration_now.mqtt_host, configuration_now.mqtt_port)?;
    let io_error = |error: io::Error| error.to_string();
    socket.set_read_timeout(Some(Duration::from_secs(5))).map_err(io_error)?;
    socket.set_write_timeout(Some(Duration::from_secs(5))).map_err(io_error)?;
    let client_identifier = format!("wbs-aoip-ptp-{}", std::process::id());
    let mut body = mqtt_string("MQTT");
    body.extend_from_slice(&[4, 0x02]);
    body.extend_from_slice(&60u16.to_be_bytes());
    body.extend(mqtt_string(&client_identifier));
    socket.write_all(&mqtt_packet(0x10, &body)).map_err(io_error)?; // CONNECT with a clean session.
    let (head, acknowledgement) = match mqtt_read(&mut socket, stop) {
        Ok(packet) => packet,
        Err(MqttError::Timeout) => return Err("timed out".into()),
        Err(MqttError::Fail(reason)) => return Err(reason),
    };
    if head >> 4 != 2 || acknowledgement.len() < 2 || acknowledgement[1] != 0 {
        let code = if acknowledgement.len() > 1 { acknowledgement[1].to_string() } else { "?".into() };
        return Err(format!("CONNACK refused ({code})"));
    }
    let mut subscribe = 1u16.to_be_bytes().to_vec();
    subscribe.extend(mqtt_string(&configuration_now.ptp_topic));
    subscribe.push(0);
    socket.write_all(&mqtt_packet(0x82, &subscribe)).map_err(io_error)?;
    {
        let mut registry_guard = registry();
        registry_guard.mqtt.connected = true;
        registry_guard.mqtt.error = None;
    }
    *backoff = 1.0;
    let mut last_ping = Instant::now();
    socket.set_read_timeout(Some(Duration::from_secs(1))).map_err(io_error)?;
    while !stop.load(Ordering::Relaxed) {
        if last_ping.elapsed() > Duration::from_secs(30) {
            socket.write_all(b"\xc0\x00").map_err(io_error)?; // PINGREQ.
            last_ping = Instant::now();
        }
        let (head, body) = match mqtt_read(&mut socket, stop) {
            Ok(packet) => packet,
            Err(MqttError::Timeout) => continue,
            Err(MqttError::Fail(reason)) => return Err(reason),
        };
        if head >> 4 != 3 {
            continue; // Only a PUBLISH is used.
        }
        if body.len() < 2 {
            return Err("unpack requires a buffer of 2 bytes".into());
        }
        let topic_length = big_endian_unsigned_16(&body, 0) as usize;
        let payload_offset = 2 + topic_length + if (head >> 1) & 3 != 0 { 2 } else { 0 };
        let payload = body.get(payload_offset..).unwrap_or(&[]);
        let mut rows = match std::str::from_utf8(payload)
            .ok()
            .and_then(|text| serde_json::from_str::<Value>(text).ok())
            .and_then(|value| parse_ptp_discovery(&value).ok())
        {
            Some(parsed_rows) => parsed_rows,
            None => continue,
        };
        let mut registry_guard = registry();
        rows.truncate(PTP_MAXIMUM_CLOCKS);
        registry_guard.mqtt_rows = rows;
        registry_guard.mqtt.messages += 1;
        registry_guard.mqtt.updated = Some(now_seconds());
    }
    Ok(())
}

/// Subscribes to the topic (QoS 0, read-only) and keeps the newest retained discovery list. Connects again after an
/// error, with a backoff of 1 s to 30 s.
///
/// Why: the PTP source of AOIP_PTP_MODE=mqtt. `start` runs it in its own thread.
pub(crate) fn run_ptp_mqtt(stop: Arc<AtomicBool>) {
    let configuration_now = configuration();
    let mut backoff = 1.0f64;
    while !stop.load(Ordering::Relaxed) {
        if let Err(error) = mqtt_session(&stop, &mut backoff) {
            let mut registry_guard = registry();
            registry_guard.mqtt.connected = false;
            registry_guard.mqtt.error = Some(format!("MQTT {}:{} {}: {}", configuration_now.mqtt_host, configuration_now.mqtt_port, configuration_now.ptp_topic, error));
        }
        wbs_sys::wait_or_stopped(&stop, backoff);
        backoff = (backoff * 2.0).min(30.0);
    }
}
