// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The TSL UMD protocol encoders: v3.1 and v5.0 (TSL Products, "TSL UMD Protocol", v3.1 and v5.0 sections).
//!
//! Why a separate file: the bytes on the wire are one job, tested byte for byte. Written from the published protocol
//! description; no other implementation's code is used.
//!
//! v3.1 (UDP or serial, one 18-byte message per display):
//!   byte 0      0x80 + address (0 … 126)
//!   byte 1      control: bit 0 tally 1, bit 1 tally 2, bit 2 tally 3, bit 3 tally 4, bits 4-5 brightness (0 … 3),
//!               bit 6 reserved (0), bit 7 cleared (0)
//!   bytes 2-17  16 ASCII characters, space padded
//!
//! v5.0 (UDP or TCP, many displays in one packet; all words little endian):
//!   PBC   u16   the byte count of the rest of the packet
//!   VER   u8    0
//!   FLAGS u8    bit 0: strings are UTF-16LE; bit 1: screen control data (none here)
//!   SCREEN u16  0 … 65534, 0xFFFF = every screen
//!   then per display (DMSG): INDEX u16 (0xFFFF = every display), CONTROL u16, LENGTH u16, TEXT
//!   CONTROL: bits 0-1 right-hand tally, bits 2-3 text tally, bits 4-5 left-hand tally (0 off, 1 red, 2 green,
//!            3 amber), bits 6-7 brightness, bits 8-14 reserved, bit 15 control data follows instead of text (0 here)
//!   TCP: the packet is wrapped: DLE (0xFE) STX (0x02) before it, and each 0xFE in it sent as 0xFE 0xFE.

/// A lamp's colour (the v5.0 tally codes). Why: the TALLY MASTER gives one per lamp.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Colour {
    #[default]
    Off = 0,
    Red = 1,
    Green = 2,
    Amber = 3,
}
impl Colour {
    /// The word for the API and the tallies.
    pub fn name(self) -> &'static str {
        match self {
            Colour::Off => "off",
            Colour::Red => "red",
            Colour::Green => "green",
            Colour::Amber => "amber",
        }
    }
}

/// One display: its address / index, its colour and its text. Why: both encoders take a list of them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Umd {
    pub index: u16,
    pub colour: Colour,
    pub text: String,
}

/// The full brightness. Why: tally lamps are sent at full brightness.
pub const BRIGHT: u8 = 3;

/// The v3.1 tally bits of a colour: red = tally 1 (programme), green = tally 2 (preview), amber = both. Why: v3.1
/// has bits, not colours; a bi-colour lamp lights amber with both.
pub fn v31_bits(c: Colour) -> u8 {
    match c {
        Colour::Off => 0,
        Colour::Red => 0b01,
        Colour::Green => 0b10,
        Colour::Amber => 0b11,
    }
}

/// Gives the 18 bytes of one v3.1 message. Errors: an address over 126.
pub fn v31(u: &Umd, brightness: u8) -> Result<[u8; 18], String> {
    if u.index > 126 {
        return Err(format!("TSL 3.1 address {}: 0 … 126", u.index));
    }
    let mut b = [b' '; 18];
    b[0] = 0x80 + u.index as u8;
    b[1] = v31_bits(u.colour) | ((brightness.min(3)) << 4);
    for (i, c) in u.text.chars().filter(|c| c.is_ascii() && !c.is_ascii_control()).take(16).enumerate() {
        b[2 + i] = c as u8;
    }
    Ok(b)
}

/// Gives the CONTROL word of a v5.0 display: the colour on the right-hand, text and left-hand tallies.
pub fn v5_control(c: Colour, brightness: u8) -> u16 {
    let t = c as u16;
    t | (t << 2) | (t << 4) | ((brightness.min(3) as u16) << 6)
}

/// The largest v5.0 packet (the protocol's UDP limit). Why: `v5` splits a long list into packets this size.
pub const V5_MAX: usize = 2048;

/// Gives the v5.0 packets (more than one when the displays do not fit in 2048 bytes), ASCII text. Why: one packet
/// carries every lamp of a destination.
pub fn v5(screen: u16, umds: &[Umd], brightness: u8) -> Vec<Vec<u8>> {
    let head = |p: &mut Vec<u8>| {
        p.extend_from_slice(&[0, 0, 0, 0]); // PBC (filled at the end), VER 0, FLAGS 0 (ASCII)
        p.extend_from_slice(&screen.to_le_bytes());
    };
    let mut out = Vec::new();
    let mut p = Vec::new();
    head(&mut p);
    for u in umds {
        let text: Vec<u8> = u.text.chars().filter(|c| c.is_ascii() && !c.is_ascii_control()).map(|c| c as u8).collect();
        let dmsg = 6 + text.len();
        if p.len() + dmsg > V5_MAX && p.len() > 6 {
            out.push(std::mem::take(&mut p));
            head(&mut p);
        }
        p.extend_from_slice(&u.index.to_le_bytes());
        p.extend_from_slice(&v5_control(u.colour, brightness).to_le_bytes());
        p.extend_from_slice(&(text.len() as u16).to_le_bytes());
        p.extend_from_slice(&text);
    }
    out.push(p);
    for p in &mut out {
        let pbc = (p.len() - 2) as u16;
        p[..2].copy_from_slice(&pbc.to_le_bytes());
    }
    out
}

/// Wraps a v5.0 packet for TCP: DLE STX, each DLE doubled. Why: a TCP stream needs the packet start marked.
pub fn v5_tcp(packet: &[u8]) -> Vec<u8> {
    let mut o = Vec::with_capacity(packet.len() + 4);
    o.extend_from_slice(&[0xFE, 0x02]);
    for &b in packet {
        o.push(b);
        if b == 0xFE {
            o.push(0xFE);
        }
    }
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    fn umd(index: u16, colour: Colour, text: &str) -> Umd {
        Umd { index, colour, text: text.into() }
    }

    /// v3.1: address 5 red, full brightness, "CAM 1": 0x85, 0x31, then the text padded to 16.
    #[test]
    fn v31_bytes() {
        let b = v31(&umd(5, Colour::Red, "CAM 1"), 3).unwrap();
        assert_eq!(b, [0x85, 0x31, b'C', b'A', b'M', b' ', b'1', b' ', b' ', b' ', b' ', b' ', b' ', b' ', b' ', b' ', b' ', b' ']);
        let b = v31(&umd(0, Colour::Amber, "ABCDEFGHIJKLMNOPQRS"), 2).unwrap();
        assert_eq!(&b[..2], &[0x80, 0x23]);
        assert_eq!(&b[2..], b"ABCDEFGHIJKLMNOP", "cut at 16");
        let b = v31(&umd(126, Colour::Green, "é1"), 0).unwrap();
        assert_eq!(&b[..4], &[0xFE, 0x02, b'1', b' ']);
        assert!(v31(&umd(127, Colour::Off, ""), 3).is_err());
    }

    /// v5.0: one display, screen 1, index 2, green, brightness 3, "PVW".
    #[test]
    fn v5_bytes() {
        let p = v5(1, &[umd(2, Colour::Green, "PVW")], 3);
        assert_eq!(p.len(), 1);
        // CONTROL = 2 | 2<<2 | 2<<4 | 3<<6 = 0x2A | 0xC0 = 0xEA
        assert_eq!(p[0], vec![
            0x0D, 0x00, // PBC: 13 bytes follow
            0x00, 0x00, // VER, FLAGS
            0x01, 0x00, // SCREEN
            0x02, 0x00, 0xEA, 0x00, 0x03, 0x00, b'P', b'V', b'W',
        ]);
    }

    /// v5.0: two displays in one packet; red at brightness 1 = 0x15 | 0x40.
    #[test]
    fn v5_two_displays() {
        let p = v5(0xFFFF, &[umd(0, Colour::Red, "A"), umd(1, Colour::Off, "")], 1);
        assert_eq!(p[0], vec![0x11, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0x00, 0x00, 0x55, 0x00, 0x01, 0x00, b'A', 0x01, 0x00, 0x40, 0x00, 0x00, 0x00]);
    }

    /// v5.0 over TCP: DLE STX first, a 0xFE in the packet doubled.
    #[test]
    fn v5_tcp_stuffing() {
        assert_eq!(v5_tcp(&[0x01, 0xFE, 0x02]), vec![0xFE, 0x02, 0x01, 0xFE, 0xFE, 0x02]);
        let p = v5(0xFFFE, &[umd(0, Colour::Off, "")], 0);
        assert_eq!(v5_tcp(&p[0]), vec![0xFE, 0x02, 0x0A, 0x00, 0x00, 0x00, 0xFE, 0xFE, 0xFF, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
    }

    /// A list too long for 2048 bytes goes in more packets, each with its own correct PBC.
    #[test]
    fn v5_splits_long_lists() {
        let many: Vec<Umd> = (0..200).map(|i| umd(i, Colour::Red, "SIXTEEN CHARS OK")).collect();
        let ps = v5(0, &many, 3);
        assert!(ps.len() >= 2);
        for p in &ps {
            assert!(p.len() <= V5_MAX);
            assert_eq!(u16::from_le_bytes([p[0], p[1]]) as usize, p.len() - 2);
        }
        let n: usize = ps.iter().map(|p| (p.len() - 6) / 22).sum();
        assert_eq!(n, 200);
    }
}
