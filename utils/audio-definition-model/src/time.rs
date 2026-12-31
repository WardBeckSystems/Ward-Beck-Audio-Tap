// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Times, as ITU-R BS.2076-3 section 5.13 lays them out: `hh:mm:ss.zzzzz` in decimal parts of a second, and
//! `hh:mm:ss.zzzzzSfffff` in samples of a rate, which is exact. The second form came with edition 2.

use std::fmt;

/// A time as an exact fraction of seconds. Two times are the same when their fractions have the same value.
#[derive(Clone, Copy, Debug)]
pub struct Time {
    /// The number of parts, and how many of them make a second (a sample rate, or a power of ten).
    parts: u64,
    parts_in_second: u64,
    /// The number of digits after the point. Zero: this is samples of a rate.
    decimals: u32,
}

impl PartialEq for Time {
    fn eq(&self, other: &Time) -> bool {
        u128::from(self.parts) * u128::from(other.parts_in_second) == u128::from(other.parts) * u128::from(self.parts_in_second)
    }
}

/// Reads a number of digits only. Why: `parse` also takes a plus sign.
fn digits(text: &str) -> Option<u64> {
    (!text.is_empty() && text.bytes().all(|byte| byte.is_ascii_digit())).then(|| text.parse().ok())?
}

impl Time {
    /// Gives the time of sample `sample` at `sample_rate`. None: the rate is zero.
    pub fn from_samples(sample: u64, sample_rate: u32) -> Option<Time> {
        (sample_rate > 0).then_some(Time { parts: sample, parts_in_second: sample_rate.into(), decimals: 0 })
    }

    /// Reads a time in one of the two long forms.
    pub fn read(text: &str) -> Result<Time, String> {
        Time::read_parts(text).ok_or_else(|| format!("\"{text}\" is not a time of ITU-R BS.2076"))
    }

    fn read_parts(text: &str) -> Option<Time> {
        let (clock, fraction) = text.split_once('.')?;
        let mut fields = clock.split(':').map(digits);
        let (hours, minutes, seconds) = (fields.next()??, fields.next()??, fields.next()??);
        if fields.next().is_some() || minutes > 59 || seconds > 59 {
            return None;
        }
        let whole = hours.checked_mul(3600)?.checked_add(minutes * 60 + seconds)?;
        let (parts, parts_in_second, decimals) = match fraction.split_once('S') {
            Some((parts, rate)) => (digits(parts)?, digits(rate)?, 0),
            None => (digits(fraction)?, 10u64.checked_pow(fraction.len() as u32)?, fraction.len() as u32),
        };
        if parts >= parts_in_second {
            return None;
        }
        Some(Time { parts: whole.checked_mul(parts_in_second)?.checked_add(parts)?, parts_in_second, decimals })
    }

    /// Gives the sample at `sample_rate` that is nearest to this time.
    pub fn sample(&self, sample_rate: u32) -> u64 {
        let (parts, second) = (u128::from(self.parts), u128::from(self.parts_in_second));
        u64::try_from((parts * u128::from(sample_rate) + second / 2) / second).unwrap_or(u64::MAX)
    }
}

impl fmt::Display for Time {
    fn fmt(&self, formatter: &mut fmt::Formatter) -> fmt::Result {
        let (seconds, parts) = (self.parts / self.parts_in_second, self.parts % self.parts_in_second);
        write!(formatter, "{:02}:{:02}:{:02}.", seconds / 3600, seconds / 60 % 60, seconds % 60)?;
        if self.decimals > 0 {
            return write!(formatter, "{parts:0width$}", width = self.decimals as usize);
        }
        // Section 5.13: as many digits as the rate has.
        let rate = self.parts_in_second.to_string();
        write!(formatter, "{parts:0width$}S{rate}", width = rate.len())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn both_forms_are_read_and_written() {
        for text in ["01:34:16.12000S48000", "01:34:16.25000", "00:00:00.00000", "100:00:00.000000000", "00:00:01.000001S192000"] {
            assert_eq!(Time::read(text).unwrap().to_string(), text);
        }
        assert_eq!(Time::read("01:34:16.12000S48000"), Time::read("01:34:16.25000"), "the example of section 5.13");
        assert_eq!(Time::from_samples(48_001, 48_000).unwrap().to_string(), "00:00:01.00001S48000");
        assert_eq!(Time::read("00:00:01.50000").unwrap().sample(48_000), 72_000);
        assert!(Time::from_samples(1, 0).is_none());
    }

    #[test]
    fn wrong_times_are_refused() {
        for text in ["", "1", "00:00:00", "00:00.5", "00:60:00.0", "00:00:00.48000S48000", "00:00:00.0S0", "-1:00:00.0", "00:00:+1.0", "00:00:00.", "99999999999999999999:00:00.0", "00:00:00.123456789012345678901", "00:00:00.0:0"] {
            assert!(Time::read(text).is_err(), "{text}");
        }
    }
}
