// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The binary headers: the 64-byte ring.header of a Ward-Beck flow and the 2064-byte MXL data header.
//!
//! Why a separate file: the byte layout of the headers is one job, apart from the flow's files and maps (flow.rs).
//! lib.rs re-exports all items. Users: flow.rs, view.rs, apps/mxl and the readers in other crates.

use super::*;

/// Packs the 64-byte ring.header (`<IIIIQQIIIIII8s`, little-endian). Bytes 12 … 15 and 56 … 63 stay zero.
///
/// Why: each flow starts its ring.header with these bytes, and readers in other processes decode them.
#[allow(clippy::too_many_arguments)]
pub fn pack_header(
    write_head: u32,
    write_seq: u64,
    tai_ns: u64,
    overrun: u32,
    underrun: u32,
    quantum: u32,
    sample_rate: u32,
    channel_count: u32,
    buffer_length: u32,
) -> [u8; HEADER_SIZE] {
    let mut h = [0u8; HEADER_SIZE];
    h[0..4].copy_from_slice(&HEADER_MAGIC.to_le_bytes());
    h[4..8].copy_from_slice(&1u32.to_le_bytes());
    h[8..12].copy_from_slice(&write_head.to_le_bytes());
    // 12..16 reserved1 = 0
    h[16..24].copy_from_slice(&write_seq.to_le_bytes());
    h[24..32].copy_from_slice(&tai_ns.to_le_bytes());
    h[32..36].copy_from_slice(&overrun.to_le_bytes());
    h[36..40].copy_from_slice(&underrun.to_le_bytes());
    h[40..44].copy_from_slice(&quantum.to_le_bytes());
    h[44..48].copy_from_slice(&sample_rate.to_le_bytes());
    h[48..52].copy_from_slice(&channel_count.to_le_bytes());
    h[52..56].copy_from_slice(&buffer_length.to_le_bytes());
    h
}

/// The decoded fields of a ring.header. Why: the API and the readers use the fields by name.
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
pub fn unpack_header(h: &[u8]) -> RingHeader {
    let u32at = |o: usize| u32::from_le_bytes([h[o], h[o + 1], h[o + 2], h[o + 3]]);
    let u64at = |o: usize| {
        let mut b = [0u8; 8];
        b.copy_from_slice(&h[o..o + 8]);
        u64::from_le_bytes(b)
    };
    RingHeader {
        magic: u32at(0),
        version: u32at(4),
        write_head: u32at(8),
        write_seq: u64at(16),
        tai_timestamp_ns: u64at(24),
        overrun_count: u32at(32),
        underrun_count: u32at(36),
        quantum: u32at(40),
        sample_rate: u32at(44),
        channel_count: u32at(48),
        buffer_length: u32at(52),
    }
}

/// Parses a UUID string into its 16 big-endian bytes (Python uuid.UUID(s).bytes).
/// It accepts the "urn:" and "uuid:" prefixes, dashes and braces.
///
/// Why: the MXL data header holds the flow id as 16 bytes.
pub fn uuid_bytes(s: &str) -> Option<[u8; 16]> {
    let mut t = s.trim();
    if let Some(r) = t.strip_prefix("urn:") {
        t = r;
    }
    if let Some(r) = t.strip_prefix("uuid:") {
        t = r;
    }
    let hex: String = t.chars().filter(|c| !matches!(c, '-' | '{' | '}')).collect();
    if hex.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    for i in 0..16 {
        out[i] = u8::from_str_radix(&hex[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(out)
}

/// Makes the standard 2064-byte MXL data header.
///
/// Why: CBC and EBU DMF readers read a flow only when it has this header.
pub fn create_mxl_data_header(
    flow_uuid: &str,
    channel_count: u32,
    sample_rate: u64,
    quantum: u32,
    buffer_length: u32,
) -> Vec<u8> {
    let mut raw = vec![0u8; 2064];
    let put = |raw: &mut Vec<u8>, off: usize, b: &[u8]| raw[off..off + b.len()].copy_from_slice(b);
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
    let now_ns = current_tai_ns();
    put(&mut raw, 0xD0, &now_ns.to_le_bytes());
    put(&mut raw, 0xD8, &now_ns.to_le_bytes());
    // At 0x800: write_head = 0 (u64), write_seq = 0 (u32). These bytes are already zero.
    raw
}
