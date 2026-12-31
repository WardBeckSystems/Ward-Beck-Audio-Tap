// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The packets on the wire: the SAP (Session Announcement Protocol) packet, the L24 payload, the RTP (Real-time Transport Protocol) packet and the multicast socket.
//!
//! Why a separate file: to make the bytes of a packet is one job, apart from the pacing (sender.rs) and the
//! announcer (sap.rs). The tests check each packet.

use crate::{fnv, host_ip_version_4, ttl, PAYLOAD_TYPE};
use wbs_net::{GatedSocket, Traffic};

/// Gives the SAP message id hash: the hash of the flow with the version in it.
///
/// Why: a renamed transmitter must be a new announcement. The odd multiplier makes each version differ modulo 2^16.
fn message_identifier_hash(flow_id: &str, version: u32) -> u16 {
    ((fnv(flow_id) ^ version.wrapping_mul(0x9e37_79b1)) & 0xffff) as u16
}

/// Makes a SAP packet (RFC 2974): v1, IPv4 origin, no authentication, application/sdp payload. `delete` makes a deletion.
/// Why: sap.rs announces and withdraws each transmitter with it.
pub fn sap_packet(flow_id: &str, version: u32, sdp: &str, delete: bool) -> Vec<u8> {
    let mut packet = Vec::with_capacity(24 + sdp.len());
    packet.push(if delete { 0x24 } else { 0x20 }); // V=1, A=0, R=0, T=delete, E=0, C=0.
    packet.push(0); // The authentication length.
    packet.extend_from_slice(&message_identifier_hash(flow_id, version).to_be_bytes());
    packet.extend_from_slice(&host_ip_version_4().octets());
    packet.extend_from_slice(b"application/sdp\0");
    packet.extend_from_slice(sdp.as_bytes());
    packet
}

/// Gives the interleaved samples as big-endian 24-bit. Why: the RTP payload, and the feed of the GStreamer pipeline.
pub fn linear_24_payload(samples: &[f32]) -> Vec<u8> {
    let mut packet = Vec::with_capacity(samples.len() * 3);
    append_linear_24(&mut packet, samples);
    packet
}

/// Appends the samples to `packet` as big-endian 24-bit. Why: the RTP packet takes its payload with no second buffer.
fn append_linear_24(packet: &mut Vec<u8>, samples: &[f32]) {
    for &sample in samples {
        let value = (sample.clamp(-1.0, 1.0) as f64 * 8_388_607.0).round() as i32;
        packet.extend_from_slice(&value.to_be_bytes()[1..4]);
    }
}

/// Makes an RTP packet: the 12-byte header and the L24 payload. Why: the sender sends one each packet time.
pub fn rtp_packet(sequence_number: u16, timestamp: u32, ssrc: u32, samples: &[f32]) -> Vec<u8> {
    let mut packet = Vec::with_capacity(12 + samples.len() * 3);
    packet.push(0x80); // V=2.
    packet.push(PAYLOAD_TYPE);
    packet.extend_from_slice(&sequence_number.to_be_bytes());
    packet.extend_from_slice(&timestamp.to_be_bytes());
    packet.extend_from_slice(&ssrc.to_be_bytes());
    append_linear_24(&mut packet, samples);
    packet
}

/// The name under which GET /api/ports counts the packets of the transmitters.
pub(crate) const SEND_MODULE: &str = "aes67";

/// Opens a UDP (User Datagram Protocol) socket for multicast: the TTL (Time To Live), the loop, the interface of the host and DSCP EF.
///
/// Why: each sender and the SAP announcer send through such a socket. It refuses to send by a local only adapter, such as
/// Wi-Fi, and it keeps the send budget of its adapter: `traffic` tells if a packet over the budget is dropped (an
/// announcement) or ends the stream (media) (wbs-net, Ward-Beck-Audio-Tap#183).
pub(crate) fn multicast_socket(traffic: Traffic) -> std::io::Result<GatedSocket> {
    let socket = GatedSocket::multicast(ttl())?.for_module(SEND_MODULE, traffic); // Our own SAP listener and the local receivers hear it.
    // DSCP EF (46) for media, as AES67 recommends.
    let _ = socket.socket().set_tos(46 << 2);
    Ok(socket)
}
