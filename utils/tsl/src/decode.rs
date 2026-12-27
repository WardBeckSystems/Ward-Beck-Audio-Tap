// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The decoders of TSL (Television Systems Limited tally protocol) v3.1 and v5.0: the datagrams of UDP (User Datagram
//! Protocol) and the byte stream of TCP (Transmission Control Protocol).
//!
//! Why a separate file: what arrives can be anything; the reading is tested on its own.
//!
//! The bytes are told in lib.rs. v3.1 has four tally bits and no colours: tally 1 is read as a red left lamp, tally 2 as
//! a green right lamp, tally 3 as an amber text lamp.

use crate::{Colour, VERSION_5_MAXIMUM};

/// One display as it was read.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Display {
    /// True: from a v5.0 packet.
    pub version_5: bool,
    /// The v5.0 screen; 0 for v3.1.
    pub screen: u16,
    pub index: u16,
    pub left: Colour,
    /// The text lamp.
    pub middle: Colour,
    pub right: Colour,
    /// 0 … 3.
    pub brightness: u8,
    pub text: String,
}

fn colour(bits: u16) -> Colour {
    match bits & 3 {
        1 => Colour::Red,
        2 => Colour::Green,
        3 => Colour::Amber,
        _ => Colour::Off,
    }
}

/// Reads one datagram. An empty list: it is neither a v3.1 message nor a v5.0 packet with displays.
pub fn parse(datagram: &[u8]) -> Vec<Display> {
    // v3.1 is exactly 18 bytes and starts with the top bit set; a v5.0 packet starts with its own length
    if datagram.len() == 18 && datagram[0] >= 0x80 {
        let control = datagram[1];
        let lit = |bit: u8, lamp: Colour| if control & bit != 0 { lamp } else { Colour::Off };
        let text: String = datagram[2..].iter().map(|byte| if (0x20..0x7f).contains(byte) { *byte as char } else { ' ' }).collect();
        return vec![Display { version_5: false, screen: 0, index: u16::from(datagram[0] - 0x80), left: lit(1, Colour::Red), right: lit(2, Colour::Green), middle: lit(4, Colour::Amber), brightness: (control >> 4) & 3, text: text.trim_end().to_string() }];
    }
    let word = |place: usize| datagram.get(place..place + 2).map(|pair| u16::from_le_bytes([pair[0], pair[1]]));
    let mut found = Vec::new();
    if word(0).is_none_or(|count| count as usize + 2 != datagram.len()) || datagram.get(2) != Some(&0) {
        return found;
    }
    // bit 1 of the flags: screen control data, no displays
    let Some(&flags) = datagram.get(3) else { return found };
    let Some(screen) = word(4) else { return found };
    if flags & 0x02 != 0 {
        return found;
    }
    let mut place = 6;
    while let (Some(index), Some(control), Some(length)) = (word(place), word(place + 2), word(place + 4)) {
        // bit 15: control data follows in another layout
        if control & 0x8000 != 0 {
            break;
        }
        let Some(bytes) = datagram.get(place + 6..place + 6 + length as usize) else { break };
        // bit 0 of the flags: the text is UTF-16 (16-bit Unicode Transformation Format), little endian
        let text = if flags & 0x01 != 0 {
            String::from_utf16_lossy(&bytes.chunks_exact(2).map(|pair| u16::from_le_bytes([pair[0], pair[1]])).collect::<Vec<_>>())
        } else {
            String::from_utf8_lossy(bytes).into_owned()
        };
        let text = text.chars().filter(|character| !character.is_control()).collect::<String>().trim_end().to_string();
        found.push(Display { version_5: true, screen, index, right: colour(control), middle: colour(control >> 2), left: colour(control >> 4), brightness: ((control >> 6) & 3) as u8, text });
        place += 6 + length as usize;
    }
    found
}

/// The packets of one TCP connection. Why: a stream has no datagram borders. v5.0 packets start with DLE STX (0xFE
/// 0x02) and double each 0xFE; v3.1 messages are 18 bytes, one after the other.
#[derive(Default)]
pub struct Stream {
    bytes: Vec<u8>,
}

impl Stream {
    /// Adds what was received and gives the complete packets, each as `parse` reads it.
    pub fn push(&mut self, received: &[u8]) -> Vec<Vec<u8>> {
        self.bytes.extend_from_slice(received);
        let mut packets = Vec::new();
        loop {
            match self.next() {
                Some((used, packet)) => {
                    self.bytes.drain(..used);
                    packets.extend(packet);
                }
                None => return packets,
            }
        }
    }

    /// Gives (bytes used, the packet in them), or None when more bytes are needed.
    fn next(&self) -> Option<(usize, Option<Vec<u8>>)> {
        let bytes = &self.bytes;
        if bytes.len() < 2 {
            return None;
        }
        if bytes[0] == 0xFE && bytes[1] == 0x02 {
            let mut packet = Vec::new();
            let mut place = 2;
            loop {
                if packet.len() >= 2 && packet.len() == u16::from_le_bytes([packet[0], packet[1]]) as usize + 2 {
                    return Some((place, Some(packet)));
                }
                let &byte = bytes.get(place)?;
                if byte == 0xFE {
                    match bytes.get(place + 1)? {
                        0xFE => place += 1,
                        // a new start inside a packet: the packet before it was cut short
                        _ => return Some((place, None)),
                    }
                }
                packet.push(byte);
                place += 1;
                if packet.len() > VERSION_5_MAXIMUM {
                    return Some((place, None));
                }
            }
        }
        if bytes[0] >= 0x80 && bytes[1] < 0x80 {
            return bytes.get(..18).map(|message| (18, Some(message.to_vec())));
        }
        Some((1, None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{display_message, version_5_tcp};

    fn display(version_5: bool) -> Display {
        Display { version_5, screen: if version_5 { 7 } else { 0 }, index: 126, left: Colour::Red, middle: if version_5 { Colour::Green } else { Colour::Amber }, right: if version_5 { Colour::Amber } else { Colour::Green }, brightness: 2, text: "CAM 3".into() }
    }

    #[test]
    fn what_is_written_is_read_back() {
        for version_5 in [false, true] {
            let display = display(version_5);
            let message = display_message(&display, display.screen, version_5).unwrap();
            assert_eq!(parse(&message), [display]);
        }
        assert!(parse(b"nonsense").is_empty());
        assert!(parse(&[8, 0, 0, 0, 0, 0, 1, 0, 0, 0]).is_empty(), "a display cut short");
    }

    #[test]
    fn a_stream_is_cut_into_its_packets() {
        let mut stream = Stream::default();
        let first = display_message(&display(true), 0xFFFE, true).unwrap(); // a 0xFE to double
        let second = display_message(&display(false), 0, false).unwrap();
        let mut sent = vec![1, 2, 3]; // noise before
        sent.extend(version_5_tcp(&first));
        sent.extend(&second);
        sent.extend(version_5_tcp(&first));
        let packets: Vec<Vec<u8>> = sent.chunks(3).flat_map(|chunk| stream.push(chunk)).collect();
        assert_eq!(packets, [first.clone(), second, first]);
    }
}
