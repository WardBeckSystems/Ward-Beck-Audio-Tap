// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! SAP packets (RFC 2974): make and read them, and the FNV hash that gives their message id.
//!
//! Why a separate file: SAP is the packet format on the wire. It is a different job from the SDP text (lib.rs) and
//! from RTSP (rtsp.rs). lib.rs re-exports these functions; Discovery, DISTRIBUTION and the AES67 transmitters use them.

/// Gives the 32-bit FNV-1a hash of `s`.
///
/// Why: the callers make a stable SAP message id hash and stable session ids from a name.
pub fn fnv(s: &str) -> u32 {
    s.bytes().fold(0x811c_9dc5u32, |h, b| (h ^ b as u32).wrapping_mul(0x0100_0193))
}

/// Makes a SAP packet (RFC 2974): version 1, an IPv4 origin, the payload type "application/sdp".
/// `delete` makes a deletion packet.
///
/// Why: Dante and AES67 receivers find a stream through its SAP announcement.
pub fn sap_packet(hash: u16, origin: std::net::Ipv4Addr, sdp: &str, delete: bool) -> Vec<u8> {
    let mut p = Vec::with_capacity(24 + sdp.len());
    p.push(if delete { 0x24 } else { 0x20 });
    p.push(0);
    p.extend_from_slice(&hash.to_be_bytes());
    p.extend_from_slice(&origin.octets());
    p.extend_from_slice(b"application/sdp\0");
    p.extend_from_slice(sdp.as_bytes());
    p
}

/// Reads a received SAP packet. Gives (origin, hash, deletion, SDP text).
///
/// A compressed payload (zlib, RFC 2974 §5) is inflated. A payload that has lost its `v=0` line but starts with an
/// `o=` or `s=` line gets `v=0` put back in front (some senders leave it out; idea from jonasohland/sap-receiver).
/// Gives None when the packet is not SAP version 1, is encrypted, does not inflate, or does not hold an SDP.
///
/// Why: Discovery lists the streams that other devices announce on the network.
pub fn parse_sap(p: &[u8]) -> Option<(String, u16, bool, String)> {
    if p.len() < 8 || p[0] >> 5 != 1 {
        return None;
    }
    let (ipv6, delete, encrypted, compressed) = (p[0] & 0x10 != 0, p[0] & 0x04 != 0, p[0] & 0x02 != 0, p[0] & 0x01 != 0);
    if encrypted {
        return None;
    }
    let auth = p[1] as usize * 4;
    let hash = u16::from_be_bytes([p[2], p[3]]);
    let olen = if ipv6 { 16 } else { 4 };
    let o = p.get(4..4 + olen)?;
    let origin = if ipv6 {
        let mut a = [0u8; 16];
        a.copy_from_slice(o);
        std::net::Ipv6Addr::from(a).to_string()
    } else {
        std::net::Ipv4Addr::new(o[0], o[1], o[2], o[3]).to_string()
    };
    let body = p.get(4 + olen + auth..)?;
    let inflated;
    let mut rest: &[u8] = if compressed {
        inflated = crate::inflate::zlib_decompress(body).ok()?;
        &inflated
    } else {
        body
    };
    // The payload type ("application/sdp\0") is optional. Some senders start the SDP immediately.
    let bare = |r: &[u8]| r.starts_with(b"v=0") || r.starts_with(b"o=") || r.starts_with(b"s=");
    if !bare(rest) {
        let nul = rest.iter().position(|&b| b == 0)?;
        if &rest[..nul] != b"application/sdp" {
            return None;
        }
        rest = &rest[nul + 1..];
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
    use crate::tests::RAV;

    #[test]
    fn sap_round_trip() {
        let p = sap_packet(0xbeef, "10.1.2.3".parse().unwrap(), RAV, false);
        assert_eq!(parse_sap(&p), Some(("10.1.2.3".into(), 0xbeef, false, RAV.into())));
        let d = sap_packet(1, "10.1.2.3".parse().unwrap(), RAV, true);
        assert!(parse_sap(&d).unwrap().2);
        // A packet without the payload-type string.
        let mut bare = vec![0x20, 0, 0, 1, 10, 1, 2, 3];
        bare.extend_from_slice(b"v=0\r\n");
        assert_eq!(parse_sap(&bare).unwrap().3, "v=0\r\n");
        assert_eq!(parse_sap(&[0x22, 0, 0, 1, 10, 1, 2, 3]), None, "encrypted");
        // No v=0 line: put back.
        let mut nov = vec![0x20, 0, 0, 1, 10, 1, 2, 3];
        nov.extend_from_slice(b"application/sdp\0o=- 1 2 IN IP4 10.1.2.3\r\ns=X\r\n");
        assert_eq!(parse_sap(&nov).unwrap().3, "v=0\r\no=- 1 2 IN IP4 10.1.2.3\r\ns=X\r\n");
    }

    #[test]
    fn compressed_payload_inflates() {
        // zlib of "application/sdp\0v=0\r\n" at level 0 (stored): 78 01, a stored block, Adler-32
        let raw = b"application/sdp\0v=0\r\n";
        let mut z = vec![0x78, 0x01, 0x01, raw.len() as u8, 0, !(raw.len() as u8), 0xff];
        z.extend_from_slice(raw);
        let (mut a, mut b) = (1u32, 0u32);
        for &c in raw.iter() {
            a = (a + c as u32) % 65521;
            b = (b + a) % 65521;
        }
        z.extend_from_slice(&((b << 16) | a).to_be_bytes());
        let mut p = vec![0x21, 0, 0, 7, 10, 1, 2, 3];
        p.extend_from_slice(&z);
        assert_eq!(parse_sap(&p), Some(("10.1.2.3".into(), 7, false, "v=0\r\n".into())));
    }
}
