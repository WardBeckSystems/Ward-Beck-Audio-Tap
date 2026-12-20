// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! SAP (Session Announcement Protocol) packets (RFC 2974): make and read them, and the FNV (Fowler–Noll–Vo hash) hash
//! that gives their message id.
//!
//! Why a separate file: SAP is the packet format on the wire. It is a different job from the SDP (Session Description
//! Protocol) text (lib.rs) and from RTSP (Real Time Streaming Protocol) (rtsp.rs). lib.rs re-exports these functions; Discovery, DISTRIBUTION and the AES67 transmitters use them.

/// Gives the 32-bit FNV-1a hash of `text`.
///
/// Why: the callers make a stable SAP message id hash and stable session ids from a name.
pub fn fnv(text: &str) -> u32 {
    text.bytes().fold(0x811c_9dc5u32, |hash, byte| (hash ^ byte as u32).wrapping_mul(0x0100_0193))
}

/// Makes a SAP packet (RFC 2974): version 1, an IPv4 origin, the payload type "application/sdp".
/// `delete` makes a deletion packet.
///
/// Why: Dante and AES67 receivers find a stream through its SAP announcement.
pub fn sap_packet(hash: u16, origin: std::net::Ipv4Addr, sdp: &str, delete: bool) -> Vec<u8> {
    let mut packet = Vec::with_capacity(24 + sdp.len());
    packet.push(if delete { 0x24 } else { 0x20 });
    packet.push(0);
    packet.extend_from_slice(&hash.to_be_bytes());
    packet.extend_from_slice(&origin.octets());
    packet.extend_from_slice(b"application/sdp\0");
    packet.extend_from_slice(sdp.as_bytes());
    packet
}

/// Reads a received SAP packet. Gives (origin, hash, deletion, SDP text).
///
/// A compressed payload (zlib, RFC 2974 §5) is inflated. A payload that has lost its `v=0` line but starts with an
/// `o=` or `s=` line gets `v=0` put back in front (some senders leave it out; idea from jonasohland/sap-receiver).
/// Gives None when the packet is not SAP version 1, is encrypted, does not inflate, or does not hold an SDP.
///
/// Why: Discovery lists the streams that other devices announce on the network.
pub fn parse_sap(packet: &[u8]) -> Option<(String, u16, bool, String)> {
    if packet.len() < 8 || packet[0] >> 5 != 1 {
        return None;
    }
    let (is_ip_version_6, delete, encrypted, compressed) =
        (packet[0] & 0x10 != 0, packet[0] & 0x04 != 0, packet[0] & 0x02 != 0, packet[0] & 0x01 != 0);
    if encrypted {
        return None;
    }
    let authentication_length = packet[1] as usize * 4;
    let hash = u16::from_be_bytes([packet[2], packet[3]]);
    let origin_length = if is_ip_version_6 { 16 } else { 4 };
    let origin_bytes = packet.get(4..4 + origin_length)?;
    let origin = if is_ip_version_6 {
        let mut address = [0u8; 16];
        address.copy_from_slice(origin_bytes);
        std::net::Ipv6Addr::from(address).to_string()
    } else {
        std::net::Ipv4Addr::new(origin_bytes[0], origin_bytes[1], origin_bytes[2], origin_bytes[3]).to_string()
    };
    let body = packet.get(4 + origin_length + authentication_length..)?;
    let inflated;
    let mut rest: &[u8] = if compressed {
        inflated = crate::inflate::zlib_decompress(body).ok()?;
        &inflated
    } else {
        body
    };
    // The payload type ("application/sdp\0") is optional. Some senders start the SDP immediately.
    let bare = |payload: &[u8]| payload.starts_with(b"v=0") || payload.starts_with(b"o=") || payload.starts_with(b"s=");
    if !bare(rest) {
        let null_position = rest.iter().position(|&byte| byte == 0)?;
        if &rest[..null_position] != b"application/sdp" {
            return None;
        }
        rest = &rest[null_position + 1..];
    }
    let text = String::from_utf8_lossy(rest).into_owned();
    if text.starts_with("v=") {
        Some((origin, hash, delete, text))
    } else if text.starts_with("o=") || text.starts_with("s=") {
        Some((origin, hash, delete, format!("v=0\r\n{text}")))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::RAVENNA_SDP;

    #[test]
    fn sap_round_trip() {
        let packet = sap_packet(0xbeef, "10.1.2.3".parse().unwrap(), RAVENNA_SDP, false);
        assert_eq!(parse_sap(&packet), Some(("10.1.2.3".into(), 0xbeef, false, RAVENNA_SDP.into())));
        let deletion = sap_packet(1, "10.1.2.3".parse().unwrap(), RAVENNA_SDP, true);
        assert!(parse_sap(&deletion).unwrap().2);
        // A packet without the payload-type string.
        let mut bare = vec![0x20, 0, 0, 1, 10, 1, 2, 3];
        bare.extend_from_slice(b"v=0\r\n");
        assert_eq!(parse_sap(&bare).unwrap().3, "v=0\r\n");
        assert_eq!(parse_sap(&[0x22, 0, 0, 1, 10, 1, 2, 3]), None, "encrypted");
        // No v=0 line: put back.
        let mut no_version = vec![0x20, 0, 0, 1, 10, 1, 2, 3];
        no_version.extend_from_slice(b"application/sdp\0o=- 1 2 IN IP4 10.1.2.3\r\ns=X\r\n");
        assert_eq!(parse_sap(&no_version).unwrap().3, "v=0\r\no=- 1 2 IN IP4 10.1.2.3\r\ns=X\r\n");
    }

    #[test]
    fn compressed_payload_inflates() {
        // zlib of "application/sdp\0v=0\r\n" at level 0 (stored): 78 01, a stored block, Adler-32
        let raw = b"application/sdp\0v=0\r\n";
        let mut zlib = vec![0x78, 0x01, 0x01, raw.len() as u8, 0, !(raw.len() as u8), 0xff];
        zlib.extend_from_slice(raw);
        let (mut adler_low, mut adler_high) = (1u32, 0u32);
        for &byte in raw.iter() {
            adler_low = (adler_low + byte as u32) % 65521;
            adler_high = (adler_high + adler_low) % 65521;
        }
        zlib.extend_from_slice(&((adler_high << 16) | adler_low).to_be_bytes());
        let mut packet = vec![0x21, 0, 0, 7, 10, 1, 2, 3];
        packet.extend_from_slice(&zlib);
        assert_eq!(parse_sap(&packet), Some(("10.1.2.3".into(), 7, false, "v=0\r\n".into())));
    }
}
