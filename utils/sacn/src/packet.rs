// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The E1.31 data packet (E1.31-2018 §4.1, Table 4-1), byte for byte:
//!
//! ```text
//! ROOT LAYER
//!   0  ..  1  Preamble Size              0x0010
//!   2  ..  3  Post-amble Size            0x0000
//!   4  .. 15  ACN Packet Identifier      "ASC-E1.17" 0 0 0
//!  16  .. 17  Flags and Length           0x7000 | (length − 16)
//!  18  .. 21  Vector                     VECTOR_ROOT_E131_DATA 0x00000004
//!  22  .. 37  CID                        16 bytes
//! FRAMING LAYER
//!  38  .. 39  Flags and Length           0x7000 | (length − 38)
//!  40  .. 43  Vector                     VECTOR_E131_DATA_PACKET 0x00000002
//!  44  ..107  Source Name                64 bytes UTF-8, NUL terminated
//! 108         Priority                   0 … 200
//! 109  ..110  Synchronization Address    0 = not synchronised
//! 111         Sequence Number
//! 112         Options                    bit 7 preview, bit 6 stream terminated, bit 5 force synchronisation
//! 113  ..114  Universe                   1 … 63999
//! DMP LAYER
//! 115  ..116  Flags and Length           0x7000 | (length − 115)
//! 117         Vector                     VECTOR_DMP_SET_PROPERTY 0x02
//! 118         Address Type & Data Type   0xa1
//! 119  ..120  First Property Address     0x0000
//! 121  ..122  Address Increment          0x0001
//! 123  ..124  Property value count       1 + slots
//! 125         DMX START code             0x00 (null start code)
//! 126  ..     the slots                  1 … 512 bytes
//! ```
//!
//! All numbers are big-endian (network order). A full universe is 638 bytes.

use crate::Cid;

/// The ACN packet identifier (E1.31 §5.3).
pub const ACN_ID: [u8; 12] = *b"ASC-E1.17\0\0\0";
/// The root vector of a data packet (E1.31 §5.5).
pub const VECTOR_ROOT_E131_DATA: u32 = 0x0000_0004;
/// The framing vector of a data packet (E1.31 §6.2.1).
pub const VECTOR_E131_DATA_PACKET: u32 = 0x0000_0002;
/// The DMP vector (E1.31 §7.2).
pub const VECTOR_DMP_SET_PROPERTY: u8 = 0x02;
/// The DMP address and data type (E1.31 §7.3).
pub const DMP_ADDRESS_DATA_TYPE: u8 = 0xa1;
/// Options bit 7: preview data (for a visualiser, not for the rig).
pub const OPT_PREVIEW: u8 = 0x80;
/// Options bit 6: the stream ends (sent three times, E1.31 §6.7.1).
pub const OPT_TERMINATED: u8 = 0x40;
/// Options bit 5: force synchronisation.
pub const OPT_FORCE_SYNC: u8 = 0x20;
/// The length of everything before the slots.
pub const HEADER_LEN: usize = 126;

/// One data packet to send. Why: the sender and the tests fill it.
#[derive(Clone, Debug)]
pub struct DataPacket<'a> {
    pub cid: Cid,
    /// what a console shows as the source ("WBS METERS"): at most 63 bytes are sent
    pub source_name: &'a str,
    pub priority: u8,
    pub sync_address: u16,
    pub sequence: u8,
    pub options: u8,
    pub universe: u16,
    /// 0x00 for dimmer data
    pub start_code: u8,
    /// 0 … 512 slots (more are cut)
    pub slots: &'a [u8],
}

/// Writes `p` as an E1.31 data packet. Why: the sender sends these bytes as one UDP datagram.
pub fn encode(p: &DataPacket) -> Vec<u8> {
    let slots = &p.slots[..p.slots.len().min(crate::SLOTS)];
    let len = HEADER_LEN + slots.len();
    let mut b = Vec::with_capacity(len);
    let fl = |n: usize| (0x7000u16 | (n as u16 & 0x0fff)).to_be_bytes();
    // root layer
    b.extend_from_slice(&0x0010u16.to_be_bytes());
    b.extend_from_slice(&0x0000u16.to_be_bytes());
    b.extend_from_slice(&ACN_ID);
    b.extend_from_slice(&fl(len - 16));
    b.extend_from_slice(&VECTOR_ROOT_E131_DATA.to_be_bytes());
    b.extend_from_slice(&p.cid.0);
    // framing layer
    b.extend_from_slice(&fl(len - 38));
    b.extend_from_slice(&VECTOR_E131_DATA_PACKET.to_be_bytes());
    let mut name = [0u8; 64];
    let mut n = p.source_name.len().min(63);
    while !p.source_name.is_char_boundary(n) {
        n -= 1;
    }
    name[..n].copy_from_slice(&p.source_name.as_bytes()[..n]);
    b.extend_from_slice(&name);
    b.push(p.priority.min(crate::PRIORITY_MAX));
    b.extend_from_slice(&p.sync_address.to_be_bytes());
    b.push(p.sequence);
    b.push(p.options);
    b.extend_from_slice(&p.universe.to_be_bytes());
    // DMP layer
    b.extend_from_slice(&fl(len - 115));
    b.push(VECTOR_DMP_SET_PROPERTY);
    b.push(DMP_ADDRESS_DATA_TYPE);
    b.extend_from_slice(&0x0000u16.to_be_bytes());
    b.extend_from_slice(&0x0001u16.to_be_bytes());
    b.extend_from_slice(&((slots.len() + 1) as u16).to_be_bytes());
    b.push(p.start_code);
    b.extend_from_slice(slots);
    debug_assert_eq!(b.len(), len);
    b
}

/// A data packet read back. Why: the tests (and a future sACN monitor) read what was sent.
#[derive(Clone, Debug, PartialEq)]
pub struct Parsed {
    pub cid: Cid,
    pub source_name: String,
    pub priority: u8,
    pub sync_address: u16,
    pub sequence: u8,
    pub options: u8,
    pub universe: u16,
    pub start_code: u8,
    pub slots: Vec<u8>,
}

/// Reads an E1.31 data packet. Errors name the field that is wrong. Why: a check of every layer, as a receiver does.
pub fn parse(b: &[u8]) -> Result<Parsed, String> {
    if b.len() < HEADER_LEN {
        return Err(format!("too short: {} bytes", b.len()));
    }
    let u16_at = |o: usize| u16::from_be_bytes([b[o], b[o + 1]]);
    let u32_at = |o: usize| u32::from_be_bytes([b[o], b[o + 1], b[o + 2], b[o + 3]]);
    if u16_at(0) != 0x0010 || u16_at(2) != 0 {
        return Err("preamble / postamble".into());
    }
    if b[4..16] != ACN_ID {
        return Err("ACN packet identifier".into());
    }
    let check = |at: usize, from: usize, what: &str| -> Result<(), String> {
        let v = u16_at(at);
        if v & 0xf000 != 0x7000 || (v & 0x0fff) as usize != b.len() - from {
            return Err(format!("{what} flags and length"));
        }
        Ok(())
    };
    check(16, 16, "root")?;
    if u32_at(18) != VECTOR_ROOT_E131_DATA {
        return Err("root vector".into());
    }
    check(38, 38, "framing")?;
    if u32_at(40) != VECTOR_E131_DATA_PACKET {
        return Err("framing vector".into());
    }
    check(115, 115, "DMP")?;
    if b[117] != VECTOR_DMP_SET_PROPERTY || b[118] != DMP_ADDRESS_DATA_TYPE || u16_at(119) != 0 || u16_at(121) != 1 {
        return Err("DMP header".into());
    }
    if u16_at(123) as usize != b.len() - 125 {
        return Err("property value count".into());
    }
    let mut cid = [0u8; 16];
    cid.copy_from_slice(&b[22..38]);
    let name = &b[44..108];
    let end = name.iter().position(|c| *c == 0).unwrap_or(64);
    Ok(Parsed {
        cid: Cid(cid),
        source_name: String::from_utf8_lossy(&name[..end]).into_owned(),
        priority: b[108],
        sync_address: u16_at(109),
        sequence: b[111],
        options: b[112],
        universe: u16_at(113),
        start_code: b[125],
        slots: b[126..].to_vec(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cid() -> Cid {
        Cid([0xef, 0x07, 0xc8, 0xdd, 0x7f, 0x5e, 0x4a, 0x7b, 0x9a, 0x3c, 0x01, 0x23, 0x45, 0x67, 0x89, 0xab])
    }

    /// A full universe: 638 bytes, every field at its offset of E1.31 Table 4-1, the lengths 0x726e / 0x7258 /
    /// 0x720b, the count 0x0201.
    #[test]
    fn full_universe_is_byte_exact() {
        let slots: Vec<u8> = (0..512).map(|i| i as u8).collect();
        let p = DataPacket {
            cid: cid(), source_name: "WBS METERS", priority: 100, sync_address: 0, sequence: 7, options: 0,
            universe: 0x0102, start_code: 0, slots: &slots,
        };
        let b = encode(&p);
        assert_eq!(b.len(), 638);
        assert_eq!(&b[0..4], &[0x00, 0x10, 0x00, 0x00]);
        assert_eq!(&b[4..16], b"ASC-E1.17\0\0\0");
        assert_eq!(&b[16..18], &[0x72, 0x6e]); // 638 − 16 = 622
        assert_eq!(&b[18..22], &[0, 0, 0, 4]);
        assert_eq!(&b[22..38], &cid().0);
        assert_eq!(&b[38..40], &[0x72, 0x58]); // 638 − 38 = 600
        assert_eq!(&b[40..44], &[0, 0, 0, 2]);
        assert_eq!(&b[44..54], b"WBS METERS");
        assert!(b[54..108].iter().all(|c| *c == 0));
        assert_eq!(b[108], 100);
        assert_eq!(&b[109..111], &[0, 0]);
        assert_eq!(b[111], 7);
        assert_eq!(b[112], 0);
        assert_eq!(&b[113..115], &[0x01, 0x02]);
        assert_eq!(&b[115..117], &[0x72, 0x0b]); // 638 − 115 = 523
        assert_eq!(&b[117..125], &[0x02, 0xa1, 0x00, 0x00, 0x00, 0x01, 0x02, 0x01]);
        assert_eq!(b[125], 0);
        assert_eq!(&b[126..], &slots[..]);
    }

    /// A short universe (3 slots) has its lengths and count to match; the terminated bit and priority are kept.
    #[test]
    fn short_universe_and_options() {
        let p = DataPacket {
            cid: cid(), source_name: "x", priority: 250, sync_address: 0, sequence: 255, options: OPT_TERMINATED,
            universe: 1, start_code: 0, slots: &[1, 2, 3],
        };
        let b = encode(&p);
        assert_eq!(b.len(), 129);
        assert_eq!(&b[16..18], &[0x70, 113]);
        assert_eq!(&b[38..40], &[0x70, 91]);
        assert_eq!(&b[115..117], &[0x70, 14]);
        assert_eq!(&b[123..125], &[0x00, 0x04]);
        let r = parse(&b).unwrap();
        assert_eq!(r.priority, 200, "the priority is capped at 200");
        assert_eq!((r.sequence, r.options, r.universe, r.slots.clone()), (255, OPT_TERMINATED, 1, vec![1, 2, 3]));
        assert_eq!(r.source_name, "x");
    }

    /// A long name is cut at 63 bytes on a character boundary, so the 64th byte is the NUL.
    #[test]
    fn long_names_keep_their_nul() {
        let name = "É".repeat(40);
        let b = encode(&DataPacket { cid: cid(), source_name: &name, priority: 100, sync_address: 0, sequence: 0, options: 0, universe: 1, start_code: 0, slots: &[] });
        assert_eq!(b[107], 0);
        assert_eq!(parse(&b).unwrap().source_name, "É".repeat(31));
    }

    /// The reader refuses a packet with a wrong field.
    #[test]
    fn parse_refuses_bad_packets() {
        let mut b = encode(&DataPacket { cid: cid(), source_name: "a", priority: 1, sync_address: 0, sequence: 0, options: 0, universe: 1, start_code: 0, slots: &[0; 4] });
        assert!(parse(&b).is_ok());
        b[20] = 9;
        assert_eq!(parse(&b).unwrap_err(), "root vector");
        assert!(parse(&b[..50]).is_err());
    }
}
