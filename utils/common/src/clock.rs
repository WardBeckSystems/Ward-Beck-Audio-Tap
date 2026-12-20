// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The clock helpers: Unix time and TAI (International Atomic Time) time.
//!
//! Why a separate file: the time scales are one job. The meter stream, the MXL (Media eXchange Layer) engine and the timecode use them
//! through the re-exports in lib.rs.

/// Gives the seconds since the Unix epoch as f64 (Python: time.time()). Why: the JSON (JavaScript Object Notation) values use this time scale.
pub fn now_f64() -> f64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|since_epoch| since_epoch.as_secs_f64())
        .unwrap_or(0.0)
}

/// The TAI leap-second offset (SMPTE (Society of Motion Picture and Television Engineers) 2059-1): TAI is now
/// UTC (Coordinated Universal Time) + 37 seconds. Why: MXL and PTP (Precision Time Protocol) use TAI.
pub const TAI_OFFSET_SEC: f64 = 37.0;

/// Gives the nanoseconds on the TAI time scale (Python: current_tai_ns, UTC + 37 seconds). Why: the MXL heads carry TAI time.
pub fn current_tai_ns() -> u64 {
    ((now_f64() + TAI_OFFSET_SEC) * 1_000_000_000.0) as u64
}
