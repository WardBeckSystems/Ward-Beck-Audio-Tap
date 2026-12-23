// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! TSL (Television Systems Limited) UMD (Under Monitor Display) tally in, versions 3.1 and 5.0 over UDP (User
//! Datagram Protocol): which displays are on programme and which on preview.
//!
//! Why: a camera's tally often comes from a vision mixer that is not the console's (#189: "a TSL tally for camera 3
//! lights its key red"). Written from the published protocol description, as the encoders of the TALLY bucket are.
//!
//! v3.1: 18 bytes. Byte 0 is 0x80 + address, byte 1 the control: bit 0 tally 1, bit 1 tally 2; then 16 characters.
//! v5.0 (little endian): u16 byte count of the rest, u8 version, u8 flags, u16 screen, then per display u16 index,
//! u16 control, u16 text length, text. Control: three 2-bit tallies in bits 0-5 (0 off, 1 red, 2 green, 3 amber).
//!
//! What lights what: v3.1 tally 1 = programme, tally 2 = preview (as the Tap's TSL OUT sends them); v5.0 any red or
//! amber = programme, any green = preview.

/// One display's tally.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tally {
    pub address: u16,
    pub programme: bool,
    pub preview: bool,
}

/// Reads one datagram. An empty list: it is neither a v3.1 message nor a v5.0 packet.
pub fn parse(datagram: &[u8]) -> Vec<Tally> {
    // v3.1 is exactly 18 bytes and starts with the top bit set; a v5.0 packet starts with its own length
    if datagram.len() == 18 && datagram[0] >= 0x80 {
        return vec![Tally { address: (datagram[0] - 0x80) as u16, programme: datagram[1] & 0x01 != 0, preview: datagram[1] & 0x02 != 0 }];
    }
    let word = |place: usize| datagram.get(place..place + 2).map(|pair| u16::from_le_bytes([pair[0], pair[1]]));
    if word(0).is_none_or(|count| count as usize + 2 != datagram.len()) || datagram.get(2) != Some(&0) {
        return Vec::new();
    }
    let mut found = Vec::new();
    // bit 1 of the flags: screen control data, no displays
    if datagram.get(3).is_none_or(|flags| flags & 0x02 != 0) {
        return found;
    }
    let mut place = 6;
    while let (Some(address), Some(control), Some(length)) = (word(place), word(place + 2), word(place + 4)) {
        // bit 15: control data follows in another layout
        if control & 0x8000 != 0 {
            break;
        }
        let colours = [control & 3, (control >> 2) & 3, (control >> 4) & 3];
        found.push(Tally { address, programme: colours.iter().any(|colour| *colour == 1 || *colour == 3), preview: colours.contains(&2) });
        place += 6 + length as usize;
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_3_1_and_5_0() {
        let mut short = [b' '; 18];
        short[0] = 0x83;
        short[1] = 0x31;
        assert_eq!(parse(&short), [Tally { address: 3, programme: true, preview: false }]);
        // two displays: 3 red with the text "CAM3", 4 green
        let long = [20, 0, 0, 0, 0, 0, 3, 0, 0xC1, 0, 4, 0, b'C', b'A', b'M', b'3', 4, 0, 0xC8, 0, 0, 0];
        assert_eq!(parse(&long), [Tally { address: 3, programme: true, preview: false }, Tally { address: 4, programme: false, preview: true }]);
        assert!(parse(b"nonsense").is_empty());
    }
}
