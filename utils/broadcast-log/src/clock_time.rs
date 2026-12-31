// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A local time of a log, as `HH:MM:SS`. It can pass 24:00:00, because a broadcast day can run past midnight.

use serde::{Deserialize, Serialize};
use std::fmt::{Display, Formatter, Result as Written};

pub(crate) const SECONDS_IN_A_DAY: u32 = 86_400;

/// Reads `HH:MM:SS` and gives the seconds.
pub(crate) fn seconds_of(text: &str) -> Option<u32> {
    let bytes = text.as_bytes();
    if bytes.len() != 8 || bytes[2] != b':' || bytes[5] != b':' {
        return None;
    }
    let pair = |at: usize| match (bytes[at], bytes[at + 1]) {
        (tens @ b'0'..=b'9', ones @ b'0'..=b'9') => Some(u32::from(tens - b'0') * 10 + u32::from(ones - b'0')),
        _ => None,
    };
    let (hours, minutes, seconds) = (pair(0)?, pair(3)?, pair(6)?);
    (minutes < 60 && seconds < 60).then_some(hours * 3600 + minutes * 60 + seconds)
}

/// A local time, from 00:00:00 to 47:59:59.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct ClockTime(u32);

impl ClockTime {
    /// Gives the time that is this many seconds after the midnight that starts the day; None from 48 hours on.
    pub fn from_seconds(seconds: u32) -> Option<ClockTime> {
        (seconds < 2 * SECONDS_IN_A_DAY).then_some(ClockTime(seconds))
    }

    pub fn seconds(self) -> u32 {
        self.0
    }
}

impl TryFrom<String> for ClockTime {
    type Error = String;

    fn try_from(text: String) -> Result<ClockTime, String> {
        seconds_of(&text).and_then(ClockTime::from_seconds).ok_or_else(|| format!("{text:?} is not a time from 00:00:00 to 47:59:59"))
    }
}

impl From<ClockTime> for String {
    fn from(time: ClockTime) -> String {
        time.to_string()
    }
}

impl Display for ClockTime {
    fn fmt(&self, text: &mut Formatter) -> Written {
        write!(text, "{:02}:{:02}:{:02}", self.0 / 3600, self.0 / 60 % 60, self.0 % 60)
    }
}
