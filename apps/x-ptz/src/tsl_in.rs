// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! TSL (Television Systems Limited tally protocol) UMD (Under-Monitor Display) tally in, versions 3.1 and 5.0 over UDP
//! (User Datagram Protocol): which displays are on programme and which on preview.
//!
//! Why: a camera's tally often comes from a vision mixer that is not the console's (#189: "a TSL tally for camera 3
//! lights its key red"). The bytes are read by the shared crate utils/tsl (XTM (Ward-Beck XTM console) issue
//! WardBeckSystems/XTM.WBSps.ca#296); here is only what lights what.
//!
//! What lights what: v3.1 tally 1 = programme, tally 2 = preview (as the Tap's TSL OUT sends them); v5.0 any red or
//! amber = programme, any green = preview.

use wbs_tsl::Colour;

/// One display's tally.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Tally {
    pub address: u16,
    pub programme: bool,
    pub preview: bool,
}

/// Reads one datagram. An empty list: it is neither a v3.1 message nor a v5.0 packet.
pub fn parse(datagram: &[u8]) -> Vec<Tally> {
    wbs_tsl::parse(datagram).into_iter().map(|display| {
        // v3.1 has no colours and its third tally (the text lamp) lights no camera
        let lamps = [display.left, display.right, if display.version_5 { display.middle } else { Colour::Off }];
        Tally { address: display.index, programme: lamps.iter().any(|lamp| matches!(lamp, Colour::Red | Colour::Amber)), preview: lamps.contains(&Colour::Green) }
    }).collect()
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
