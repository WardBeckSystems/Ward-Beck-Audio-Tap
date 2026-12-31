// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The arithmetic of the 90 kHz clock of SCTE (Society of Cable Telecommunications Engineers) 35. A time is 33 bits wide, so it returns to zero about every 26.5 hours.

use std::time::Duration;

/// The ticks of one second.
pub const TICKS_PER_SECOND: u64 = 90_000;
/// The bits of a time. Why: a sum of times keeps only these; the carry is ignored (SCTE 35, pts_adjustment).
pub const TIME_MASK: u64 = (1 << 33) - 1;

/// Adds two times, with the wrap at 33 bits.
pub fn add_ticks(time: u64, offset: u64) -> u64 {
    time.wrapping_add(offset) & TIME_MASK
}

/// Gives the length of time of a number of ticks, to the nearest nanosecond.
pub fn duration_from_ticks(ticks: u64) -> Duration {
    let nanoseconds = ((ticks % TICKS_PER_SECOND) * 1_000_000_000 + TICKS_PER_SECOND / 2) / TICKS_PER_SECOND;
    Duration::from_secs(ticks / TICKS_PER_SECOND) + Duration::from_nanos(nanoseconds)
}

/// Gives the ticks of a length of time, to the nearest tick. It stops at the largest number.
pub fn ticks_from_duration(duration: Duration) -> u64 {
    let part = (u64::from(duration.subsec_nanos()) * TICKS_PER_SECOND + 500_000_000) / 1_000_000_000;
    duration.as_secs().saturating_mul(TICKS_PER_SECOND).saturating_add(part)
}

/// Which way a splice goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    /// Out of the programme, into a break.
    Out,
    /// Back into the programme.
    In,
}
