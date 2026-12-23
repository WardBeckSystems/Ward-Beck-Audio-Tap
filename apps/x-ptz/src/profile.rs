// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What differs from one VISCA (Video System Control Architecture) head to the next: how long a position is, how many
//! steps make a degree, which way the focus numbers run, and which iris positions exist.
//!
//! Why: VISCA fixes the command bytes but not these numbers. One head counts 2448 steps for 170°, another 40103, and
//! some send five nibbles where others send four. A wrong set of numbers turns a camera to the wrong place, so the
//! operator names the model of each camera and nothing is guessed from the wire.
//!
//! Where the numbers come from (the command lists their maker publishes):
//! - `sony-brc-x400`: BRC-X400/X401 command list 2.00 (pan DE00 … 2200 for ∓170°, focus far 1000 … near F000,
//!   iris 05 F11 … 19 F2.0).
//! - `sony-brc-x1000`: BRC-X1000/H800/H780 command list (pan F6359 … 09CA7 for ∓170°, five pan and four tilt nibbles,
//!   focus far 0000 … near F000, iris 05 F11 … 15 F2.8).
//! - `sony-ilme-fr7`: ILME-FR7 command list (five pan and five tilt nibbles, focus far 0000 … near FFFF, no iris
//!   position command, pan / tilt speeds to 0x32 when its speed step is "extended").
//! - `standard`: 14.4 steps a degree, four nibbles, the numbers this engine has always sent. Not taken from one maker's
//!   list: check it against the head before trusting positions.

/// How a head takes its iris position.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Iris {
    /// positions 1 (f/15.8) … 17 (f/1.8), even steps of the f-number
    Even,
    /// (position, f-number) pairs from the smallest aperture to the widest
    Table(&'static [(u8, f64)]),
    /// the head has no iris position command
    None,
}

/// The numbers of one kind of head.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Profile {
    /// the name in the API (Application Programming Interface) and the settings file
    pub name: &'static str,
    /// nibbles of a pan position and of a tilt position
    pub pan_nibbles: usize,
    pub tilt_nibbles: usize,
    /// position steps for one degree
    pub units_per_degree: f64,
    /// the focus position at the near end and at the far end
    pub focus_near: u16,
    pub focus_far: u16,
    pub iris: Iris,
    /// the absolute move carries a tilt speed (false: that byte is 00)
    pub absolute_tilt_speed: bool,
    /// the head has a pan / tilt speed step setting that the driver must ask about
    pub asks_speed_step: bool,
}

const SONY_X400_IRIS: &[(u8, f64)] = &[
    (0x05, 11.0), (0x06, 10.0), (0x07, 9.6), (0x08, 8.7), (0x09, 8.0), (0x0A, 7.3), (0x0B, 6.8), (0x0C, 6.2),
    (0x0D, 5.6), (0x0E, 5.2), (0x0F, 4.8), (0x10, 4.4), (0x11, 4.0), (0x12, 3.7), (0x13, 3.4), (0x14, 3.1),
    (0x15, 2.8), (0x16, 2.6), (0x17, 2.4), (0x18, 2.2), (0x19, 2.0),
];
const SONY_X1000_IRIS: &[(u8, f64)] = &[
    (0x05, 11.0), (0x06, 10.0), (0x07, 9.6), (0x08, 8.7), (0x09, 8.0), (0x0A, 7.3), (0x0B, 6.8), (0x0C, 6.2),
    (0x0D, 5.6), (0x0E, 5.2), (0x0F, 4.8), (0x10, 4.4), (0x11, 4.0), (0x12, 3.7), (0x13, 3.4), (0x14, 3.1),
    (0x15, 2.8),
];

/// A head nobody has named.
pub const STANDARD: Profile = Profile {
    name: "standard",
    pan_nibbles: 4,
    tilt_nibbles: 4,
    units_per_degree: 14.4,
    focus_near: 0xC000,
    focus_far: 0x1000,
    iris: Iris::Even,
    absolute_tilt_speed: true,
    asks_speed_step: false,
};
pub const SONY_X400: Profile = Profile {
    name: "sony-brc-x400",
    units_per_degree: 8704.0 / 170.0,
    focus_near: 0xF000,
    iris: Iris::Table(SONY_X400_IRIS),
    absolute_tilt_speed: false,
    ..STANDARD
};
pub const SONY_X1000: Profile = Profile {
    name: "sony-brc-x1000",
    pan_nibbles: 5,
    units_per_degree: 40103.0 / 170.0,
    focus_near: 0xF000,
    focus_far: 0x0000,
    iris: Iris::Table(SONY_X1000_IRIS),
    absolute_tilt_speed: false,
    ..STANDARD
};
pub const ILME_FR7: Profile = Profile {
    name: "sony-ilme-fr7",
    pan_nibbles: 5,
    tilt_nibbles: 5,
    units_per_degree: 40103.0 / 170.0,
    focus_near: 0xFFFF,
    focus_far: 0x0000,
    iris: Iris::None,
    asks_speed_step: true,
    ..STANDARD
};

/// Every profile, for the API (Application Programming Interface) to list.
pub const ALL: [&Profile; 4] = [&STANDARD, &SONY_X400, &SONY_X1000, &ILME_FR7];

impl Profile {
    /// The profile named `name`; None for an unknown name.
    pub fn parse(name: &str) -> Option<&'static Profile> {
        let wanted = name.trim().to_ascii_lowercase().replace(['_', ' '], "-");
        ALL.into_iter().find(|profile| profile.name == wanted)
    }

    /// The iris position of an f-number: the nearest the head has. None: the head has no iris position.
    pub fn iris_position(&self, aperture: f64) -> Option<u8> {
        match self.iris {
            Iris::Even => Some(crate::visca::aperture_to_iris(aperture) as u8),
            Iris::Table(table) => table.iter().min_by(|left, right| (left.1 - aperture).abs().total_cmp(&(right.1 - aperture).abs())).map(|entry| entry.0),
            Iris::None => None,
        }
    }

    /// The f-number of an iris position. None: the position is not in the head's table (closed, for one).
    pub fn iris_aperture(&self, position: u16) -> Option<f64> {
        match self.iris {
            Iris::Even => Some(crate::visca::iris_to_aperture(position)),
            Iris::Table(table) => table.iter().find(|entry| entry.0 as u16 == position).map(|entry| entry.1),
            Iris::None => None,
        }
    }
}
