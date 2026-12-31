// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The clock of the station: the time zone of this computer, and the broadcast day, which can end after midnight.

use time::format_description::well_known::Rfc3339;
use time::{Date, Month, OffsetDateTime, UtcOffset};
use wbs_broadcast_log::ClockTime;

pub(crate) const SECONDS_IN_A_DAY: i64 = 86_400;

/// Gives the distance of the local zone from UTC (Coordinated Universal Time) at `seconds` since 1970, in seconds to the
/// east. None: the system does not tell, or the computer has no such call.
fn distance_at(seconds: i64) -> Option<i32> {
    #[cfg(unix)]
    {
        let moment = seconds as libc::time_t;
        // SAFETY: a zeroed `tm` is a valid one, and localtime_r writes only into it.
        let mut parts: libc::tm = unsafe { std::mem::zeroed() };
        let is_known = unsafe { !libc::localtime_r(&moment, &mut parts).is_null() };
        #[allow(clippy::unnecessary_cast)] // the type is another one on a computer of 32 bits
        return is_known.then_some(parts.tm_gmtoff as i32);
    }
    #[cfg(windows)]
    {
        extern "C" {
            /// Reads the parts as UTC and gives the seconds since 1970.
            fn _mkgmtime64(parts: *mut libc::tm) -> i64;
        }
        let moment = seconds as libc::time_t;
        // SAFETY: a zeroed `tm` is a valid one, and both calls write only into it.
        unsafe {
            let mut parts: libc::tm = std::mem::zeroed();
            return (libc::localtime_s(&mut parts, &moment) == 0).then(|| (_mkgmtime64(&mut parts) - seconds) as i32);
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = seconds;
        None
    }
}

/// A moment with the distance of the local clock from UTC, to the millisecond. It is written as `2026-12-31T23:59:58.25-05:00`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct LocalTime(OffsetDateTime);

impl LocalTime {
    /// Gives the moment `nanoseconds` after 1970 (UTC) on the clock of this computer. UTC when the system does not tell its zone.
    pub fn of(nanoseconds: u64) -> Option<LocalTime> {
        let milliseconds = i128::from(nanoseconds / 1_000_000);
        let moment = OffsetDateTime::from_unix_timestamp_nanos(milliseconds * 1_000_000).ok()?;
        let distance = distance_at(moment.unix_timestamp()).and_then(|seconds| UtcOffset::from_whole_seconds(seconds).ok()).unwrap_or(UtcOffset::UTC);
        Some(LocalTime(moment.to_offset(distance)))
    }

    pub fn parse(text: &str) -> Option<LocalTime> {
        OffsetDateTime::parse(text, &Rfc3339).ok().map(LocalTime)
    }

    /// Gives the same moment on the clock of this computer.
    pub(crate) fn here(self) -> Option<LocalTime> {
        LocalTime::of(u64::try_from(self.0.unix_timestamp_nanos()).ok()?)
    }

    pub fn text(self) -> String {
        self.0.format(&Rfc3339).unwrap_or_default()
    }

    /// Gives the milliseconds that the clock on the wall shows, counted from the midnight that starts 1970 on that clock.
    pub(crate) fn on_the_wall(self) -> i64 {
        (self.0.unix_timestamp() + i64::from(self.0.offset().whole_seconds())) * 1000 + i64::from(self.0.millisecond())
    }

    /// `2026-12-31`.
    pub(crate) fn date(self) -> String {
        date_text(self.0.date())
    }

    /// `23:59:58-05:00`.
    pub(crate) fn time_with_distance(self) -> String {
        let (hours, minutes, _) = self.0.offset().as_hms();
        let sign = if self.0.offset().is_negative() { '-' } else { '+' };
        format!("{:02}:{:02}:{:02}{sign}{:02}:{:02}", self.0.hour(), self.0.minute(), self.0.second(), hours.abs(), minutes.abs())
    }
}

/// Gives the distance of the clock of this computer from UTC at the time `time` of the date `date` on that clock, as
/// `-05:00`. `+00:00` when the system does not tell its zone, as `LocalTime::of` does. In the hour that comes twice when
/// the clocks go back, it is one of the two.
pub(crate) fn distance_on_the_wall(date: &str, time: ClockTime) -> String {
    let wall = midnight_of(date).unwrap_or(0) + i64::from(time.seconds());
    let first = distance_at(wall).unwrap_or(0);
    let distance = distance_at(wall - i64::from(first)).unwrap_or(0);
    let sign = if distance < 0 { '-' } else { '+' };
    format!("{sign}{:02}:{:02}", distance.abs() / 3600, distance.abs() / 60 % 60)
}

fn date_text(date: Date) -> String {
    format!("{:04}-{:02}-{:02}", date.year(), u8::from(date.month()), date.day())
}

/// Gives the seconds on the wall at the midnight that starts the day `text` (`2026-12-31`).
fn midnight_of(text: &str) -> Option<i64> {
    let mut parts = text.split('-');
    let (year, month, day) = (parts.next()?, parts.next()?, parts.next()?);
    if text.len() != 10 || parts.next().is_some() {
        return None;
    }
    let month = Month::try_from(month.parse::<u8>().ok()?).ok()?;
    let date = Date::from_calendar_date(year.parse().ok()?, month, day.parse().ok()?).ok()?;
    Some(date.midnight().assume_utc().unix_timestamp())
}

/// One broadcast day: from its start to the same time on the next date, on the clock on the wall.
#[derive(Clone, Debug, PartialEq)]
pub struct BroadcastDay {
    /// The date on which it starts.
    pub date: String,
    start: i64,
}

impl BroadcastDay {
    /// `day_start` None: it starts at midnight. None as the answer: `date` is no date, or `day_start` is not on it.
    pub fn new(date: &str, day_start: Option<ClockTime>) -> Option<BroadcastDay> {
        let start = i64::from(day_start.map_or(0, ClockTime::seconds));
        let midnight = midnight_of(date)?;
        (start < SECONDS_IN_A_DAY).then(|| BroadcastDay { date: date.into(), start: midnight + start })
    }

    /// Gives the milliseconds on the wall that are in the day.
    pub(crate) fn milliseconds(&self) -> std::ops::Range<i64> {
        self.start * 1000..(self.start + SECONDS_IN_A_DAY) * 1000
    }

    /// Gives the milliseconds on the wall at the clock time `time` of the date `date`.
    pub(crate) fn on_the_wall(date: &str, time: ClockTime) -> Option<i64> {
        Some((midnight_of(date)? + i64::from(time.seconds())) * 1000)
    }

    pub fn holds(&self, time: LocalTime) -> bool {
        self.milliseconds().contains(&time.on_the_wall())
    }
}
