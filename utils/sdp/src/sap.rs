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
/// Gives None when the packet is not SAP version 1, is encrypted or compressed, or does not hold an SDP.
///
/// Why: Discovery lists the streams that other devices announce on the network.
pub fn parse_sap(p: &[u8]) -> Option<(String, u16, bool, String)> {
    if p.len() < 8 || p[0] >> 5 != 1 {
        return None;
    }
    let (ipv6, delete, encrypted, compressed) = (p[0] & 0x10 != 0, p[0] & 0x04 != 0, p[0] & 0x02 != 0, p[0] & 0x01 != 0);
    if encrypted || compressed {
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
    let mut rest = p.get(4 + olen + auth..)?;
    // The payload type ("application/sdp\0") is optional. Some senders start the SDP immediately.
    if !rest.starts_with(b"v=0") {
        let nul = rest.iter().position(|&b| b == 0)?;
        if &rest[..nul] != b"application/sdp" {
            return None;
        }
        rest = &rest[nul + 1..];
    }
    Some((origin, hash, delete, String::from_utf8_lossy(rest).into_owned()))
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
    }
}
