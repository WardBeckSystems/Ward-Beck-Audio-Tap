// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The spectrolith data ring: the file that the worker writes and the plugin (and any page) reads. Standard library
//! only, so that the worker (apps/spectrolith/worker, outside the workspace) and the plugin share this one file.
//!
//! `spectrolith.ring`, little-endian:
//!
//! ```text
//! 0     header, HEADER bytes (the offsets below)
//! 256   slot 0, slot 1 … SLOTS slots of slot_bytes(flows, spectra) each:
//!         u64 sequence (the grain), u64 TAI (International Atomic Time) nanoseconds of the grain,
//!         flows × RECORD f32: M, S, I (LUFS (Loudness Units relative to Full Scale); NONE = none yet), peak dBFS of the grain, mean square of the grain
//!                             (K-weighted, channels weighted), new samples, channels, true peak in decibels true peak (decibels true peak) of the grain
//!                             (BS.1770-4 Annex 2, 4x oversampled; NONE = silence; XTM (Ward-Beck XTM console) issue 116)
//!         spectra × BINS f32: amplitude of each bin of the newest FRAME samples (a full-scale sine = 1.0)
//! ```
//!
//! `flows.json` beside it: `{"gen": n, "flows": [{"id", "domain", "channels", "rate", "spectrum": index or null}]}`;
//! the header's generation says which list the slots follow.
//!
//! A reader takes the sequence from the header, the slot `sequence % SLOTS`, and checks that the slot's own sequence is that sequence before
//! and after it copies (the writer is three grains away from that slot).
//!
//! Why: GPU (Graphics Processing Unit) audit R.1: the worker gives the spectra and the meter values of every flow back as a data ring, as the
//! flows themselves are rings; the Tap and the page read it without asking the worker anything.

/// "SPL1". Why: a reader checks it.
pub const MAGIC: u32 = 0x5350_4C31;
pub const VERSION: u32 = 1;
/// Bytes of the header. Why: the slots start here, aligned.
pub const HEADER: usize = 256;
/// Slots in the ring. Why: a reader has three grains (60 milliseconds) to copy a slot.
pub const SLOTS: usize = 4;
/// f32 values of each flow's record.
pub const RECORD: usize = 8;
/// Bins of a spectrum (FRAME 1024: DC to Nyquist).
pub const BINS: usize = 513;
/// The value of a loudness that has no reading yet (JSON (JavaScript Object Notation) has no −∞).
pub const NONE: f32 = -200.0;

// Header offsets.
pub const HEADER_MAGIC: usize = 0;
pub const HEADER_VERSION: usize = 4;
pub const HEADER_FLOWS: usize = 8;
pub const HEADER_SPECTRA: usize = 12;
pub const HEADER_BINS: usize = 16;
pub const HEADER_SLOTS: usize = 20;
pub const HEADER_GRAIN_MICROSECONDS: usize = 24;
/// 1: the GPU path, 0: the CPU (Central Processing Unit) path.
pub const HEADER_BACKEND: usize = 28;
/// u64: the last grain written whole.
pub const HEADER_SEQUENCE: usize = 32;
/// u64: grains run.
pub const HEADER_GRAINS: usize = 40;
/// u64: grain ticks dropped (their time passed while a late grain ran: dropped, not queued).
pub const HEADER_DROPS: usize = 48;
/// u64: grains whose work ran past their own 20 milliseconds.
pub const HEADER_LATE: usize = 56;
/// u64: the work of the last grain, nanoseconds.
pub const HEADER_BUSY_LAST: usize = 64;
/// u64: the longest work of a grain, nanoseconds.
pub const HEADER_BUSY_MAXIMUM: usize = 72;
/// u64: the generation of flows.json.
pub const HEADER_GENERATION: usize = 80;
/// u64: TAI nanoseconds of the last grain.
pub const HEADER_TAI: usize = 88;
/// u64: samples skipped because a flow was more than 3 slots ahead of the reader (after drops).
pub const HEADER_SKIPPED: usize = 96;
/// u32: the sample rate metered.
pub const HEADER_RATE: usize = 104;
/// u32: RECORD.
pub const HEADER_RECORD: usize = 108;
/// u64: the largest lag of a grain's start behind its tick, µs.
pub const HEADER_LAG_MAXIMUM: usize = 112;
/// u64: the sum of the work of all grains, nanoseconds (mean = this / grains).
pub const HEADER_BUSY_SUM: usize = 120;
/// 128 bytes: the path's name (the GPU adapter, or "CPU"), UTF-8, NUL-padded.
pub const HEADER_NAME: usize = 128;

/// Bytes of one slot. Why: the writer and the readers must agree.
pub fn slot_bytes(flows: usize, spectra: usize) -> usize {
    (16 + flows * RECORD * 4 + spectra * BINS * 4).div_ceil(64) * 64
}

/// The byte offset of slot `index`.
pub fn slot_at(index: usize, flows: usize, spectra: usize) -> usize {
    HEADER + index * slot_bytes(flows, spectra)
}

/// Bytes of the whole file.
pub fn file_bytes(flows: usize, spectra: usize) -> usize {
    slot_at(SLOTS, flows, spectra)
}

/// Reads a u32 at `offset`.
pub fn read_unsigned_32(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes(bytes[offset..offset + 4].try_into().unwrap())
}

/// Reads a u64 at `offset`.
pub fn read_unsigned_64(bytes: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes(bytes[offset..offset + 8].try_into().unwrap())
}

/// Reads `count` f32 from `offset`.
pub fn read_floats(bytes: &[u8], offset: usize, count: usize) -> Vec<f32> {
    bytes[offset..offset + count * 4].chunks_exact(4).map(|chunk| f32::from_le_bytes(chunk.try_into().unwrap())).collect()
}
