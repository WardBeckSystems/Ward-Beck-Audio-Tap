// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! A rate limit for each network source: a token bucket per sender, in a table with a fixed maximum.
//!
//! Why a separate file: any host on the media network can send as many packets as it likes. The listeners of SAP
//! (Session Announcement Protocol) and PTP (Precision Time Protocol) ask here before they decode a packet.

use std::collections::HashMap;

/// The most senders with a bucket of their own. Why: a sender can put a false address on each packet, thus the table
/// must not grow with the addresses. The senders past this number share one bucket.
pub const MAXIMUM_SOURCES: usize = 256;

/// The packets that one sender can still send, and the time of its last packet.
#[derive(Debug, Clone, Copy)]
struct Bucket {
    tokens: f64,
    last: f64,
}

impl Bucket {
    /// Adds the tokens of the time that went by, to at most `burst`. A clock that steps back adds none.
    fn refill(&mut self, burst: f64, per_second: f64, now: f64) {
        self.tokens = (self.tokens + (now - self.last).max(0.0) * per_second).min(burst);
        self.last = now;
    }
}

/// Lets each sender send `burst` packets at one time, then `per_second` packets each second.
#[derive(Debug, Clone)]
pub struct SourceLimiter {
    burst: f64,
    per_second: f64,
    sources: HashMap<String, Bucket>,
    others: Bucket,
}

impl SourceLimiter {
    /// Makes a limiter with no sender yet.
    pub fn new(burst: u32, per_second: u32) -> Self {
        let burst = f64::from(burst);
        SourceLimiter { burst, per_second: f64::from(per_second), sources: HashMap::new(), others: Bucket { tokens: burst, last: 0.0 } }
    }

    /// Takes one packet of `source` at the time `now` (seconds). Gives false when the packet must be dropped.
    pub fn admit(&mut self, source: &str, now: f64) -> bool {
        let (burst, per_second) = (self.burst, self.per_second);
        if !self.sources.contains_key(source) && self.sources.len() >= MAXIMUM_SOURCES {
            // A sender whose bucket is full again is the same as a new sender, thus it can leave the table.
            self.sources.retain(|_, bucket| bucket.tokens + (now - bucket.last).max(0.0) * per_second < burst);
        }
        let bucket = if self.sources.contains_key(source) || self.sources.len() < MAXIMUM_SOURCES {
            self.sources.entry(source.to_string()).or_insert(Bucket { tokens: burst, last: now })
        } else {
            &mut self.others
        };
        bucket.refill(burst, per_second, now);
        if bucket.tokens < 1.0 {
            return false;
        }
        bucket.tokens -= 1.0;
        true
    }

    /// Gives the number of senders with a bucket of their own. Why: the tests check that the table has a limit.
    pub fn source_count(&self) -> usize {
        self.sources.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_source_has_its_own_limit_that_refills() {
        let mut limiter = SourceLimiter::new(3, 1);
        assert_eq!((0..5).filter(|_| limiter.admit("10.0.0.1", 100.0)).count(), 3);
        assert!(limiter.admit("10.0.0.2", 100.0), "another source is not held back");
        assert!(limiter.admit("10.0.0.1", 101.0), "one second gives one packet back");
        assert!(!limiter.admit("10.0.0.1", 101.0));
        assert!(!limiter.admit("10.0.0.1", 50.0), "a clock that steps back gives nothing");
    }

    #[test]
    fn the_source_table_has_a_maximum() {
        let mut limiter = SourceLimiter::new(2, 1);
        let admitted = (0..10_000).filter(|source_number| limiter.admit(&format!("source {source_number}"), 100.0)).count();
        assert_eq!(limiter.source_count(), MAXIMUM_SOURCES);
        assert_eq!(admitted, MAXIMUM_SOURCES + 2, "the sources past the maximum share one bucket");
        assert!(limiter.admit("late source", 200.0), "idle sources leave the table");
        assert_eq!(limiter.source_count(), 1);
    }
}
