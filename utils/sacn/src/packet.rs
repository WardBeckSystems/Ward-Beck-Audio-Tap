// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The E1.31 data packet (E1.31-2018 §4.1, Table 4-1), byte for byte. Its words: ACN (Architecture for Control
//! Networks), CID (Component Identifier), DMP (Device Management Protocol (E1.31 layer)), DMX (Digital Multiplex
//! lighting control).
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
/// The root vector of an extended packet, which universe discovery is (E1.31 §5.5).
pub const VECTOR_ROOT_E131_EXTENDED: u32 = 0x0000_0008;
/// The framing vector of universe discovery (E1.31 §6.2.1).
pub const VECTOR_E131_EXTENDED_DISCOVERY: u32 = 0x0000_0002;
/// The vector of the universe discovery layer (E1.31 §8.4).
pub const VECTOR_UNIVERSE_DISCOVERY_UNIVERSE_LIST: u32 = 0x0000_0001;
/// The universe that discovery packets go to (E1.31 §9.1.1).
pub const DISCOVERY_UNIVERSE: u16 = 64214;
/// The most universes one discovery page lists (E1.31 §8.5).
pub const UNIVERSES_PER_PAGE: usize = 512;
/// The DMP vector (E1.31 §7.2).
pub const VECTOR_DMP_SET_PROPERTY: u8 = 0x02;
/// The DMP address and data type (E1.31 §7.3).
pub const DMP_ADDRESS_DATA_TYPE: u8 = 0xa1;
/// Options bit 7: preview data (for a visualiser, not for the rig).
pub const OPTION_PREVIEW: u8 = 0x80;
/// Options bit 6: the stream ends (sent three times, E1.31 §6.7.1).
pub const OPTION_TERMINATED: u8 = 0x40;
/// Options bit 5: force synchronisation.
pub const OPTION_FORCE_SYNCHRONISATION: u8 = 0x20;
/// The length of everything before the slots.
pub const HEADER_LENGTH: usize = 126;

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

/// Writes `packet` as an E1.31 data packet. Why: the sender sends these bytes as one UDP (User Datagram Protocol)
/// datagram.
pub fn encode(packet: &DataPacket) -> Vec<u8> {
    let slots = &packet.slots[..packet.slots.len().min(crate::SLOTS)];
    let length = HEADER_LENGTH + slots.len();
    let mut bytes = Vec::with_capacity(length);
    let flags_and_length = |layer_length: usize| (0x7000u16 | (layer_length as u16 & 0x0fff)).to_be_bytes();
    // root layer
    bytes.extend_from_slice(&0x0010u16.to_be_bytes());
    bytes.extend_from_slice(&0x0000u16.to_be_bytes());
    bytes.extend_from_slice(&ACN_ID);
    bytes.extend_from_slice(&flags_and_length(length - 16));
    bytes.extend_from_slice(&VECTOR_ROOT_E131_DATA.to_be_bytes());
    bytes.extend_from_slice(&packet.cid.0);
    // framing layer
    bytes.extend_from_slice(&flags_and_length(length - 38));
    bytes.extend_from_slice(&VECTOR_E131_DATA_PACKET.to_be_bytes());
    let mut name = [0u8; 64];
    let mut name_length = packet.source_name.len().min(63);
    while !packet.source_name.is_char_boundary(name_length) {
        name_length -= 1;
    }
    name[..name_length].copy_from_slice(&packet.source_name.as_bytes()[..name_length]);
    bytes.extend_from_slice(&name);
    bytes.push(packet.priority.min(crate::PRIORITY_MAXIMUM));
    bytes.extend_from_slice(&packet.sync_address.to_be_bytes());
    bytes.push(packet.sequence);
    bytes.push(packet.options);
    bytes.extend_from_slice(&packet.universe.to_be_bytes());
    // DMP layer
    bytes.extend_from_slice(&flags_and_length(length - 115));
    bytes.push(VECTOR_DMP_SET_PROPERTY);
    bytes.push(DMP_ADDRESS_DATA_TYPE);
    bytes.extend_from_slice(&0x0000u16.to_be_bytes());
    bytes.extend_from_slice(&0x0001u16.to_be_bytes());
    bytes.extend_from_slice(&((slots.len() + 1) as u16).to_be_bytes());
    bytes.push(packet.start_code);
    bytes.extend_from_slice(slots);
    debug_assert_eq!(bytes.len(), length);
    bytes
}

/// Writes page `page` of `last_page` of a universe discovery packet (E1.31 §4.3, Table 4-3): the universes this source
/// sends, in rising order (at most [`UNIVERSES_PER_PAGE`]). Why: a desk or a monitor lists the source before it listens.
pub fn encode_discovery(cid: Cid, source_name: &str, universes: &[u16], page: u8, last_page: u8) -> Vec<u8> {
    let universes = &universes[..universes.len().min(UNIVERSES_PER_PAGE)];
    let length = 120 + 2 * universes.len();
    let mut bytes = Vec::with_capacity(length);
    let flags_and_length = |layer_length: usize| (0x7000u16 | (layer_length as u16 & 0x0fff)).to_be_bytes();
    // root layer
    bytes.extend_from_slice(&0x0010u16.to_be_bytes());
    bytes.extend_from_slice(&0x0000u16.to_be_bytes());
    bytes.extend_from_slice(&ACN_ID);
    bytes.extend_from_slice(&flags_and_length(length - 16));
    bytes.extend_from_slice(&VECTOR_ROOT_E131_EXTENDED.to_be_bytes());
    bytes.extend_from_slice(&cid.0);
    // framing layer
    bytes.extend_from_slice(&flags_and_length(length - 38));
    bytes.extend_from_slice(&VECTOR_E131_EXTENDED_DISCOVERY.to_be_bytes());
    let mut name = [0u8; 64];
    let mut name_length = source_name.len().min(63);
    while !source_name.is_char_boundary(name_length) {
        name_length -= 1;
    }
    name[..name_length].copy_from_slice(&source_name.as_bytes()[..name_length]);
    bytes.extend_from_slice(&name);
    bytes.extend_from_slice(&[0; 4]);
    // universe discovery layer
    bytes.extend_from_slice(&flags_and_length(length - 112));
    bytes.extend_from_slice(&VECTOR_UNIVERSE_DISCOVERY_UNIVERSE_LIST.to_be_bytes());
    bytes.push(page);
    bytes.push(last_page);
    for universe in universes {
        bytes.extend_from_slice(&universe.to_be_bytes());
    }
    bytes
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
pub fn parse(bytes: &[u8]) -> Result<Parsed, String> {
    if bytes.len() < HEADER_LENGTH {
        return Err(format!("too short: {} bytes", bytes.len()));
    }
    let unsigned_16_at = |offset: usize| u16::from_be_bytes([bytes[offset], bytes[offset + 1]]);
    let unsigned_32_at = |offset: usize| u32::from_be_bytes([bytes[offset], bytes[offset + 1], bytes[offset + 2], bytes[offset + 3]]);
    if unsigned_16_at(0) != 0x0010 || unsigned_16_at(2) != 0 {
        return Err("preamble / postamble".into());
    }
    if bytes[4..16] != ACN_ID {
        return Err("ACN packet identifier".into());
    }
    let check = |at: usize, from: usize, what: &str| -> Result<(), String> {
        let flags_and_length = unsigned_16_at(at);
        if flags_and_length & 0xf000 != 0x7000 || (flags_and_length & 0x0fff) as usize != bytes.len() - from {
            return Err(format!("{what} flags and length"));
        }
        Ok(())
    };
    check(16, 16, "root")?;
    if unsigned_32_at(18) != VECTOR_ROOT_E131_DATA {
        return Err("root vector".into());
    }
    check(38, 38, "framing")?;
    if unsigned_32_at(40) != VECTOR_E131_DATA_PACKET {
        return Err("framing vector".into());
    }
    check(115, 115, "DMP")?;
    if bytes[117] != VECTOR_DMP_SET_PROPERTY || bytes[118] != DMP_ADDRESS_DATA_TYPE || unsigned_16_at(119) != 0 || unsigned_16_at(121) != 1 {
        return Err("DMP header".into());
    }
    if unsigned_16_at(123) as usize != bytes.len() - 125 {
        return Err("property value count".into());
    }
    let mut cid = [0u8; 16];
    cid.copy_from_slice(&bytes[22..38]);
    let name = &bytes[44..108];
    let end = name.iter().position(|byte| *byte == 0).unwrap_or(64);
    Ok(Parsed {
        cid: Cid(cid),
        source_name: String::from_utf8_lossy(&name[..end]).into_owned(),
        priority: bytes[108],
        sync_address: unsigned_16_at(109),
        sequence: bytes[111],
        options: bytes[112],
        universe: unsigned_16_at(113),
        start_code: bytes[125],
        slots: bytes[126..].to_vec(),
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
        let slots: Vec<u8> = (0..512).map(|slot_index| slot_index as u8).collect();
        let packet = DataPacket {
            cid: cid(), source_name: "WBS METERS", priority: 100, sync_address: 0, sequence: 7, options: 0,
            universe: 0x0102, start_code: 0, slots: &slots,
        };
        let bytes = encode(&packet);
        assert_eq!(bytes.len(), 638);
        assert_eq!(&bytes[0..4], &[0x00, 0x10, 0x00, 0x00]);
        assert_eq!(&bytes[4..16], b"ASC-E1.17\0\0\0");
        assert_eq!(&bytes[16..18], &[0x72, 0x6e]); // 638 − 16 = 622
        assert_eq!(&bytes[18..22], &[0, 0, 0, 4]);
        assert_eq!(&bytes[22..38], &cid().0);
        assert_eq!(&bytes[38..40], &[0x72, 0x58]); // 638 − 38 = 600
        assert_eq!(&bytes[40..44], &[0, 0, 0, 2]);
        assert_eq!(&bytes[44..54], b"WBS METERS");
        assert!(bytes[54..108].iter().all(|byte| *byte == 0));
        assert_eq!(bytes[108], 100);
        assert_eq!(&bytes[109..111], &[0, 0]);
        assert_eq!(bytes[111], 7);
        assert_eq!(bytes[112], 0);
        assert_eq!(&bytes[113..115], &[0x01, 0x02]);
        assert_eq!(&bytes[115..117], &[0x72, 0x0b]); // 638 − 115 = 523
        assert_eq!(&bytes[117..125], &[0x02, 0xa1, 0x00, 0x00, 0x00, 0x01, 0x02, 0x01]);
        assert_eq!(bytes[125], 0);
        assert_eq!(&bytes[126..], &slots[..]);
    }

    /// A short universe (3 slots) has its lengths and count to match; the terminated bit and priority are kept.
    #[test]
    fn short_universe_and_options() {
        let packet = DataPacket {
            cid: cid(), source_name: "x", priority: 250, sync_address: 0, sequence: 255, options: OPTION_TERMINATED,
            universe: 1, start_code: 0, slots: &[1, 2, 3],
        };
        let bytes = encode(&packet);
        assert_eq!(bytes.len(), 129);
        assert_eq!(&bytes[16..18], &[0x70, 113]);
        assert_eq!(&bytes[38..40], &[0x70, 91]);
        assert_eq!(&bytes[115..117], &[0x70, 14]);
        assert_eq!(&bytes[123..125], &[0x00, 0x04]);
        let parsed = parse(&bytes).unwrap();
        assert_eq!(parsed.priority, 200, "the priority is capped at 200");
        assert_eq!((parsed.sequence, parsed.options, parsed.universe, parsed.slots.clone()), (255, OPTION_TERMINATED, 1, vec![1, 2, 3]));
        assert_eq!(parsed.source_name, "x");
    }

    /// A long name is cut at 63 bytes on a character boundary, so the 64th byte is the null byte.
    #[test]
    fn long_names_keep_their_null_byte() {
        let name = "É".repeat(40);
        let bytes = encode(&DataPacket { cid: cid(), source_name: &name, priority: 100, sync_address: 0, sequence: 0, options: 0, universe: 1, start_code: 0, slots: &[] });
        assert_eq!(bytes[107], 0);
        assert_eq!(parse(&bytes).unwrap().source_name, "É".repeat(31));
    }

    /// A discovery packet of three universes: every field at its offset of E1.31 Table 4-3.
    #[test]
    fn discovery_is_byte_exact() {
        let bytes = encode_discovery(cid(), "WBS METERS", &[1, 2, 101], 0, 0);
        assert_eq!(bytes.len(), 126);
        assert_eq!(&bytes[16..22], &[0x70, 110, 0, 0, 0, 8]);
        assert_eq!(&bytes[38..44], &[0x70, 88, 0, 0, 0, 2]);
        assert_eq!(&bytes[44..54], b"WBS METERS");
        assert_eq!(&bytes[108..112], &[0, 0, 0, 0]);
        assert_eq!(&bytes[112..118], &[0x70, 14, 0, 0, 0, 1]);
        assert_eq!(&bytes[118..], &[0, 0, 0, 1, 0, 2, 0, 101]);
    }

    /// The reader refuses a packet with a wrong field.
    #[test]
    fn parse_refuses_bad_packets() {
        let mut bytes = encode(&DataPacket { cid: cid(), source_name: "a", priority: 1, sync_address: 0, sequence: 0, options: 0, universe: 1, start_code: 0, slots: &[0; 4] });
        assert!(parse(&bytes).is_ok());
        bytes[20] = 9;
        assert_eq!(parse(&bytes).unwrap_err(), "root vector");
        assert!(parse(&bytes[..50]).is_err());
    }
}
