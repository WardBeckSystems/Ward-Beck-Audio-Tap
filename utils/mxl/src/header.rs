// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The binary headers: the 64-byte ring.header of a Ward-Beck flow and the 2064-byte MXL (Media eXchange Layer) data header.
//!
//! Why a separate file: the byte layout of the headers is one job, apart from the flow's files and maps (files.rs).
//! lib.rs re-exports all items. Users: files.rs, read.rs, apps/mxl and the readers in other crates.

use super::*;

/// Packs the 64-byte ring.header (`<IIIIQQIIIIII8s`, little-endian). Bytes 12 … 15 and 56 … 63 stay zero.
///
/// Why: each flow starts its ring.header with these bytes, and readers in other processes decode them.
#[allow(clippy::too_many_arguments)]
pub fn pack_header(
    write_head: u32,
    write_sequence: u64,
    tai_nanoseconds: u64,
    overrun: u32,
    underrun: u32,
    quantum: u32,
    sample_rate: u32,
    channel_count: u32,
    buffer_length: u32,
) -> [u8; HEADER_SIZE] {
    let mut header = [0u8; HEADER_SIZE];
    header[0..4].copy_from_slice(&HEADER_MAGIC.to_le_bytes());
    header[4..8].copy_from_slice(&1u32.to_le_bytes());
    header[8..12].copy_from_slice(&write_head.to_le_bytes());
    // 12..16 reserved1 = 0
    header[16..24].copy_from_slice(&write_sequence.to_le_bytes());
    header[24..32].copy_from_slice(&tai_nanoseconds.to_le_bytes());
    header[32..36].copy_from_slice(&overrun.to_le_bytes());
    header[36..40].copy_from_slice(&underrun.to_le_bytes());
    header[40..44].copy_from_slice(&quantum.to_le_bytes());
    header[44..48].copy_from_slice(&sample_rate.to_le_bytes());
    header[48..52].copy_from_slice(&channel_count.to_le_bytes());
    header[52..56].copy_from_slice(&buffer_length.to_le_bytes());
    header
}

/// The decoded fields of a ring.header. Why: the API (Application Programming Interface) and the readers use the fields by name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RingHeader {
    pub magic: u32,
    pub version: u32,
    pub write_head: u32,
    pub write_seq: u64,
    pub tai_timestamp_ns: u64,
    pub overrun_count: u32,
    pub underrun_count: u32,
    pub quantum: u32,
    pub sample_rate: u32,
    pub channel_count: u32,
    pub buffer_length: u32,
}

/// Decodes a 64-byte ring.header. The slice must hold at least 56 bytes.
///
/// Why: `MxlFlow::header` and the readers of other flows decode the header with it.
pub fn unpack_header(bytes: &[u8]) -> RingHeader {
    let unsigned_32_at = |offset: usize| u32::from_le_bytes([bytes[offset], bytes[offset + 1], bytes[offset + 2], bytes[offset + 3]]);
    let unsigned_64_at = |offset: usize| {
        let mut word = [0u8; 8];
        word.copy_from_slice(&bytes[offset..offset + 8]);
        u64::from_le_bytes(word)
    };
    RingHeader {
        magic: unsigned_32_at(0),
        version: unsigned_32_at(4),
        write_head: unsigned_32_at(8),
        write_seq: unsigned_64_at(16),
        tai_timestamp_ns: unsigned_64_at(24),
        overrun_count: unsigned_32_at(32),
        underrun_count: unsigned_32_at(36),
        quantum: unsigned_32_at(40),
        sample_rate: unsigned_32_at(44),
        channel_count: unsigned_32_at(48),
        buffer_length: unsigned_32_at(52),
    }
}

/// Parses a UUID (Universally Unique Identifier) string into its 16 big-endian bytes (Python uuid.UUID(s).bytes).
/// It accepts the "urn:" and "uuid:" prefixes, dashes and braces.
///
/// Why: the MXL data header holds the flow id as 16 bytes.
pub fn uuid_bytes(text: &str) -> Option<[u8; 16]> {
    let mut trimmed = text.trim();
    if let Some(rest) = trimmed.strip_prefix("urn:") {
        trimmed = rest;
    }
    if let Some(rest) = trimmed.strip_prefix("uuid:") {
        trimmed = rest;
    }
    let digits: String = trimmed.chars().filter(|character| !matches!(character, '-' | '{' | '}')).collect();
    if digits.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    for byte_index in 0..16 {
        out[byte_index] = u8::from_str_radix(&digits[byte_index * 2..byte_index * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// Makes the standard 2064-byte MXL data header.
///
/// Why: CBC (Canadian Broadcasting Corporation) and EBU (European Broadcasting Union) DMF (Dynamic Media Facility (EBU)) readers read a flow only when it has this header.
pub fn create_mxl_data_header(
    flow_uuid: &str,
    channel_count: u32,
    sample_rate: u64,
    quantum: u32,
    buffer_length: u32,
) -> Vec<u8> {
    let mut raw = vec![0u8; 2064];
    let put = |raw: &mut Vec<u8>, offset: usize, bytes: &[u8]| raw[offset..offset + bytes.len()].copy_from_slice(bytes);
    put(&mut raw, 0, &1u32.to_le_bytes());
    put(&mut raw, 4, &2048u32.to_le_bytes());
    put(&mut raw, 8, &uuid_bytes(flow_uuid).unwrap_or([0u8; 16]));
    put(&mut raw, 0x18, &2u64.to_le_bytes()); // The continuous format.
    put(&mut raw, 0x20, &sample_rate.to_le_bytes()); // The numerator of grainRate.
    put(&mut raw, 0x28, &1u64.to_le_bytes()); // The denominator of grainRate.
    put(&mut raw, 0x30, &quantum.to_le_bytes()); // maxSyncBatchSizeHint
    put(&mut raw, 0x34, &quantum.to_le_bytes()); // maxCommitBatchSizeHint
    put(&mut raw, 0x38, &0xFFFF_FFFF_0000_0000u64.to_le_bytes());
    put(&mut raw, 0x88, &channel_count.to_le_bytes());
    put(&mut raw, 0x8C, &buffer_length.to_le_bytes());
    let now_nanoseconds = current_tai_ns();
    put(&mut raw, 0xD0, &now_nanoseconds.to_le_bytes());
    put(&mut raw, 0xD8, &now_nanoseconds.to_le_bytes());
    // At 0x800: write_head = 0 (u64), write_seq = 0 (u32). These bytes are already zero.
    raw
}
