// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The TSL (Television Systems Limited tally protocol) UMD (Under-Monitor Display) protocol, written and read: v3.1 and v5.0 (TSL Products, "TSL UMD Protocol", v3.1 and v5.0 sections).
//!
//! Why a separate file: the bytes on the wire are one job, tested byte for byte. Written from the published protocol
//! description; no other implementation's code is used.
//!
//! v3.1 (UDP (User Datagram Protocol) or serial, one 18-byte message per display):
//!   byte 0      0x80 + address (0 … 126)
//!   byte 1      control: bit 0 tally 1, bit 1 tally 2, bit 2 tally 3, bit 3 tally 4, bits 4-5 brightness (0 … 3),
//!               bit 6 reserved (0), bit 7 cleared (0)
//!   bytes 2-17  16 ASCII (American Standard Code for Information Interchange) characters, space padded
//!
//! v5.0 (UDP or TCP (Transmission Control Protocol), many displays in one packet; all words little endian):
//!   PBC   u16   the byte count of the rest of the packet
//!   version u8    0
//!   FLAGS u8    bit 0: strings are UTF-16LE; bit 1: screen control data (none here)
//!   SCREEN u16  0 … 65534, 0xFFFF = every screen
//!   then per display (DMSG): INDEX u16 (0xFFFF = every display), CONTROL u16, LENGTH u16, TEXT
//!   CONTROL: bits 0-1 right-hand tally, bits 2-3 text tally, bits 4-5 left-hand tally (0 off, 1 red, 2 green,
//!            3 amber), bits 6-7 brightness, bits 8-14 reserved, bit 15 control data follows instead of text (0 here)
//!   TCP: the packet is wrapped: DLE (0xFE) STX (0x02) before it, and each 0xFE in it sent as 0xFE 0xFE.
//!
//! Files: lib.rs (the encoders), decode.rs (the decoders). Users: the TALLY bucket (apps/x-tally) and the PTZ
//! (Pan-Tilt-Zoom) tally input (apps/x-ptz).

mod decode;
pub use decode::{parse, Display, Stream};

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
    /// The word for the API (Application Programming Interface) and the tallies.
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
pub fn version_31_bits(colour: Colour) -> u8 {
    match colour {
        Colour::Off => 0,
        Colour::Red => 0b01,
        Colour::Green => 0b10,
        Colour::Amber => 0b11,
    }
}

/// Gives the 18 bytes of one v3.1 message. Errors: an address over 126.
pub fn version_31_message(display: &Umd, brightness: u8) -> Result<[u8; 18], String> {
    if display.index > 126 {
        return Err(format!("TSL 3.1 address {}: 0 … 126", display.index));
    }
    let mut message = [b' '; 18];
    message[0] = 0x80 + display.index as u8;
    message[1] = version_31_bits(display.colour) | ((brightness.min(3)) << 4);
    for (index, character) in display.text.chars().filter(|character| character.is_ascii() && !character.is_ascii_control()).take(16).enumerate() {
        message[2 + index] = character as u8;
    }
    Ok(message)
}

/// Gives the CONTROL word of a v5.0 display: the colour on the right-hand, text and left-hand tallies.
pub fn version_5_control(colour: Colour, brightness: u8) -> u16 {
    let code = colour as u16;
    code | (code << 2) | (code << 4) | ((brightness.min(3) as u16) << 6)
}

/// The largest v5.0 packet (the protocol's UDP limit). Why: `version_5_packets` splits a long list into packets this size.
pub const VERSION_5_MAXIMUM: usize = 2048;

/// Gives the v5.0 packets (more than one when the displays do not fit in 2048 bytes), ASCII text. Why: one packet
/// carries every lamp of a destination.
pub fn version_5_packets(screen: u16, displays: &[Umd], brightness: u8) -> Vec<Vec<u8>> {
    let start_packet = |packet: &mut Vec<u8>| {
        packet.extend_from_slice(&[0, 0, 0, 0]); // PBC (packet byte count, filled at the end), version 0, FLAGS 0 (ASCII)
        packet.extend_from_slice(&screen.to_le_bytes());
    };
    let mut out = Vec::new();
    let mut packet = Vec::new();
    start_packet(&mut packet);
    for display in displays {
        let text: Vec<u8> = display.text.chars().filter(|character| character.is_ascii() && !character.is_ascii_control()).map(|character| character as u8).collect();
        let display_length = 6 + text.len();
        if packet.len() + display_length > VERSION_5_MAXIMUM && packet.len() > 6 {
            out.push(std::mem::take(&mut packet));
            start_packet(&mut packet);
        }
        packet.extend_from_slice(&display.index.to_le_bytes());
        packet.extend_from_slice(&version_5_control(display.colour, brightness).to_le_bytes());
        packet.extend_from_slice(&(text.len() as u16).to_le_bytes());
        packet.extend_from_slice(&text);
    }
    out.push(packet);
    for packet in &mut out {
        let byte_count = (packet.len() - 2) as u16;
        packet[..2].copy_from_slice(&byte_count.to_le_bytes());
    }
    out
}

/// Wraps a v5.0 packet for TCP: DLE STX, each DLE doubled. Why: a TCP stream needs the packet start marked.
pub fn version_5_tcp(packet: &[u8]) -> Vec<u8> {
    let mut wrapped = Vec::with_capacity(packet.len() + 4);
    wrapped.extend_from_slice(&[0xFE, 0x02]);
    for &byte in packet {
        wrapped.push(byte);
        if byte == 0xFE {
            wrapped.push(0xFE);
        }
    }
    wrapped
}

/// Gives the CONTROL word of a v5.0 display with its own colour for each lamp.
pub fn version_5_lamps(left: Colour, middle: Colour, right: Colour, brightness: u8) -> u16 {
    right as u16 | ((middle as u16) << 2) | ((left as u16) << 4) | ((brightness.min(3) as u16) << 6)
}

/// Gives the bytes of one display with a colour for each lamp: a v3.1 message (tally 1 = left lamp lit, tally 2 = right
/// lamp lit, tally 3 = text lamp lit; v3.1 has no colours), or one v5.0 packet of `screen`. Why: a display that
/// arrived by TSL, or was set by hand, goes out as it is.
pub fn display_message(display: &Display, screen: u16, version_5: bool) -> Result<Vec<u8>, String> {
    let text: String = display.text.chars().filter(|character| character.is_ascii() && !character.is_ascii_control()).take(if version_5 { VERSION_5_MAXIMUM - 12 } else { 16 }).collect();
    if !version_5 {
        let mut message = version_31_message(&Umd { index: display.index, colour: Colour::Off, text }, display.brightness)?;
        message[1] |= u8::from(display.left != Colour::Off) | (u8::from(display.right != Colour::Off) << 1) | (u8::from(display.middle != Colour::Off) << 2);
        return Ok(message.to_vec());
    }
    let mut packet = version_5_packets(screen, &[Umd { index: display.index, colour: Colour::Off, text }], display.brightness).remove(0);
    packet[8..10].copy_from_slice(&version_5_lamps(display.left, display.middle, display.right, display.brightness).to_le_bytes());
    Ok(packet)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn display_of(index: u16, colour: Colour, text: &str) -> Umd {
        Umd { index, colour, text: text.into() }
    }

    /// v3.1: address 5 red, full brightness, "CAM 1": 0x85, 0x31, then the text padded to 16.
    #[test]
    fn version_31_bytes() {
        let message = version_31_message(&display_of(5, Colour::Red, "CAM 1"), 3).unwrap();
        assert_eq!(message, [0x85, 0x31, b'C', b'A', b'M', b' ', b'1', b' ', b' ', b' ', b' ', b' ', b' ', b' ', b' ', b' ', b' ', b' ']);
        let message = version_31_message(&display_of(0, Colour::Amber, "ABCDEFGHIJKLMNOPQRS"), 2).unwrap();
        assert_eq!(&message[..2], &[0x80, 0x23]);
        assert_eq!(&message[2..], b"ABCDEFGHIJKLMNOP", "cut at 16");
        let message = version_31_message(&display_of(126, Colour::Green, "é1"), 0).unwrap();
        assert_eq!(&message[..4], &[0xFE, 0x02, b'1', b' ']);
        assert!(version_31_message(&display_of(127, Colour::Off, ""), 3).is_err());
    }

    /// v5.0: one display, screen 1, index 2, green, brightness 3, "PVW".
    #[test]
    fn version_5_bytes() {
        let packets = version_5_packets(1, &[display_of(2, Colour::Green, "PVW")], 3);
        assert_eq!(packets.len(), 1);
        // CONTROL = 2 | 2<<2 | 2<<4 | 3<<6 = 0x2A | 0xC0 = 0xEA
        assert_eq!(packets[0], vec![
            0x0D, 0x00, // PBC: 13 bytes follow
            0x00, 0x00, // version, FLAGS
            0x01, 0x00, // SCREEN
            0x02, 0x00, 0xEA, 0x00, 0x03, 0x00, b'P', b'V', b'W',
        ]);
    }

    /// v5.0: two displays in one packet; red at brightness 1 = 0x15 | 0x40.
    #[test]
    fn version_5_two_displays() {
        let packets = version_5_packets(0xFFFF, &[display_of(0, Colour::Red, "A"), display_of(1, Colour::Off, "")], 1);
        assert_eq!(packets[0], vec![0x11, 0x00, 0x00, 0x00, 0xFF, 0xFF, 0x00, 0x00, 0x55, 0x00, 0x01, 0x00, b'A', 0x01, 0x00, 0x40, 0x00, 0x00, 0x00]);
    }

    /// v5.0 over TCP: DLE STX first, a 0xFE in the packet doubled.
    #[test]
    fn version_5_tcp_stuffing() {
        assert_eq!(version_5_tcp(&[0x01, 0xFE, 0x02]), vec![0xFE, 0x02, 0x01, 0xFE, 0xFE, 0x02]);
        let packets = version_5_packets(0xFFFE, &[display_of(0, Colour::Off, "")], 0);
        assert_eq!(version_5_tcp(&packets[0]), vec![0xFE, 0x02, 0x0A, 0x00, 0x00, 0x00, 0xFE, 0xFE, 0xFF, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00]);
    }

    /// A list too long for 2048 bytes goes in more packets, each with its own correct PBC.
    #[test]
    fn version_5_splits_long_lists() {
        let many: Vec<Umd> = (0..200).map(|index| display_of(index, Colour::Red, "SIXTEEN CHARS OK")).collect();
        let packets = version_5_packets(0, &many, 3);
        assert!(packets.len() >= 2);
        for packet in &packets {
            assert!(packet.len() <= VERSION_5_MAXIMUM);
            assert_eq!(u16::from_le_bytes([packet[0], packet[1]]) as usize, packet.len() - 2);
        }
        let count: usize = packets.iter().map(|packet| (packet.len() - 6) / 22).sum();
        assert_eq!(count, 200);
    }
}
