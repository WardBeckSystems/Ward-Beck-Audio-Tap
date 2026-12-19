// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! One bar of lamps: the POD-22's movement for one channel (POD22.WBSps.ca/web/pod22/ballistics.ts), in Rust.
//!
//! Why: the rig shows what the face shows. The face computes the lit segments in the browser; the Tap must compute
//! the same lamps from the same levels without a browser. The laws:
//!
//! - POD-22 (the POD-22 and every micro POD-22): the bar follows RMS + 18 (0 VU = −18 dBFS), attack 10 ms, Type 2
//!   fall (24 dB in 3.0 s); the hold dot holds the PPM (peak + 18) 1.5 s, then falls 60 segments a second (the face's
//!   90 frames, then one segment a frame at 60 frames a second); PK lights at a peak ≥ −0.1 dBFS or a PPM at the clip
//!   (+14 STD, +22 EXT).
//! - VU (a needle VU as a bar): RMS + 18 through the VU's 300 ms (a first-order rise and fall, τ 65 ms: 99 % in
//!   300 ms), no hold dot, no PK: the needle has neither.
//! - PPM (a peak meter as a bar): PPM (peak + 18), attack 10 ms, fall 24 dB in 2.8 s (IEC 60268-10 Type II), the hold
//!   dot and PK as the POD-22.

use crate::scale::Scale;

/// The law of a bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Law {
    Pod22,
    Vu,
    Ppm,
}

impl Law {
    /// The names on the face and in the API.
    pub const NAMES: [&'static str; 3] = ["POD-22", "VU", "PPM"];
    /// Reads a name.
    pub fn parse(s: &str) -> Option<Law> {
        match s.to_ascii_uppercase().as_str() {
            "POD-22" | "POD22" => Some(Law::Pod22),
            "VU" => Some(Law::Vu),
            "PPM" => Some(Law::Ppm),
            _ => None,
        }
    }
    /// Gives the name.
    pub fn name(self) -> &'static str {
        Law::NAMES[self as usize]
    }
}

/// The hold of the dot, in seconds.
const HOLD_S: f64 = 1.5;
/// The fall of the dot after the hold, in segments a second.
const DOT_FALL: f64 = 60.0;

/// The state of one bar.
#[derive(Clone, Debug)]
pub struct Bar {
    smooth: f64,
    held: i32,
    hold_left: f64,
    fall: f64,
}

impl Default for Bar {
    fn default() -> Self {
        Bar { smooth: -100.0, held: -1, hold_left: 0.0, fall: 0.0 }
    }
}

impl Bar {
    /// Moves the bar `dt` seconds with the channel's `peak_db` and `rms_db` (dBFS), and gives the lit flag of each
    /// fixture of `scale` (the bottom first, PK last).
    pub fn step(&mut self, scale: Scale, law: Law, peak_db: f64, rms_db: f64, dt: f64) -> Vec<bool> {
        let dt = dt.clamp(0.001, 0.1);
        let ppm = if peak_db.is_finite() { peak_db + 18.0 } else { -90.0 };
        let vu = if rms_db.is_finite() { rms_db + 18.0 } else { -90.0 };
        let target = if law == Law::Ppm { ppm } else { vu };
        if law == Law::Vu {
            self.smooth += (1.0 - (-dt / 0.065).exp()) * (target - self.smooth);
        } else if target >= self.smooth {
            self.smooth += (1.0 - (-dt / 0.010).exp()) * (target - self.smooth);
        } else {
            let rate = if law == Law::Ppm { 24.0 / 2.8 } else { 24.0 / 3.0 };
            self.smooth = (self.smooth - rate * dt).max(target);
        }
        let n = scale.labels().len();
        let max_idx = n as i32 - 1;
        let mut lit = vec![false; n];
        let top = scale.seg_index(self.smooth);
        for i in 0..=top.min(max_idx - 1) {
            lit[i as usize] = true;
        }
        if law != Law::Vu {
            let pk = scale.seg_index(ppm);
            if pk >= self.held {
                self.held = pk;
                self.hold_left = HOLD_S;
                self.fall = 0.0;
            } else if self.hold_left > 0.0 {
                self.hold_left -= dt;
            } else {
                self.fall += DOT_FALL * dt;
                let drop = self.fall.floor();
                self.fall -= drop;
                self.held = (self.held - drop as i32).max(-1);
            }
            if (0..=max_idx).contains(&self.held) {
                lit[self.held as usize] = true;
            }
            let clip = if scale.extended() { 22.0 } else { 14.0 };
            if peak_db >= -0.1 || ppm >= clip {
                lit[max_idx as usize] = true;
            }
        }
        // the fixtures of the scale (WIDE: 16 of the 41)
        let min_p = scale.min_p();
        scale.fixtures().iter().map(|p| lit[(p - min_p) as usize]).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(law: Law, scale: Scale, peak: f64, rms: f64, secs: f64) -> (Bar, Vec<bool>) {
        let mut b = Bar::default();
        let mut lit = Vec::new();
        for _ in 0..(secs * 44.0) as usize {
            lit = b.step(scale, law, peak, rms, 1.0 / 44.0);
        }
        (b, lit)
    }

    /// Just over 0 VU (−17.9 dBFS RMS; the bar nears −18 from below and never quite reaches it, as on the face) lights the bar up to the 0 segment (index 25) and not above, except the hold dot at the PPM.
    #[test]
    fn zero_vu_lights_to_zero() {
        let (_, lit) = run(Law::Pod22, Scale::Std, -17.9, -17.9, 1.0);
        assert!(lit[..=25].iter().all(|x| *x));
        assert!(lit[26..].iter().all(|x| !*x), "{lit:?}");
        let (_, lit) = run(Law::Pod22, Scale::Std, -10.0, -17.9, 1.0);
        assert!(lit[33] && !lit[32] && !lit[40], "the hold dot at +8, no PK");
    }

    /// A peak at 0 dBFS lights PK; silence turns all off after the fall; a VU bar never shows PK or a dot.
    #[test]
    fn pk_silence_and_vu() {
        let (mut b, lit) = run(Law::Pod22, Scale::Std, 0.0, -20.0, 0.5);
        assert!(lit[40]);
        let mut lit = Vec::new();
        for _ in 0..(10.0 * 44.0) as usize {
            lit = b.step(Scale::Std, Law::Pod22, f64::NEG_INFINITY, f64::NEG_INFINITY, 1.0 / 44.0);
        }
        assert!(lit.iter().all(|x| !*x), "Type 2 fall and the dot fall reach the floor in 10 s");
        let (_, lit) = run(Law::Vu, Scale::Std, 0.0, -17.9, 1.0);
        assert!(!lit[40] && lit[25] && !lit[26]);
    }

    /// The wide scale gives 16 lamps; its top lamp is PK.
    #[test]
    fn wide_has_sixteen() {
        let (_, lit) = run(Law::Pod22, Scale::Wide, 0.0, -18.0, 0.5);
        assert_eq!(lit.len(), 16);
        assert!(lit[15]);
    }
}
