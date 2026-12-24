// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What differs from one camera head to the next: which controls it takes over VISCA (Video System Control Architecture), and the bytes of each.
//!
//! Why: VISCA fixes the frame but not the controls. One head takes gamma and colour bars, another has no iris position, and the numbers of
//! iris, gain and shutter differ, so the operator names the model of each camera and nothing is guessed from the wire.
//!
//! Where the numbers come from (the command lists Sony publishes):
//! - `sony-brc-x400`: BRC-X400/X401 command list, software version 2.00: iris 05 (F11) … 19 (F2.0), gain 01 (0 decibels) … 0D (36 decibels),
//!   shutter 11 (1/50) … 1B (1/1000), master black `7E 04 45` 00 … 60, gamma level `7E 01 71` 00 … 0E, colour bars `04 7D`.
//! - `sony-brc-x1000`: BRC-X1000/H800/H780 command list: iris 05 (F11) … 15 (F2.8), gain 00 (−3 decibels) … 0C (33 decibels), shutter 05 (1/50) …
//!   0F (1/1000), master black and gamma level as above. It lists no colour bar command.
//! - `sony-ilme-fr7`: ILME-FR7 command list, software version 3.00: master black, R and B black, R and B gain as 0000 (−99) … 07BC (+99),
//!   colour bars. It lists no direct iris, gain, shutter, colour gain or gamma command.
//!
//! The shutter positions are the 59.94 Hertz column of the lists; at 50 or 23.98 frames a second the same position is another speed.
//! Not tried on a camera.

use crate::model::Paint;
use crate::visca;

/// The kind of camera head a camera is named as.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Head {
    /// no model named: the common exposure and colour commands (visca.rs)
    Standard,
    SonyBrcX400,
    SonyBrcX1000,
    SonyIlmeFr7,
}

/// Every head, in the order the face steps through them.
pub const HEADS: [Head; 4] = [Head::Standard, Head::SonyBrcX400, Head::SonyBrcX1000, Head::SonyIlmeFr7];

/// The shutter speeds (1 / s) from 1/50 to 1/1000 that both BRC (Sony's remote camera) lists give, one position each.
const SONY_SHUTTER: [u32; 11] = [50, 60, 90, 100, 125, 180, 250, 350, 500, 725, 1000];

/// Gives `value` of −100 … 100 as a position: 0 at `centre`, −100 at `lowest`, +100 at `highest`.
fn around(value: f64, lowest: u16, centre: u16, highest: u16) -> u16 {
    let value = value.clamp(-100.0, 100.0);
    let span = if value < 0.0 { centre - lowest } else { highest - centre };
    (centre as f64 + value / 100.0 * span as f64).round() as u16
}

/// Gives the position of `open` 0 … 100 % between the narrowest and the widest iris position.
fn iris_between(open: f64, narrowest: u16, widest: u16) -> u16 {
    narrowest + (open.clamp(0.0, 100.0) / 100.0 * (widest - narrowest) as f64).round() as u16
}

/// Gives the FR7 (ILME-FR7) level of −100 … 100 %: 0000 (−99.0) … 03DE (0.0) … 07BC (+99.0), in tenths.
fn tenths(value: f64) -> u16 {
    (990.0 + value.clamp(-99.0, 99.0) * 10.0).round() as u16
}

impl Head {
    /// The name in the API (Application Programming Interface) and in ccu.json; the same names as the PTZ (Pan-Tilt-Zoom) bucket's.
    pub fn name(self) -> &'static str {
        match self {
            Head::Standard => "standard",
            Head::SonyBrcX400 => "sony-brc-x400",
            Head::SonyBrcX1000 => "sony-brc-x1000",
            Head::SonyIlmeFr7 => "sony-ilme-fr7",
        }
    }

    /// The head named `name` ("" is the standard one); None for an unknown name.
    pub fn parse(name: &str) -> Option<Head> {
        let wanted = name.trim().to_ascii_lowercase();
        if wanted.is_empty() {
            return Some(Head::Standard);
        }
        HEADS.into_iter().find(|head| head.name() == wanted)
    }

    /// Whether this head takes control `key` over VISCA.
    pub fn takes(self, key: &str) -> bool {
        let keys: &[&str] = match self {
            Head::Standard => &["iris", "shutter_hz", "m_gain", "r_gain", "b_gain", "saturation"],
            Head::SonyBrcX400 => &["iris", "shutter_hz", "m_gain", "r_gain", "b_gain", "saturation", "m_black", "gamma", "bars"],
            Head::SonyBrcX1000 => &["iris", "shutter_hz", "m_gain", "r_gain", "b_gain", "saturation", "m_black", "gamma"],
            Head::SonyIlmeFr7 => &["m_black", "r_gain", "b_gain", "r_black", "b_black", "bars"],
        };
        keys.contains(&key)
    }

    /// The command that sets control `key` of `paint`; None when the head does not take it.
    pub fn command(self, key: &str, paint: &Paint) -> Option<Vec<u8>> {
        if !self.takes(key) {
            return None;
        }
        if key == "bars" {
            return Some(visca::colour_bars(paint.bars));
        }
        let value = paint.get(key)?;
        Some(match (self, key) {
            (Head::SonyIlmeFr7, "m_black") => visca::cinema_master_black(tenths(value)),
            (Head::SonyIlmeFr7, "r_black") => visca::cinema_black(true, tenths(value)),
            (Head::SonyIlmeFr7, "b_black") => visca::cinema_black(false, tenths(value)),
            (Head::SonyIlmeFr7, "r_gain") => visca::cinema_white_gain(true, tenths(value)),
            (Head::SonyIlmeFr7, "b_gain") => visca::cinema_white_gain(false, tenths(value)),
            (_, "m_black") => visca::master_black(around(value, 0x00, 0x30, 0x60)),
            (_, "gamma") => visca::gamma_level(around(value, 0x00, 0x07, 0x0E)),
            (Head::SonyBrcX400, "iris") => visca::iris_position(iris_between(value, 0x05, 0x19)),
            (Head::SonyBrcX1000, "iris") => visca::iris_position(iris_between(value, 0x05, 0x15)),
            (_, "iris") => visca::iris(value),
            // M.GAIN 0 is 0 decibels, so that linking a camera adds no gain; the X400 has nothing below 0 decibels.
            (Head::SonyBrcX400, "m_gain") => visca::gain_position(around(value, 0x01, 0x01, 0x0D)),
            (Head::SonyBrcX1000, "m_gain") => visca::gain_position(around(value, 0x00, 0x01, 0x0C)),
            (_, "m_gain") => visca::gain(value),
            (Head::SonyBrcX400, "shutter_hz") => visca::shutter_at(0x11 + nearest_shutter(value)),
            (Head::SonyBrcX1000, "shutter_hz") => visca::shutter_at(0x05 + nearest_shutter(value)),
            (_, "shutter_hz") => visca::shutter(value),
            (_, "r_gain") => visca::red_blue_gain(true, value),
            (_, "b_gain") => visca::red_blue_gain(false, value),
            (_, "saturation") => visca::saturation(value),
            _ => return None,
        })
    }

    /// The commands of the AUTO WB (white balance) key.
    pub fn auto_white_balance(self) -> Vec<Vec<u8>> {
        match self {
            // the FR7 has no one-push mode: its WB SET fills Memory A, the mode `04 35 05`
            Head::SonyIlmeFr7 => vec![visca::white_balance_manual(), visca::white_balance_trigger()],
            _ => visca::auto_white_balance(),
        }
    }
}

/// Gives the place in SONY_SHUTTER of the speed nearest to `hertz`.
fn nearest_shutter(hertz: f64) -> u16 {
    let distance = |speed: &u32| (*speed as f64 - hertz).abs();
    SONY_SHUTTER.iter().enumerate().min_by(|left, right| distance(left.1).total_cmp(&distance(right.1))).map_or(0, |entry| entry.0 as u16)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The BRC-X400 (Sony's remote camera) bytes of its command list: the ends and the middle of each control.
    #[test]
    fn four_hundred_model_bytes() {
        let paint = Paint { iris: 100.0, shutter_hertz: 1000.0, master_black: -100.0, gamma: 100.0, bars: true, ..Paint::default() };
        let command = |key| Head::SonyBrcX400.command(key, &paint).unwrap();
        assert_eq!(command("iris"), [0x81, 0x01, 0x04, 0x4B, 0, 0, 1, 9, 0xFF]);
        assert_eq!(command("shutter_hz"), [0x81, 0x01, 0x04, 0x4A, 0, 0, 1, 0xB, 0xFF]);
        assert_eq!(command("m_gain"), [0x81, 0x01, 0x04, 0x4C, 0, 0, 0, 1, 0xFF]);
        assert_eq!(command("m_black"), [0x81, 0x01, 0x7E, 0x04, 0x45, 0, 0, 0xFF]);
        assert_eq!(command("gamma"), [0x81, 0x01, 0x7E, 0x01, 0x71, 0, 0xE, 0xFF]);
        assert_eq!(command("bars"), [0x81, 0x01, 0x04, 0x7D, 0x02, 0xFF]);
    }

    /// The BRC-X1000: its own iris, gain and shutter positions, and no colour bars.
    #[test]
    fn thousand_model_bytes() {
        let paint = Paint { iris: 100.0, master_gain: -100.0, ..Paint::default() };
        let command = |key| Head::SonyBrcX1000.command(key, &paint);
        assert_eq!(command("iris").unwrap()[6..8], [1, 5]);
        assert_eq!(command("m_gain").unwrap()[6..8], [0, 0]);
        assert_eq!(command("shutter_hz").unwrap()[6..8], [0, 5]);
        assert_eq!(command("m_black").unwrap()[5..7], [3, 0]);
        assert_eq!(command("bars"), None);
    }

    /// The ILME-FR7: levels in tenths around 03DE, no iris, a WB (white balance) SET for AUTO WB.
    #[test]
    fn cinema_head_bytes() {
        let paint = Paint { red_black: 99.0, blue_gain: -100.0, ..Paint::default() };
        let command = |key| Head::SonyIlmeFr7.command(key, &paint);
        assert_eq!(command("m_black").unwrap(), [0x81, 0x01, 0x05, 0x48, 0, 3, 0xD, 0xE, 0xFF]);
        assert_eq!(command("r_black").unwrap(), [0x81, 0x01, 0x7E, 0x04, 0x43, 0, 7, 0xB, 0xC, 0xFF]);
        assert_eq!(command("b_gain").unwrap(), [0x81, 0x01, 0x7E, 0x04, 0x56, 2, 0, 0, 0, 0, 0xFF]);
        assert_eq!(command("iris"), None);
        assert_eq!(Head::SonyIlmeFr7.auto_white_balance()[0][3..5], [0x35, 0x05]);
    }

    /// Names go there and back; "" is the standard head, which sends the common commands as before.
    #[test]
    fn names() {
        for head in HEADS {
            assert_eq!(Head::parse(head.name()), Some(head));
        }
        assert_eq!(Head::parse(""), Some(Head::Standard));
        assert_eq!(Head::parse("acme"), None);
        assert_eq!(Head::Standard.command("iris", &Paint::default()), Some(visca::iris(56.0)));
        assert_eq!(Head::Standard.command("bars", &Paint::default()), None);
    }
}
