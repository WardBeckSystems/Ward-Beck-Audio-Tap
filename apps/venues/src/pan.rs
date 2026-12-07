// Copyright (c) 2026 Ward-Beck Systems (Ward-Beck.com - Ward-Beck.ca). All rights reserved.
//! Where a position stands → its gain on each channel of the mix, by venue. Every pan keeps the power: the gains
//! squared add to one, wherever it stands (the STUDIO's room is a send beside it, room.rs).

use std::f64::consts::{FRAC_PI_2, PI};

/// The places (user, 2026-12-06: "like stage I would like arena", "and stadium", "and studio").
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Venue {
    /// In the round: the listener at the centre of a round floor (x, y −1 … 1, inside the circle). The angle round
    /// the centre is the direction (ahead = the front speakers, behind = the surrounds); the distance from the centre
    /// how much it is only there: at the centre it is in every speaker, at the rail only in its own direction.
    Arena,
    /// An oval bowl, the listener on the centre spot: panned as the ARENA (x along the field, y across it), and how
    /// far a position stands is how late it is heard: sound crossing the field at 343 m/s.
    Stadium,
    /// The live room through the control room glass: across is left … right (the front speakers); depth (y 0 at the
    /// mics … 1 the back wall) how much of the room is heard with it, the room in every speaker.
    Studio,
}

pub const VENUES: [Venue; 3] = [Venue::Arena, Venue::Stadium, Venue::Studio];

impl Venue {
    pub fn key(self) -> &'static str {
        match self {
            Venue::Arena => "arena",
            Venue::Stadium => "stadium",
            Venue::Studio => "studio",
        }
    }
    pub fn name(self) -> &'static str {
        match self {
            Venue::Arena => "ARENA",
            Venue::Stadium => "STADIUM",
            Venue::Studio => "STUDIO",
        }
    }
    /// The depth's range (y): round venues are centred, the studio runs from the glass back.
    pub fn y_range(self) -> [f64; 2] {
        if self == Venue::Studio { [0.0, 1.0] } else { [-1.0, 1.0] }
    }
    /// Where (x, y) may stand: inside the circle / oval for the round venues, the room for the studio.
    pub fn clamp(self, x: f64, y: f64) -> (f64, f64) {
        let [y0, y1] = self.y_range();
        let (x, y) = (x.clamp(-1.0, 1.0), y.clamp(y0, y1));
        if self == Venue::Studio {
            return (x, y);
        }
        let r = x.hypot(y);
        if r > 1.0 { (x / r, y / r) } else { (x, y) }
    }
}

/// The mix's channels for a format.
pub fn channels_of(format: &str) -> usize {
    match format {
        "4.0" => 4,
        "5.1" => 6,
        _ => 2,
    }
}

/// The full-range speakers of a format: (channel, azimuth in degrees, 0 ahead, + to the right).
fn speakers(format: &str) -> &'static [(usize, f64)] {
    match format {
        "4.0" => &[(0, -45.0), (1, 45.0), (2, -135.0), (3, 135.0)],
        "5.1" => &[(0, -30.0), (1, 30.0), (2, 0.0), (4, -110.0), (5, 110.0)],
        _ => &[(0, -90.0), (1, 90.0)],
    }
}

/// A direction → the gains of the two speakers either side of it (power kept); 2.0: by how far left or right.
pub fn direction(format: &str, az_deg: f64) -> Vec<f64> {
    let mut g = vec![0.0; channels_of(format)];
    let sp = speakers(format);
    if sp.len() == 2 {
        let u = (az_deg.to_radians().sin() + 1.0) / 2.0;
        g[0] = (u * FRAC_PI_2).cos();
        g[1] = (u * FRAC_PI_2).sin();
        return g;
    }
    let mut ring: Vec<(usize, f64)> = sp.to_vec();
    ring.sort_by(|a, b| a.1.total_cmp(&b.1));
    let a = az_deg.rem_euclid(360.0);
    for k in 0..ring.len() {
        let (ca, a0) = ring[k];
        let (cb, mut a1) = ring[(k + 1) % ring.len()];
        let a0 = a0.rem_euclid(360.0);
        a1 = a1.rem_euclid(360.0);
        let span = (a1 - a0).rem_euclid(360.0);
        let off = (a - a0).rem_euclid(360.0);
        if off <= span && span > 0.0 {
            let t = off / span;
            g[ca] = (t * FRAC_PI_2).cos();
            g[cb] = (t * FRAC_PI_2).sin();
            return g;
        }
    }
    g
}

/// A round venue: ahead (y > 0) is the front, the angle the direction, the distance from the centre the focus.
fn round(format: &str, x: f64, y: f64) -> Vec<f64> {
    let r = x.hypot(y).min(1.0);
    let d = direction(format, x.atan2(y) * 180.0 / PI);
    let sp = speakers(format);
    let even = 1.0 / sp.len() as f64;
    let mut g = vec![0.0; channels_of(format)];
    for (c, _) in sp {
        g[*c] = ((1.0 - r) * even + r * d[*c] * d[*c]).sqrt();
    }
    g
}

/// The studio's direct sound: across the front speakers, as the STAGE pans its upstage (L … C … R).
fn front(format: &str, x: f64) -> Vec<f64> {
    let x = x.clamp(-1.0, 1.0);
    let mut g = vec![0.0; channels_of(format)];
    if format == "5.1" {
        if x < 0.0 {
            let t = (x + 1.0) * FRAC_PI_2;
            (g[0], g[2]) = (t.cos(), t.sin());
        } else {
            let t = x * FRAC_PI_2;
            (g[2], g[1]) = (t.cos(), t.sin());
        }
    } else {
        let u = (x + 1.0) / 2.0;
        (g[0], g[1]) = ((u * FRAC_PI_2).cos(), (u * FRAC_PI_2).sin());
    }
    g
}

/// The gains of a position standing at (x, y) in `venue`, for `format`.
pub fn pan(venue: Venue, format: &str, x: f64, y: f64) -> Vec<f64> {
    let (x, y) = venue.clamp(x, y);
    match venue {
        Venue::Arena | Venue::Stadium => round(format, x, y),
        Venue::Studio => front(format, x),
    }
}

/// The STADIUM: half its length (x) and half its width (y), metres; the speed of sound.
pub const FIELD: (f64, f64) = (60.0, 40.0);
pub const SOUND_MS: f64 = 343.0;
/// How late a stadium position is heard, seconds (at the far end of the bowl about 0.17 s).
pub fn delay_s(venue: Venue, x: f64, y: f64) -> f64 {
    if venue != Venue::Stadium {
        return 0.0;
    }
    let (x, y) = venue.clamp(x, y);
    (x * FIELD.0).hypot(y * FIELD.1) / SOUND_MS
}

/// The STUDIO: how much of the room a position at depth `y` sends (0 at the mics, the most at the back wall).
pub fn room_send(venue: Venue, y: f64) -> f64 {
    if venue != Venue::Studio {
        return 0.0;
    }
    0.7 * y.clamp(0.0, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn power(g: &[f64]) -> f64 {
        g.iter().map(|v| v * v).sum()
    }

    #[test]
    fn every_pan_keeps_the_power() {
        for v in VENUES {
            for f in ["2.0", "4.0", "5.1"] {
                for xi in -10..=10 {
                    for yi in -10..=10 {
                        let g = pan(v, f, xi as f64 / 10.0, yi as f64 / 10.0);
                        assert_eq!(g.len(), channels_of(f));
                        assert!((power(&g) - 1.0).abs() < 1e-9, "{v:?} {f} at {xi},{yi}: {}", power(&g));
                        if f == "5.1" {
                            assert_eq!(g[3], 0.0, "nothing to the LFE");
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn where_it_stands_is_where_it_sounds() {
        let near = |a: f64, b: f64| (a - b).abs() < 1e-9;
        // arena: at the rail behind and to the left is the left surround; dead ahead the centre; the centre spot even
        let g = pan(Venue::Arena, "5.1", -(110f64.to_radians().sin()), 110f64.to_radians().cos());
        assert!(near(g[4], 1.0), "{g:?}");
        assert!(near(pan(Venue::Arena, "5.1", 0.0, 1.0)[2], 1.0));
        let g = pan(Venue::Arena, "4.0", 0.0, 0.0);
        assert!(g.iter().all(|x| near(*x, 0.5)), "the centre spot is in every speaker");
        // studio: hard right is the right speaker, whatever the depth
        assert!(near(pan(Venue::Studio, "2.0", 1.0, 0.8)[1], 1.0));
    }

    #[test]
    fn the_stadium_is_late_far_away() {
        assert_eq!(delay_s(Venue::Stadium, 0.0, 0.0), 0.0);
        assert!((delay_s(Venue::Stadium, 1.0, 0.0) - 60.0 / 343.0).abs() < 1e-9);
        assert_eq!(delay_s(Venue::Arena, 1.0, 0.0), 0.0);
        assert!(room_send(Venue::Studio, 1.0) > room_send(Venue::Studio, 0.2));
    }
}
