// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The aoip and GStreamer points: the SDP (Session Description Protocol) of a stream, the RTP (Real-time Transport Protocol) socket, the GStreamer path, the L24 / L16 decoder and the
//! diagnosis of a silent stream.
//!
//! Why a separate file: to receive an AES67 / RAVENNA (RAVENNA audio-over-IP technology) stream is one source job. point.rs calls `run_rtp`; the
//! tests call `manual_stream`, `rtp_payload`, `decode_pcm` and `diagnosis` with fixed data.

use crate::point::TestPoint;
use crate::{lock, run, PythonError, TapRing, MAXIMUM_CHANNELS, RING_SECONDS, SLOTS};
use std::sync::atomic::Ordering;
use serde_json::{json, Map, Value};
use std::io::Read;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::Duration;
use wbs_common::now_f64;
use wbs_pyshim::socket as py;

/// Gives true when the uncomplicated firewall is on. Why: that firewall drops multicast audio; the diagnosis then gives the fix.
fn firewall_enabled() -> bool {
    std::fs::read_to_string("/etc/ufw/ufw.conf")
        .map(|text| text.lines().any(|line| py::strip(line).to_uppercase() == "ENABLED=YES"))
        .unwrap_or(false)
}

/// Gives the network interface of the route to `group` ("" when unknown). Why: the diagnosis reads its counter.
fn route_interface(group: &str) -> String {
    let out = run(&["ip", "-o", "route", "get", group], 3.0);
    let parts = py::split_whitespace(&out);
    match parts.iter().position(|&part| part == "dev") {
        Some(position) if position + 1 < parts.len() => parts[position + 1].to_string(),
        Some(_) => String::new(),
        None => String::new(),
    }
}

/// Gives the multicast frame counter of interface `interface` (-1 when unknown).
///
/// Why: the diagnosis compares the rate before and after the join, to see if the stream comes to this machine.
fn multicast_count(interface: &str) -> i64 {
    std::fs::read_to_string(format!("/sys/class/net/{interface}/statistics/multicast"))
        .ok()
        .and_then(|text| py::parse_int(&text))
        .unwrap_or(-1)
}

/// Gives the SDP fields of a stream that the user typed: a pasted SDP ("v=0 ..."), or "239.1.2.3:5004" with an
/// optional "/8ch/L24/48000/1.0" (channels, encoding, rate, ptime). The defaults are 2 channel, L24, 48 kHz, 1 millisecond.
///
/// Why: a stream without a SAP (Session Announcement Protocol) announcement can only be received when the user gives its address.
pub fn manual_stream(reference: &str) -> Option<Map<String, Value>> {
    let trimmed = reference.trim();
    if trimmed.starts_with("v=") {
        let mut stream = wbs_plugin::services::aoip().parse_sdp(trimmed).as_object().cloned()?;
        if !py::truthy(stream.get("session_name").unwrap_or(&Value::Null)) {
            stream.insert("session_name".into(), json!("custom SDP"));
        }
        return Some(stream);
    }
    let mut parts = trimmed.split('/');
    let (ip, port) = parts.next()?.rsplit_once(':')?;
    let ip: std::net::Ipv4Addr = ip.trim().parse().ok()?;
    let port: u16 = port.trim().parse().ok()?;
    let mut stream = Map::new();
    stream.insert("session_name".into(), json!(format!("{ip}:{port}")));
    stream.insert("multicast_ip".into(), json!(ip.to_string()));
    stream.insert("port".into(), json!(port));
    stream.insert("channels".into(), json!(2));
    stream.insert("encoding".into(), json!("L24"));
    stream.insert("sample_rate".into(), json!(48000));
    stream.insert("ptime".into(), json!(1.0));
    for part in parts.map(str::trim).filter(|candidate| !candidate.is_empty()) {
        let lower = part.to_ascii_lowercase();
        if let Some(channel_count) = lower.strip_suffix("ch").and_then(|digits| digits.parse::<i64>().ok()) {
            stream.insert("channels".into(), json!(channel_count));
        } else if lower == "l24" || lower == "l16" {
            stream.insert("encoding".into(), json!(part.to_ascii_uppercase()));
        } else if let Ok(number) = part.parse::<f64>() {
            if number >= 8000.0 { stream.insert("sample_rate".into(), json!(number as i64)); } else { stream.insert("ptime".into(), json!(number)); }
        }
    }
    Some(stream)
}

/// Gives the (payload, sequence number) of an RTP packet. None when the packet is not RTP v2 or is too short.
///
/// Why: the receiver decodes the payload and counts the lost packets from the sequence numbers. The function
/// skips the CSRCs, the extension and the padding.
pub fn rtp_payload(packet: &[u8]) -> Option<(&[u8], u16)> {
    if packet.len() < 12 || (packet[0] >> 6) != 2 {
        return None;
    }
    let length = packet.len() as i64;
    let contributing_source_count = (packet[0] & 0x0F) as i64;
    let mut offset = 12 + 4 * contributing_source_count;
    if packet[0] & 0x10 != 0 && length >= offset + 4 {
        let extension_at = offset as usize;
        offset += 4 + 4 * u16::from_be_bytes([packet[extension_at + 2], packet[extension_at + 3]]) as i64;
    }
    let mut end = length - if packet[0] & 0x20 != 0 { packet[length as usize - 1] as i64 } else { 0 };
    // This is the Python slice: a negative end counts from the back, and each index is clamped.
    if end < 0 {
        end = (end + length).max(0);
    }
    let offset = offset.min(length);
    let payload: &[u8] = if offset < end { &packet[offset as usize..end as usize] } else { &[] };
    Some((payload, u16::from_be_bytes([packet[2], packet[3]])))
}

/// Decodes big-endian interleaved L24 / L16 PCM (Pulse-Code Modulation) to planar f32. Why: the ring stores planar f32.
pub fn decode_pcm(payload: &[u8], bytes_per_sample: usize, channels: usize, scale: f64) -> Vec<Vec<f32>> {
    let frames = payload.len() / (bytes_per_sample * channels);
    let mut planar = vec![Vec::with_capacity(frames); channels];
    for (sample_index, sample_bytes) in payload.chunks_exact(bytes_per_sample).enumerate() {
        let value = if bytes_per_sample == 3 {
            i32::from_be_bytes([sample_bytes[0], sample_bytes[1], sample_bytes[2], 0]) as f64
        } else {
            i16::from_be_bytes([sample_bytes[0], sample_bytes[1]]) as f64
        };
        planar[sample_index % channels].push((value * scale) as f32);
    }
    planar
}

/// Gives the (hint, fix) of a silent RTP stream from the multicast rates of the NIC (Network Interface Card) and the state of the uncomplicated firewall.
///
/// Why: a joined stream that gives no packets is a firewall or a network problem. The user must know which, and
/// the command that fixes it. Only the user can run the command (it needs sudo).
pub fn diagnosis(group: &str, port: i64, interface: &str, base_rate: f64, rate: f64, firewall: bool) -> (String, Value) {
    let arriving = rate >= 0.0 && rate - base_rate > 50.0;
    let interface_traffic = if arriving {
        format!(
            "{interface} is receiving {:.0} multicast frames/s since the join (was {:.0}/s), so the stream reaches this machine",
            rate, base_rate
        )
    } else if rate >= 0.0 {
        format!("{interface} shows no extra multicast traffic since the join")
    } else {
        String::new()
    };
    if firewall {
        let interface_option = if interface.is_empty() { String::new() } else { format!(" -i {interface}") };
        let on = if interface.is_empty() { "any" } else { interface };
        let fix = json!({
            "title": "Allow AES67 / RAVENNA audio through the firewall",
            "why": format!("{interface_traffic}, but UFW (incoming policy DROP) discards it before the socket. \
                            Opening it needs your password, so run one of these in a terminal."),
            "options": [
                {"label": "This session only", "note": "the rule is gone at the next reboot",
                 "command": format!("sudo iptables -I INPUT{interface_option} -p udp -d 239.0.0.0/8 --dport {port} -j ACCEPT")},
                {"label": "Permanently", "note": "saved as a UFW rule",
                 "command": format!("sudo ufw allow in on {on} proto udp to 239.0.0.0/8 port {port}")},
            ],
        });
        (format!("{group}:{port} is blocked by the UFW firewall"), fix)
    } else if arriving {
        let fix = json!({
            "title": "Check the host firewall",
            "why": format!("{interface_traffic}, but nothing reaches the socket; a firewall rule is dropping it. List the rules:"),
            "options": [{"label": "List firewall rules", "note": "read-only", "command": "sudo nft list ruleset"}],
        });
        (format!("{group}:{port} reaches {interface} but not the socket"), fix)
    } else {
        let on = if interface.is_empty() { "any interface" } else { interface };
        (
            format!("no RTP for {group}:{port} on {on}: the sender may be stopped, or the switch is not forwarding this group (IGMP)"),
            Value::Null,
        )
    }
}

/// The aoip and GStreamer sources of a point.
impl TestPoint {
    /// Finds the SDP of the point: a stream typed by hand, a SAP session (id or name), or the first stream of a device.
    ///
    /// Why: the user picks a stream by its name or by its device. The receiver needs its group, port and format.
    fn resolve_sdp(&self) -> Option<Map<String, Value>> {
        if let Some(stream) = manual_stream(&self.reference) {
            return Some(stream);
        }
        let snapshot = wbs_plugin::services::aoip().snapshot();
        let sessions = snapshot.get("sap").and_then(|sap| sap.get("sessions")).and_then(|sessions_value| sessions_value.as_array()).cloned().unwrap_or_default();
        let reference = json!(self.reference);
        for session in &sessions {
            if session.get("id") == Some(&reference) || session.get("session_name") == Some(&reference) {
                return session.as_object().cloned();
            }
        }
        // A device (RAVENNA / NMOS (Networked Media Open Specifications) / Dante IP (Internet Protocol)): its first announced stream.
        for session in &sessions {
            if session.get("origin_ip") == Some(&reference) || session.get("source_ip") == Some(&reference) {
                return session.as_object().cloned();
            }
        }
        None
    }

    /// Receives the RTP stream of the point into the ring until the point stops. A GStreamer point goes to `run_gstreamer`.
    ///
    /// Why: an aoip point meters and receives an AES67 / RAVENNA stream. It waits up to 40 s for a SAP
    /// announcement (a restored point: until it comes). It measures the NIC multicast rate before the join for the diagnosis.
    pub(crate) fn run_rtp(&self) -> Result<(), PythonError> {
        let mut stream = self.resolve_sdp();
        // SAP announces again approximately each 30 s. Wait for one, then stop. A restored point waits without end: the
        // sender can start long after the Tap.
        let deadline = if self.restored.load(Ordering::Relaxed) { f64::INFINITY } else { now_f64() + 40.0 };
        while stream.is_none() && now_f64() < deadline && !self.stopped() {
            {
                let mut state = lock(&self.state);
                state.status = "waiting".into();
                state.hint = Some("waiting for a SAP announcement of this stream".into());
            }
            py::wait(&self.stop, 1.0);
            stream = self.resolve_sdp();
        }
        lock(&self.state).hint = None;
        let nil = Value::Null;
        let get = |key: &str| stream.as_ref().and_then(|map| map.get(key)).unwrap_or(&nil);
        if stream.is_none() || !py::truthy(get("multicast_ip")) || !py::truthy(get("port")) {
            return Err(PythonError::lookup(format!(
                "no SDP heard for {}: Dante-native audio cannot be received (enable AES67 on the device) \
                 and RAVENNA/NMOS streams need a SAP announcement",
                self.label
            )));
        }
        let encoding_value = get("encoding");
        let encoding = if py::truthy(encoding_value) { py::str_of(encoding_value).to_uppercase() } else { "L24".into() };
        if encoding != "L24" && encoding != "L16" {
            return Err(PythonError::lookup(format!("{encoding} RTP payload is not decoded (L24 / L16 only)")));
        }
        let bytes_per_sample = if encoding == "L24" { 3 } else { 2 };
        let integer_or = |key: &str, default: i64| -> Result<i64, PythonError> {
            let value = get(key);
            if py::truthy(value) { Ok(py::integer_of(value)?) } else { Ok(default) }
        };
        let channels = integer_or("channels", 2)?.clamp(i64::MIN, MAXIMUM_CHANNELS as i64).max(1) as usize;
        let sample_rate = integer_or("sample_rate", 48000)? as u32;
        let group = py::str_of(get("multicast_ip"));
        let port = py::integer_of(get("port"))?;
        let ptime_value = get("ptime");
        let ptime = if py::truthy(ptime_value) { ptime_value.as_f64().unwrap_or(1.0) } else { 1.0 };
        let ptime_text = if py::truthy(ptime_value) { py::str_of(ptime_value) } else { "1.0".into() };
        let source = format!(
            "{} \u{b7} {}:{} \u{b7} {}ch {} @ {}k \u{b7} ptime {} ms",
            py::str_of(get("session_name")),
            group,
            port,
            channels,
            encoding,
            py::format_general(sample_rate as f64 / 1000.0),
            ptime_text
        );
        let packet_frames = ((sample_rate as f64 * ptime / 1000.0).round_ties_even() as i64).max(1) as usize;
        {
            let mut state = lock(&self.state);
            state.channels = channels;
            state.sample_rate = sample_rate;
            state.source = source;
            state.packet_frames = packet_frames;
            state.group = Some(group.clone());
            state.port = u16::try_from(port).ok();
            state.sap = Some(py::str_of(get("session_name"))).filter(|name| !name.is_empty());
            state.ring = Some(TapRing::new(channels, packet_frames, sample_rate, RING_SECONDS));
        }
        if self.kind == "gst" {
            return self.run_gstreamer(&group, port, channels, sample_rate, &encoding, packet_frames);
        }

        use socket2::{Domain, InterfaceIndexOrAddress, Protocol, SockAddr, Socket, Type};
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        socket.set_reuse_address(true)?;
        wbs_sys::reuse_port(&socket);
        socket.set_recv_buffer_size(1 << 20)?;
        let interface = route_interface(&group);
        let (multicast_before, time_before) = (multicast_count(&interface), now_f64()); // The NIC multicast rate before the join.
        std::thread::sleep(Duration::from_secs(1));
        let base_rate = if multicast_before >= 0 { (multicast_count(&interface) - multicast_before) as f64 / (now_f64() - time_before).max(0.1) } else { -1.0 };
        let (multicast_joined, time_joined) = (multicast_count(&interface), now_f64());
        let group_address: Ipv4Addr = group
            .parse()
            .map_err(|_| PythonError { class: "OSError", message: "illegal IP address string passed to inet_aton".into() })?;
        let port_number = u16::try_from(port)
            .map_err(|_| PythonError { class: "OverflowError", message: "bind(): port must be 0-65535.".into() })?;
        // Bind to the group: only this stream, not each group on the port.
        socket.bind(&SockAddr::from(SocketAddr::from((group_address, port_number))))?;
        let mut joined = 0;
        for (interface_index, _name) in py::if_nameindex() {
            if wbs_net::join_v4(&socket, &group_address, InterfaceIndexOrAddress::Index(interface_index)).is_ok() {
                joined += 1;
            }
        }
        if joined == 0 {
            wbs_net::join_v4(&socket, &group_address, InterfaceIndexOrAddress::Address(Ipv4Addr::UNSPECIFIED))?;
        }
        socket.set_read_timeout(Some(Duration::from_millis(500)))?;
        let udp_socket: UdpSocket = socket.into();
        lock(&self.state).status = "waiting".into();
        let channel_count = channels;
        let scale = if bytes_per_sample == 3 { 1.0 / 2147483648.0 } else { 1.0 / 32768.0 };
        let mut last_sequence: Option<u16> = None;
        let mut sized = false;
        let mut buffer = vec![0u8; 9000];
        while !self.stopped() {
            let length = match udp_socket.recv(&mut buffer) {
                Ok(received) => received,
                Err(error) if py::is_timeout(&error) => {
                    let (packets, has_fix) = {
                        let state = lock(&self.state);
                        (state.ring.as_ref().map(|ring| ring.packets).unwrap_or(0), !state.fix.is_null())
                    };
                    if packets == 0 && now_f64() - time_joined > 2.0 && !has_fix {
                        self.diagnose_rtp(&group, port, &interface, base_rate, multicast_joined, time_joined);
                    }
                    continue;
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error.into()),
            };
            let packet = &buffer[..length];
            let Some((payload, sequence)) = rtp_payload(packet) else { continue };
            let frames = payload.len() / (bytes_per_sample * channel_count);
            if frames == 0 {
                continue;
            }
            if let Some(last) = last_sequence {
                let gap = sequence.wrapping_sub(last).wrapping_sub(1);
                if gap != 0 && gap < 1000 {
                    lock(&self.state).lost += gap as u64;
                }
            }
            last_sequence = Some(sequence);
            let planar = decode_pcm(&payload[..frames * bytes_per_sample * channel_count], bytes_per_sample, channel_count, scale);
            let mut state = lock(&self.state);
            if !sized && frames != state.packet_frames {
                // The measured packet wins over the SDP ptime.
                state.packet_frames = frames;
                state.ring = Some(TapRing::new(channel_count, frames, sample_rate, RING_SECONDS));
            }
            sized = true;
            state.write_planar(self.slot, &planar);
            state.status = "running".into();
            state.hint = None;
            state.fix = Value::Null;
        }
        Ok(())
    }

    /// Receives the stream through GStreamer (ipMXL-67-30-gst). Its stdout (F32LE interleaved) goes into the ring.
    ///
    /// Why: a GStreamer point puts the packets in order and removes the jitter, which the plain socket does not do.
    #[allow(clippy::too_many_arguments)]
    fn run_gstreamer(&self, group_text: &str, port: i64, channels: usize, sample_rate: u32, encoding: &str, packet_frames: usize) -> Result<(), PythonError> {
        let group: Ipv4Addr = group_text.parse().map_err(|_| PythonError { class: "OSError", message: format!("{group_text} is not an IPv4 group") })?;
        let parameters = wbs_plugin::services::GstreamerReceiveParameters {
            label: format!("{} {}", SLOTS[self.slot].name, self.label),
            group,
            port: u16::try_from(port).map_err(|_| PythonError { class: "OverflowError", message: "port must be 0-65535".into() })?,
            sample_rate,
            channels,
            encoding: encoding.to_string(),
            payload_type: None,
            latency_milliseconds: 10,
        };
        let mut pipeline = wbs_plugin::services::ipmxl().receive(&parameters).map_err(|error| PythonError { class: "RuntimeError", message: format!("ipMXL-67-30-gst: {error}") })?;
        *lock(&self.child_process_id) = Some(pipeline.process_id);
        if self.stopped() {
            wbs_sys::kill(pipeline.process_id, wbs_sys::SIGTERM);
        }
        {
            let mut state = lock(&self.state);
            state.status = "waiting".into();
            state.source = format!("{} \u{b7} ipMXL-67-30-gst", state.source);
        }
        let Some(mut out) = pipeline.stdout.take() else {
            return Err(PythonError { class: "RuntimeError", message: "ipMXL-67-30-gst: no stdout".into() });
        };
        let channel_count = channels.max(1);
        let chunk = packet_frames.max(1) * channel_count * 4;
        let mut raw = vec![0u8; chunk];
        while !self.stopped() {
            let mut got = 0;
            while got < chunk {
                match out.read(&mut raw[got..]) {
                    Ok(0) => break,
                    Ok(received) => got += received,
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            if got < 4 * channel_count {
                if !self.stopped() {
                    let tail = pipeline.stderr_tail.lock().map(|tail_text| tail_text.clone()).unwrap_or_default();
                    self.fail(format!("ipMXL-67-30-gst ended{}", if tail.is_empty() { String::new() } else { format!(": {tail}") }), None);
                }
                break;
            }
            let got = got - got % (4 * channel_count);
            let mut planar = vec![Vec::with_capacity(got / (4 * channel_count)); channel_count];
            for (sample_index, sample_bytes) in raw[..got].chunks_exact(4).enumerate() {
                planar[sample_index % channel_count].push(f32::from_le_bytes([sample_bytes[0], sample_bytes[1], sample_bytes[2], sample_bytes[3]]));
            }
            let mut state = lock(&self.state);
            state.write_planar(self.slot, &planar);
            state.status = "running".into();
            state.hint = None;
        }
        *lock(&self.child_process_id) = None;
        Ok(())
    }

    /// Puts the diagnosis of a joined but silent stream into the state: the hint, and the command that fixes it.
    ///
    /// Why: the face must tell the user why no audio comes.
    fn diagnose_rtp(&self, group: &str, port: i64, interface: &str, base_rate: f64, multicast_joined: i64, time_joined: f64) {
        let rate = if multicast_joined >= 0 && base_rate >= 0.0 { (multicast_count(interface) - multicast_joined) as f64 / (now_f64() - time_joined).max(0.1) } else { -1.0 };
        let (hint, fix) = diagnosis(group, port, interface, base_rate, rate, firewall_enabled());
        let mut state = lock(&self.state);
        state.hint = Some(hint);
        state.fix = fix;
    }

}
