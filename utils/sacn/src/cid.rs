// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The CID: the component identifier of a source, a UUID (RFC 4122) of 16 bytes in the root layer.
//!
//! Why a separate file: a CID is made once and kept (E1.31 §5.6: "shall be the same for the life of the component"),
//! so the caller saves its text form and reads it back.

use std::fmt;

/// A CID: 16 bytes, network order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cid(pub [u8; 16]);

impl Cid {
    /// Makes a new random CID (UUID version 4). It reads /dev/urandom; without it, it mixes the time, the process
    /// id and a counter (still unique enough for one Tap, and kept after the first run).
    pub fn random() -> Cid {
        let mut b = [0u8; 16];
        let ok = std::fs::File::open("/dev/urandom").and_then(|mut f| std::io::Read::read_exact(&mut f, &mut b)).is_ok();
        if !ok {
            use std::sync::atomic::{AtomicU64, Ordering};
            static N: AtomicU64 = AtomicU64::new(0);
            let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0) as u64;
            let mut x = t ^ ((std::process::id() as u64) << 32) ^ N.fetch_add(1, Ordering::Relaxed).wrapping_mul(0x9E37_79B9_7F4A_7C15);
            for c in b.iter_mut() {
                // xorshift64*
                x ^= x >> 12;
                x ^= x << 25;
                x ^= x >> 27;
                *c = (x.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 56) as u8;
            }
        }
        b[6] = (b[6] & 0x0f) | 0x40; // version 4
        b[8] = (b[8] & 0x3f) | 0x80; // RFC 4122 variant
        Cid(b)
    }

    /// Reads a CID from its text form (32 hex digits, hyphens anywhere). None when it is not one.
    pub fn parse(s: &str) -> Option<Cid> {
        let hex: Vec<u8> = s.bytes().filter(|c| *c != b'-').collect();
        if hex.len() != 32 {
            return None;
        }
        let nib = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
        let mut b = [0u8; 16];
        for (i, out) in b.iter_mut().enumerate() {
            *out = (nib(hex[2 * i])? << 4) | nib(hex[2 * i + 1])?;
        }
        Some(Cid(b))
    }
}

impl fmt::Display for Cid {
    /// Writes 8-4-4-4-12 lower-case hex.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (i, x) in self.0.iter().enumerate() {
            if [4, 6, 8, 10].contains(&i) {
                write!(f, "-")?;
            }
            write!(f, "{x:02x}")?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A CID goes to text and back; a random one is version 4 and two are different.
    #[test]
    fn text_round_trip_and_version() {
        let c = Cid::random();
        assert_eq!(Cid::parse(&c.to_string()), Some(c));
        assert_eq!(c.0[6] >> 4, 4);
        assert_eq!(c.0[8] >> 6, 2);
        assert_ne!(Cid::random(), c);
        assert_eq!(Cid::parse("ef07c8dd-7f5e-4a7b-9a3c-0123456789ab").unwrap().to_string(), "ef07c8dd-7f5e-4a7b-9a3c-0123456789ab");
        assert!(Cid::parse("nope").is_none());
    }
}
