// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The CID (Component Identifier): the component identifier of a source, a UUID (Universally Unique Identifier)
//! (RFC (Request for Comments) 4122) of 16 bytes in the root layer.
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
        let mut bytes = [0u8; 16];
        let ok = std::fs::File::open("/dev/urandom").and_then(|mut random_file| std::io::Read::read_exact(&mut random_file, &mut bytes)).is_ok();
        if !ok {
            use std::sync::atomic::{AtomicU64, Ordering};
            static FALLBACK_COUNT: AtomicU64 = AtomicU64::new(0);
            let nanoseconds = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|since_epoch| since_epoch.as_nanos())
                .unwrap_or(0) as u64;
            let mut state = nanoseconds
                ^ ((std::process::id() as u64) << 32)
                ^ FALLBACK_COUNT.fetch_add(1, Ordering::Relaxed).wrapping_mul(0x9E37_79B9_7F4A_7C15);
            for byte in bytes.iter_mut() {
                // xorshift64* (the exclusive-or shift generator with a multiply)
                state ^= state >> 12;
                state ^= state << 25;
                state ^= state >> 27;
                *byte = (state.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 56) as u8;
            }
        }
        bytes[6] = (bytes[6] & 0x0f) | 0x40; // version 4
        bytes[8] = (bytes[8] & 0x3f) | 0x80; // RFC 4122 variant
        Cid(bytes)
    }

    /// Reads a CID from its text form (32 hexadecimal digits, hyphens anywhere). None when it is not one.
    pub fn parse(text: &str) -> Option<Cid> {
        let digits: Vec<u8> = text.bytes().filter(|character| *character != b'-').collect();
        if digits.len() != 32 {
            return None;
        }
        let nibble = |character: u8| (character as char).to_digit(16).map(|value| value as u8);
        let mut bytes = [0u8; 16];
        for (byte_index, out) in bytes.iter_mut().enumerate() {
            *out = (nibble(digits[2 * byte_index])? << 4) | nibble(digits[2 * byte_index + 1])?;
        }
        Some(Cid(bytes))
    }
}

impl fmt::Display for Cid {
    /// Writes 8-4-4-4-12 lower-case hexadecimal.
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (byte_index, byte) in self.0.iter().enumerate() {
            if [4, 6, 8, 10].contains(&byte_index) {
                write!(formatter, "-")?;
            }
            write!(formatter, "{byte:02x}")?;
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
        let component = Cid::random();
        assert_eq!(Cid::parse(&component.to_string()), Some(component));
        assert_eq!(component.0[6] >> 4, 4);
        assert_eq!(component.0[8] >> 6, 2);
        assert_ne!(Cid::random(), component);
        assert_eq!(Cid::parse("ef07c8dd-7f5e-4a7b-9a3c-0123456789ab").unwrap().to_string(), "ef07c8dd-7f5e-4a7b-9a3c-0123456789ab");
        assert!(Cid::parse("nope").is_none());
    }
}
