// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The packets on the wire: the SAP packet, the L24 payload, the RTP packet and the multicast socket.
//!
//! Why a separate file: to make the bytes of a packet is one job, apart from the pacing (sender.rs) and the
//! announcer (sap.rs). The tests check each packet.

use crate::{fnv, host_v4, ttl, PAYLOAD_TYPE};
use socket2::{Domain, Protocol, Socket, Type};

/// Gives the SAP message id hash: the hash of the flow with the version in it.
///
/// Why: a renamed transmitter must be a new announcement. The odd multiplier makes each version differ mod 2^16.
fn msg_hash(flow_id: &str, version: u32) -> u16 {
    ((fnv(flow_id) ^ version.wrapping_mul(0x9e37_79b1)) & 0xffff) as u16
}

/// Makes a SAP packet (RFC 2974): v1, IPv4 origin, no auth, application/sdp payload. `delete` makes a deletion.
/// Why: sap.rs announces and withdraws each transmitter with it.
pub fn sap_packet(flow_id: &str, version: u32, sdp: &str, delete: bool) -> Vec<u8> {
    let mut p = Vec::with_capacity(24 + sdp.len());
    p.push(if delete { 0x24 } else { 0x20 }); // V=1, A=0, R=0, T=delete, E=0, C=0.
    p.push(0); // The auth length.
    p.extend_from_slice(&msg_hash(flow_id, version).to_be_bytes());
    p.extend_from_slice(&host_v4().octets());
    p.extend_from_slice(b"application/sdp\0");
    p.extend_from_slice(sdp.as_bytes());
    p
}

/// Gives interleaved big-endian 24-bit samples. Why: the RTP payload, and the feed of the GStreamer pipeline.
pub fn l24(frames: &[Vec<f32>]) -> Vec<u8> {
    let nch = frames.first().map(|f| f.len()).unwrap_or(0);
    let mut p = Vec::with_capacity(frames.len() * nch * 3);
    for fr in frames {
        for &s in fr {
            let v = (s.clamp(-1.0, 1.0) as f64 * 8_388_607.0).round() as i32;
            p.extend_from_slice(&v.to_be_bytes()[1..4]);
        }
    }
    p
}

/// Makes an RTP packet: the 12-byte header and the L24 payload. Why: the sender sends one each packet time.
pub fn rtp_packet(seq: u16, ts: u32, ssrc: u32, frames: &[Vec<f32>]) -> Vec<u8> {
    let nch = frames.first().map(|f| f.len()).unwrap_or(0);
    let mut p = Vec::with_capacity(12 + frames.len() * nch * 3);
    p.push(0x80); // V=2.
    p.push(PAYLOAD_TYPE);
    p.extend_from_slice(&seq.to_be_bytes());
    p.extend_from_slice(&ts.to_be_bytes());
    p.extend_from_slice(&ssrc.to_be_bytes());
    p.extend_from_slice(&l24(frames));
    p
}

/// Opens a UDP socket for multicast: the TTL, the loop, the interface of the host and DSCP EF.
///
/// Why: each sender and the SAP announcer send through such a socket.
pub(crate) fn multicast_socket() -> std::io::Result<Socket> {
    let s = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::UDP))?;
    s.set_multicast_ttl_v4(ttl())?;
    s.set_multicast_loop_v4(true)?; // Our own SAP listener and the local receivers hear it.
    let host = host_v4();
    if !host.is_loopback() {
        let _ = s.set_multicast_if_v4(&host);
    }
    // DSCP EF (46) for media, as AES67 recommends.
    let _ = s.set_tos(46 << 2);
    Ok(s)
}
