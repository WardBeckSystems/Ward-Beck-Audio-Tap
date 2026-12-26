// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! G.711, the telephone codec: one byte a sample at 8 kilohertz, A-law (PCMA) or mu-law (PCMU).
//! PCM (Pulse Code Modulation): PCMA and PCMU are its A-law and mu-law forms.

/// The two forms of G.711, by the payload type that RFC 3551 gives each.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Law {
    MuLaw,
    ALaw,
}

impl Law {
    /// The static payload type (0 = PCMU, 8 = PCMA).
    pub fn payload_type(self) -> u8 {
        match self {
            Law::MuLaw => 0,
            Law::ALaw => 8,
        }
    }

    /// The encoding name of the SDP (Session Description Protocol) line.
    pub fn name(self) -> &'static str {
        match self {
            Law::MuLaw => "PCMU",
            Law::ALaw => "PCMA",
        }
    }

    /// One linear 16 bit sample to one G.711 byte.
    pub fn encode(self, sample: i16) -> u8 {
        match self {
            Law::MuLaw => {
                let sign = if sample < 0 { 0x80u8 } else { 0 };
                let magnitude = (i32::from(sample).abs().min(32635)) + 0x84;
                let segment = (31 - magnitude.leading_zeros()) as u8 - 7;
                let step = ((magnitude >> (segment + 3)) & 0x0F) as u8;
                !(sign | (segment << 4) | step)
            }
            Law::ALaw => {
                let sign = if sample >= 0 { 0x80u8 } else { 0 };
                let magnitude = if sample >= 0 { i32::from(sample) } else { -i32::from(sample) - 1 };
                let segment = if magnitude < 256 { 0 } else { (31 - magnitude.leading_zeros()) as u8 - 7 };
                let step = ((magnitude >> if segment == 0 { 4 } else { segment + 3 }) & 0x0F) as u8;
                (sign | (segment << 4) | step) ^ 0x55
            }
        }
    }

    /// One G.711 byte to one linear 16 bit sample.
    pub fn decode(self, byte: u8) -> i16 {
        match self {
            Law::MuLaw => {
                let byte = !byte;
                let segment = (byte >> 4) & 0x07;
                let magnitude = ((i32::from(byte & 0x0F) << 3) + 0x84) << segment;
                let magnitude = (magnitude - 0x84) as i16;
                if byte & 0x80 != 0 { -magnitude } else { magnitude }
            }
            Law::ALaw => {
                let byte = byte ^ 0x55;
                let segment = (byte >> 4) & 0x07;
                let step = i32::from(byte & 0x0F) << 4;
                let magnitude = if segment == 0 { step + 8 } else { (step + 0x108) << (segment - 1) };
                if byte & 0x80 != 0 { magnitude as i16 } else { -magnitude as i16 }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_standard_codes_of_silence_and_full_scale() {
        assert_eq!((Law::MuLaw.encode(0), Law::ALaw.encode(0)), (0xFF, 0xD5));
        assert_eq!((Law::MuLaw.decode(0x00), Law::MuLaw.decode(0x80)), (-32124, 32124));
        assert_eq!((Law::ALaw.decode(0x2A), Law::ALaw.decode(0xAA)), (-32256, 32256));
    }

    #[test]
    fn every_byte_survives_decode_then_encode() {
        for law in [Law::MuLaw, Law::ALaw] {
            for byte in 0..=255u8 {
                // mu-law has two zeros: 0x7F decodes to 0, which encodes as 0xFF
                let expected = if law == Law::MuLaw && byte == 0x7F { 0xFF } else { byte };
                assert_eq!(law.encode(law.decode(byte)), expected, "{law:?} {byte:#04x}");
            }
        }
    }

    #[test]
    fn the_error_stays_within_the_step_of_the_segment() {
        for law in [Law::MuLaw, Law::ALaw] {
            for sample in i16::MIN..=i16::MAX {
                let error = (i32::from(law.decode(law.encode(sample))) - i32::from(sample)).abs();
                assert!(error <= i32::from(sample).abs() / 16 + 16, "{law:?} {sample}: {error}");
            }
        }
    }
}
