// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The clock of a flow: the lock of its write head to TAI (International Atomic Time) and its dropout counters.
//!
//! Why a separate file: where a block goes in time, and what counts as a dropout, is one job, apart from the samples
//! (write.rs) and the files (files.rs).

use super::*;

/// The maximum slip of a writer from the clock, in seconds. A writer that slips further is set back to the clock.
///
/// Why: small slips stay, so that the audio has no gaps; large slips go, so that the ring stays on TAI.
#[doc(hidden)]
pub const CLOCK_SLIP_MAXIMUM_SECONDS: f64 = 0.050;

/// The longest slip that counts as a dropout, in seconds. A longer one is a writer that stopped and started again.
///
/// Why: a Tap that wakes (wbs_common::demand) or a generator turned on must not count as a dropout (Tap #17).
#[doc(hidden)]
pub const DROPOUT_MAXIMUM_SECONDS: f64 = 1.0;

/// Gives the ring position of the sample at TAI time `tai_nanoseconds`: the MXL (Media eXchange Layer) media time, (TAI × rate) modulo
/// length.
///
/// Why: with a 10 second ring, the head crosses position 0 at each TAI second that ends in 0. Thus the spokes 0 … 9 of
/// the eye are on the downbeat of each second.
pub fn clock_position(tai_nanoseconds: u64, sample_rate: u32, buffer_length: usize) -> usize {
    let index = (tai_nanoseconds as u128 * sample_rate as u128) / 1_000_000_000u128;
    (index % buffer_length as u128) as usize
}

/// The start value of the clock lock of new flows. New flows lock their head to the TAI clock.
///
/// Why: the unit tests of a writer build this library with the feature `unlocked-clock` (a dev-dependency). Their
/// samples then go where the test puts them.
static CLOCK_LOCK: AtomicBool = AtomicBool::new(!cfg!(any(test, feature = "unlocked-clock")));

/// The clock lock and the dropout counters of one flow.
pub(crate) struct FlowClock {
    /// The write head is phase-locked to TAI, see `clock_position`. It is off in unit tests, which count frames from 0.
    pub locked: AtomicBool,
    overrun_count: AtomicU32,
    underrun_count: AtomicU32,
}

/// The place of the clock for a block, when the head of the writer is more than `CLOCK_SLIP_MAXIMUM_SECONDS` from it.
pub(crate) struct Slip {
    /// The ring position where the block belongs now.
    pub head: usize,
    /// How far the writer is from it.
    pub seconds: f64,
    /// The writer is ahead of the clock (else behind it).
    pub ahead: bool,
}

impl FlowClock {
    /// Gives the clock of a new flow, with no dropout.
    pub(crate) fn new() -> FlowClock {
        FlowClock { locked: AtomicBool::new(CLOCK_LOCK.load(Ordering::Relaxed)), overrun_count: AtomicU32::new(0), underrun_count: AtomicU32::new(0) }
    }

    /// Gives the number of overruns of the writer.
    pub(crate) fn overruns(&self) -> u32 {
        self.overrun_count.load(Ordering::Relaxed)
    }

    /// Gives the number of underruns of the writer.
    pub(crate) fn underruns(&self) -> u32 {
        self.underrun_count.load(Ordering::Relaxed)
    }

    /// Gives the slip of a writer at `head` with `frame_count` new frames, or None when the head is locked off or near
    /// enough to the clock.
    pub(crate) fn slip(&self, head: usize, frame_count: usize, sample_rate: u32, ring_length: usize) -> Option<Slip> {
        if !self.locked.load(Ordering::Relaxed) {
            return None;
        }
        // These frames end now. Their place is immediately behind the clock's ring position.
        let now = clock_position(current_tai_ns(), sample_rate, ring_length);
        let want = (now + ring_length - frame_count % ring_length) % ring_length;
        let ahead = (head as i64 - want as i64).rem_euclid(ring_length as i64);
        let behind = ring_length as i64 - ahead;
        let seconds = ahead.min(behind) as f64 / sample_rate as f64;
        (seconds > CLOCK_SLIP_MAXIMUM_SECONDS).then_some(Slip { head: want, seconds, ahead: ahead < behind })
    }

    /// Counts one dropout of the writer: an overrun (`ahead`: the writer wrote past the clock) or an underrun (it fell
    /// behind), in the atomics and in the shared header of `maps` (bytes 32 and 36).
    ///
    /// Why: the counts must reach readers in other processes (one process per rack) and the API (Application Programming Interface).
    pub(crate) fn count_dropout(&self, maps: &Maps, ahead: bool) {
        let (counter, offset) = if ahead { (&self.overrun_count, 32) } else { (&self.underrun_count, 36) };
        let total = counter.fetch_add(1, Ordering::Relaxed).wrapping_add(1);
        unsafe { std::ptr::copy_nonoverlapping(total.to_le_bytes().as_ptr(), maps.header_writer.add(offset), 4) };
    }
}
