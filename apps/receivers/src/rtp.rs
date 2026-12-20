// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The aoip and gst points: the SDP of a stream, the RTP socket, the GStreamer path, the L24 / L16 decoder and the
//! diagnosis of a silent stream.
//!
//! Why a separate file: to receive an AES67 / RAVENNA stream is one source job. point.rs calls `run_rtp`; the
//! tests call `manual_stream`, `rtp_payload`, `decode_pcm` and `diagnosis` with fixed data.

use crate::point::TestPoint;
use crate::{lock, run, PyErr, TapRing, MAX_CHANNELS, RING_SECONDS, SLOTS};
use serde_json::{json, Map, Value};
use std::io::Read;
use std::net::{Ipv4Addr, SocketAddr, UdpSocket};
use std::time::Duration;
use wbs_common::now_f64;
use wbs_pyshim::socket as py;

/// Gives true when the UFW firewall is on. Why: UFW drops multicast audio; the diagnosis then gives the fix.
fn ufw_enabled() -> bool {
    std::fs::read_to_string("/etc/ufw/ufw.conf")
        .map(|t| t.lines().any(|l| py::strip(l).to_uppercase() == "ENABLED=YES"))
        .unwrap_or(false)
}

/// Gives the network interface of the route to `group` ("" when unknown). Why: the diagnosis reads its counter.
fn route_iface(group: &str) -> String {
    let out = run(&["ip", "-o", "route", "get", group], 3.0);
    let parts = py::split_whitespace(&out);
    match parts.iter().position(|&p| p == "dev") {
        Some(i) if i + 1 < parts.len() => parts[i + 1].to_string(),
        Some(_) => String::new(),
        None => String::new(),
    }
}

/// Gives the multicast frame counter of interface `iface` (-1 when unknown).
///
/// Why: the diagnosis compares the rate before and after the join, to see if the stream comes to this machine.
fn mcast_count(iface: &str) -> i64 {
    std::fs::read_to_string(format!("/sys/class/net/{iface}/statistics/multicast"))
        .ok()
        .and_then(|t| py::parse_int(&t))
        .unwrap_or(-1)
}

/// Gives the SDP fields of a stream that the user typed: a pasted SDP ("v=0 ..."), or "239.1.2.3:5004" with an
/// optional "/8ch/L24/48000/1.0" (channels, encoding, rate, ptime). The defaults are 2 ch, L24, 48 kHz, 1 ms.
///
/// Why: a stream without a SAP announcement can only be received when the user gives its address.
pub fn manual_stream(reference: &str) -> Option<Map<String, Value>> {
    let r = reference.trim();
    if r.starts_with("v=") {
        let mut m = wbs_plugin::services::aoip().parse_sdp(r).as_object().cloned()?;
        if !py::truthy(m.get("session_name").unwrap_or(&Value::Null)) {
            m.insert("session_name".into(), json!("custom SDP"));
        }
        return Some(m);
    }
    let mut parts = r.split('/');
    let (ip, port) = parts.next()?.rsplit_once(':')?;
    let ip: std::net::Ipv4Addr = ip.trim().parse().ok()?;
    let port: u16 = port.trim().parse().ok()?;
    let mut m = Map::new();
    m.insert("session_name".into(), json!(format!("{ip}:{port}")));
    m.insert("multicast_ip".into(), json!(ip.to_string()));
    m.insert("port".into(), json!(port));
    m.insert("channels".into(), json!(2));
    m.insert("encoding".into(), json!("L24"));
    m.insert("sample_rate".into(), json!(48000));
    m.insert("ptime".into(), json!(1.0));
    for p in parts.map(str::trim).filter(|p| !p.is_empty()) {
        let lower = p.to_ascii_lowercase();
        if let Some(c) = lower.strip_suffix("ch").and_then(|c| c.parse::<i64>().ok()) {
            m.insert("channels".into(), json!(c));
        } else if lower == "l24" || lower == "l16" {
            m.insert("encoding".into(), json!(p.to_ascii_uppercase()));
        } else if let Ok(n) = p.parse::<f64>() {
            if n >= 8000.0 { m.insert("sample_rate".into(), json!(n as i64)); } else { m.insert("ptime".into(), json!(n)); }
        }
    }
    Some(m)
}

/// Gives the (payload, sequence number) of an RTP packet. None when the packet is not RTP v2 or is too short.
///
/// Why: the receiver decodes the payload and counts the lost packets from the sequence numbers. The function
/// skips the CSRCs, the extension and the padding.
pub fn rtp_payload(pkt: &[u8]) -> Option<(&[u8], u16)> {
    if pkt.len() < 12 || (pkt[0] >> 6) != 2 {
        return None;
    }
    let len = pkt.len() as i64;
    let cc = (pkt[0] & 0x0F) as i64;
    let mut off = 12 + 4 * cc;
    if pkt[0] & 0x10 != 0 && len >= off + 4 {
        let o = off as usize;
        off += 4 + 4 * u16::from_be_bytes([pkt[o + 2], pkt[o + 3]]) as i64;
    }
    let mut end = len - if pkt[0] & 0x20 != 0 { pkt[len as usize - 1] as i64 } else { 0 };
    // This is the Python slice: a negative end counts from the back, and each index is clamped.
    if end < 0 {
        end = (end + len).max(0);
    }
    let off = off.min(len);
    let payload: &[u8] = if off < end { &pkt[off as usize..end as usize] } else { &[] };
    Some((payload, u16::from_be_bytes([pkt[2], pkt[3]])))
}

/// Decodes big-endian interleaved L24 / L16 PCM to planar f32. Why: the ring stores planar f32.
pub fn decode_pcm(payload: &[u8], bps: usize, channels: usize, scale: f64) -> Vec<Vec<f32>> {
    let frames = payload.len() / (bps * channels);
    let mut planar = vec![Vec::with_capacity(frames); channels];
    for (i, s) in payload.chunks_exact(bps).enumerate() {
        let v = if bps == 3 {
            i32::from_be_bytes([s[0], s[1], s[2], 0]) as f64
        } else {
            i16::from_be_bytes([s[0], s[1]]) as f64
        };
        planar[i % channels].push((v * scale) as f32);
    }
    planar
}

/// Gives the (hint, fix) of a silent RTP stream from the multicast rates of the NIC and the state of UFW.
///
/// Why: a joined stream that gives no packets is a firewall or a network problem. The user must know which, and
/// the command that fixes it. Only the user can run the command (it needs sudo).
pub fn diagnosis(grp: &str, port: i64, iface: &str, base_rate: f64, rate: f64, ufw: bool) -> (String, Value) {
    let arriving = rate >= 0.0 && rate - base_rate > 50.0;
    let nic = if arriving {
        format!(
            "{iface} is receiving {:.0} multicast frames/s since the join (was {:.0}/s), so the stream reaches this machine",
            rate, base_rate
        )
    } else if rate >= 0.0 {
        format!("{iface} shows no extra multicast traffic since the join")
    } else {
        String::new()
    };
    if ufw {
        let i_opt = if iface.is_empty() { String::new() } else { format!(" -i {iface}") };
        let on = if iface.is_empty() { "any" } else { iface };
        let fix = json!({
            "title": "Allow AES67 / RAVENNA audio through the firewall",
            "why": format!("{nic}, but UFW (incoming policy DROP) discards it before the socket. \
                            Opening it needs your password, so run one of these in a terminal."),
            "options": [
                {"label": "This session only", "note": "the rule is gone at the next reboot",
                 "command": format!("sudo iptables -I INPUT{i_opt} -p udp -d 239.0.0.0/8 --dport {port} -j ACCEPT")},
                {"label": "Permanently", "note": "saved as a UFW rule",
                 "command": format!("sudo ufw allow in on {on} proto udp to 239.0.0.0/8 port {port}")},
            ],
        });
        (format!("{grp}:{port} is blocked by the UFW firewall"), fix)
    } else if arriving {
        let fix = json!({
            "title": "Check the host firewall",
            "why": format!("{nic}, but nothing reaches the socket; a firewall rule is dropping it. List the rules:"),
            "options": [{"label": "List firewall rules", "note": "read-only", "command": "sudo nft list ruleset"}],
        });
        (format!("{grp}:{port} reaches {iface} but not the socket"), fix)
    } else {
        let on = if iface.is_empty() { "any interface" } else { iface };
        (
            format!("no RTP for {grp}:{port} on {on}: the sender may be stopped, or the switch is not forwarding this group (IGMP)"),
            Value::Null,
        )
    }
}

/// The aoip and gst sources of a point.
impl TestPoint {
    /// Finds the SDP of the point: a stream typed by hand, a SAP session (id or name), or the first stream of a device.
    ///
    /// Why: the user picks a stream by its name or by its device. The receiver needs its group, port and format.
    fn resolve_sdp(&self) -> Option<Map<String, Value>> {
        if let Some(m) = manual_stream(&self.reference) {
            return Some(m);
        }
        let snap = wbs_plugin::services::aoip().snapshot();
        let sessions = snap.get("sap").and_then(|s| s.get("sessions")).and_then(|s| s.as_array()).cloned().unwrap_or_default();
        let r = json!(self.reference);
        for s in &sessions {
            if s.get("id") == Some(&r) || s.get("session_name") == Some(&r) {
                return s.as_object().cloned();
            }
        }
        // A device (RAVENNA / NMOS / Dante IP): its first announced stream.
        for s in &sessions {
            if s.get("origin_ip") == Some(&r) || s.get("source_ip") == Some(&r) {
                return s.as_object().cloned();
            }
        }
        None
    }

    /// Receives the RTP stream of the point into the ring until the point stops. A gst point goes to `run_gst`.
    ///
    /// Why: an aoip point meters and receives an AES67 / RAVENNA stream. It waits up to 40 s for a SAP
    /// announcement. It measures the NIC multicast rate before the join for the diagnosis.
    pub(crate) fn run_rtp(&self) -> Result<(), PyErr> {
        let mut s = self.resolve_sdp();
        let deadline = now_f64() + 40.0; // SAP announces again approx. each 30 s. Wait for one, then stop.
        while s.is_none() && now_f64() < deadline && !self.stopped() {
            {
                let mut st = lock(&self.st);
                st.status = "waiting".into();
                st.hint = Some("waiting for a SAP announcement of this stream".into());
            }
            py::wait(&self.stop, 1.0);
            s = self.resolve_sdp();
        }
        lock(&self.st).hint = None;
        let nil = Value::Null;
        let get = |k: &str| s.as_ref().and_then(|m| m.get(k)).unwrap_or(&nil);
        if s.is_none() || !py::truthy(get("multicast_ip")) || !py::truthy(get("port")) {
            return Err(PyErr::lookup(format!(
                "no SDP heard for {}: Dante-native audio cannot be received (enable AES67 on the device) \
                 and RAVENNA/NMOS streams need a SAP announcement",
                self.label
            )));
        }
        let enc_v = get("encoding");
        let enc = if py::truthy(enc_v) { py::str_of(enc_v).to_uppercase() } else { "L24".into() };
        if enc != "L24" && enc != "L16" {
            return Err(PyErr::lookup(format!("{enc} RTP payload is not decoded (L24 / L16 only)")));
        }
        let bps = if enc == "L24" { 3 } else { 2 };
        let or_int = |k: &str, d: i64| -> Result<i64, PyErr> {
            let v = get(k);
            if py::truthy(v) { Ok(py::integer_of(v)?) } else { Ok(d) }
        };
        let channels = or_int("channels", 2)?.clamp(i64::MIN, MAX_CHANNELS as i64).max(1) as usize;
        let sample_rate = or_int("sample_rate", 48000)? as u32;
        let grp = py::str_of(get("multicast_ip"));
        let port = py::integer_of(get("port"))?;
        let ptime_v = get("ptime");
        let ptime = if py::truthy(ptime_v) { ptime_v.as_f64().unwrap_or(1.0) } else { 1.0 };
        let ptime_txt = if py::truthy(ptime_v) { py::str_of(ptime_v) } else { "1.0".into() };
        let source = format!(
            "{} \u{b7} {}:{} \u{b7} {}ch {} @ {}k \u{b7} ptime {} ms",
            py::str_of(get("session_name")),
            grp,
            port,
            channels,
            enc,
            py::format_general(sample_rate as f64 / 1000.0),
            ptime_txt
        );
        let packet_frames = ((sample_rate as f64 * ptime / 1000.0).round_ties_even() as i64).max(1) as usize;
        {
            let mut st = lock(&self.st);
            st.channels = channels;
            st.sample_rate = sample_rate;
            st.source = source;
            st.packet_frames = packet_frames;
            st.group = Some(grp.clone());
            st.port = u16::try_from(port).ok();
            st.sap = Some(py::str_of(get("session_name"))).filter(|n| !n.is_empty());
            st.ring = Some(TapRing::new(channels, packet_frames, sample_rate, RING_SECONDS));
        }
        if self.kind == "gst" {
            return self.run_gst(&grp, port, channels, sample_rate, &enc, packet_frames);
        }

        use socket2::{Domain, InterfaceIndexOrAddress, Protocol, SockAddr, Socket, Type};
        let sock = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
        sock.set_reuse_address(true)?;
        wbs_sys::reuse_port(&sock);
        sock.set_recv_buffer_size(1 << 20)?;
        let iface = route_iface(&grp);
        let (mc0, t0) = (mcast_count(&iface), now_f64()); // The NIC multicast rate before the join.
        std::thread::sleep(Duration::from_secs(1));
        let base_rate = if mc0 >= 0 { (mcast_count(&iface) - mc0) as f64 / (now_f64() - t0).max(0.1) } else { -1.0 };
        let (mc1, t1) = (mcast_count(&iface), now_f64());
        let gaddr: Ipv4Addr = grp
            .parse()
            .map_err(|_| PyErr { class: "OSError", msg: "illegal IP address string passed to inet_aton".into() })?;
        let port_u16 = u16::try_from(port)
            .map_err(|_| PyErr { class: "OverflowError", msg: "bind(): port must be 0-65535.".into() })?;
        // Bind to the group: only this stream, not each group on the port.
        sock.bind(&SockAddr::from(SocketAddr::from((gaddr, port_u16))))?;
        let mut joined = 0;
        for (idx, _name) in py::if_nameindex() {
            if wbs_net::join_v4(&sock, &gaddr, InterfaceIndexOrAddress::Index(idx)).is_ok() {
                joined += 1;
            }
        }
        if joined == 0 {
            wbs_net::join_v4(&sock, &gaddr, InterfaceIndexOrAddress::Address(Ipv4Addr::UNSPECIFIED))?;
        }
        sock.set_read_timeout(Some(Duration::from_millis(500)))?;
        let sock: UdpSocket = sock.into();
        lock(&self.st).status = "waiting".into();
        let n = channels;
        let scale = if bps == 3 { 1.0 / 2147483648.0 } else { 1.0 / 32768.0 };
        let mut last_seq: Option<u16> = None;
        let mut sized = false;
        let mut buf = vec![0u8; 9000];
        while !self.stopped() {
            let len = match sock.recv(&mut buf) {
                Ok(k) => k,
                Err(e) if py::is_timeout(&e) => {
                    let (packets, has_fix) = {
                        let st = lock(&self.st);
                        (st.ring.as_ref().map(|r| r.packets).unwrap_or(0), !st.fix.is_null())
                    };
                    if packets == 0 && now_f64() - t1 > 2.0 && !has_fix {
                        self.diagnose_rtp(&grp, port, &iface, base_rate, mc1, t1);
                    }
                    continue;
                }
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(e) => return Err(e.into()),
            };
            let pkt = &buf[..len];
            let Some((payload, seq)) = rtp_payload(pkt) else { continue };
            let frames = payload.len() / (bps * n);
            if frames == 0 {
                continue;
            }
            if let Some(ls) = last_seq {
                let gap = seq.wrapping_sub(ls).wrapping_sub(1);
                if gap != 0 && gap < 1000 {
                    lock(&self.st).lost += gap as u64;
                }
            }
            last_seq = Some(seq);
            let planar = decode_pcm(&payload[..frames * bps * n], bps, n, scale);
            let mut st = lock(&self.st);
            if !sized && frames != st.packet_frames {
                // The measured packet wins over the SDP ptime.
                st.packet_frames = frames;
                st.ring = Some(TapRing::new(n, frames, sample_rate, RING_SECONDS));
            }
            sized = true;
            st.write_planar(self.slot, &planar);
            st.status = "running".into();
            st.hint = None;
            st.fix = Value::Null;
        }
        Ok(())
    }

    /// Receives the stream through GStreamer (ipMXL-67-30-gst). Its stdout (F32LE interleaved) goes into the ring.
    ///
    /// Why: a gst point puts the packets in order and removes the jitter, which the plain socket does not do.
    #[allow(clippy::too_many_arguments)]
    fn run_gst(&self, grp: &str, port: i64, channels: usize, sample_rate: u32, enc: &str, packet_frames: usize) -> Result<(), PyErr> {
        let group: Ipv4Addr = grp.parse().map_err(|_| PyErr { class: "OSError", msg: format!("{grp} is not an IPv4 group") })?;
        let p = wbs_plugin::services::GstRxParams {
            label: format!("{} {}", SLOTS[self.slot].name, self.label),
            group,
            port: u16::try_from(port).map_err(|_| PyErr { class: "OverflowError", msg: "port must be 0-65535".into() })?,
            sample_rate,
            channels,
            encoding: enc.to_string(),
            payload_type: None,
            latency_ms: 10,
        };
        let mut pipe = wbs_plugin::services::ipmxl().rx(&p).map_err(|e| PyErr { class: "RuntimeError", msg: format!("ipMXL-67-30-gst: {e}") })?;
        *lock(&self.child_pid) = Some(pipe.pid);
        if self.stopped() {
            wbs_sys::kill(pipe.pid, wbs_sys::SIGTERM);
        }
        {
            let mut st = lock(&self.st);
            st.status = "waiting".into();
            st.source = format!("{} \u{b7} ipMXL-67-30-gst", st.source);
        }
        let Some(mut out) = pipe.stdout.take() else {
            return Err(PyErr { class: "RuntimeError", msg: "ipMXL-67-30-gst: no stdout".into() });
        };
        let n = channels.max(1);
        let chunk = packet_frames.max(1) * n * 4;
        let mut raw = vec![0u8; chunk];
        while !self.stopped() {
            let mut got = 0;
            while got < chunk {
                match out.read(&mut raw[got..]) {
                    Ok(0) => break,
                    Ok(k) => got += k,
                    Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                    Err(_) => break,
                }
            }
            if got < 4 * n {
                if !self.stopped() {
                    let tail = pipe.stderr_tail.lock().map(|t| t.clone()).unwrap_or_default();
                    self.fail(format!("ipMXL-67-30-gst ended{}", if tail.is_empty() { String::new() } else { format!(": {tail}") }), None);
                }
                break;
            }
            let got = got - got % (4 * n);
            let mut planar = vec![Vec::with_capacity(got / (4 * n)); n];
            for (i, b) in raw[..got].chunks_exact(4).enumerate() {
                planar[i % n].push(f32::from_le_bytes([b[0], b[1], b[2], b[3]]));
            }
            let mut s = lock(&self.st);
            s.write_planar(self.slot, &planar);
            s.status = "running".into();
            s.hint = None;
        }
        *lock(&self.child_pid) = None;
        Ok(())
    }

    /// Puts the diagnosis of a joined but silent stream into the state: the hint, and the command that fixes it.
    ///
    /// Why: the face must tell the user why no audio comes.
    fn diagnose_rtp(&self, grp: &str, port: i64, iface: &str, base_rate: f64, mc1: i64, t1: f64) {
        let rate = if mc1 >= 0 && base_rate >= 0.0 { (mcast_count(iface) - mc1) as f64 / (now_f64() - t1).max(0.1) } else { -1.0 };
        let (hint, fix) = diagnosis(grp, port, iface, base_rate, rate, ufw_enabled());
        let mut st = lock(&self.st);
        st.hint = Some(hint);
        st.fix = fix;
    }

}
