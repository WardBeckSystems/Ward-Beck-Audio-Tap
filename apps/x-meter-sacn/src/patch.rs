// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The patch: meters → bars → fixtures → universes and addresses, and the DMX of each universe.
//!
//! The map (what a lighting desk patches):
//! - Each metered flow, in the order of the list (sorted by id when the list is "all"), gives one bar for each of its
//!   channels (a stereo POD-22: two bars; a 5.1 flow: six).
//! - Each bar is one fixture for each segment of the scale (STD 41, EXT 57, WIDE 16), the bottom segment first, PK
//!   last.
//! - Each fixture is `mode` channels: RGB 3 (red, green, blue), RGBW 4 (white = the grey part of the colour),
//!   DIMMER 1 (the lamp's level only).
//! - The first bar starts at `start universe` / `start address`. The bars follow on without gaps, but a bar never
//!   crosses into the next universe: a bar that does not fit starts at address 1 of the next universe. So a bar is
//!   always one block of one universe (STD RGB: 123 channels, four bars a universe: addresses 1, 124, 247, 370).
//! - At most `max universes`; the bars past them are not patched (the API lists them).
//! - A bar keeps its place: each (flow, channel) has a slot number, remembered while the flow is away, so no other
//!   fixture moves when flows come and go. A new bar takes a new slot; when every slot is taken, the slot of a flow that is
//!   not there now (Ward-Beck-Audio-Tap#85).

use crate::bar::Bar;
use crate::scale::{seg_rgb, Scale};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet};

/// The channels of one fixture.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Rgb,
    Rgbw,
    Dimmer,
}

impl Mode {
    /// The names on the face and in the API.
    pub const NAMES: [&'static str; 3] = ["RGB", "RGBW", "DIMMER"];
    /// Reads a name.
    pub fn parse(s: &str) -> Option<Mode> {
        match s.to_ascii_uppercase().as_str() {
            "RGB" => Some(Mode::Rgb),
            "RGBW" => Some(Mode::Rgbw),
            "DIMMER" | "DIM" => Some(Mode::Dimmer),
            _ => None,
        }
    }
    /// Gives the name.
    pub fn name(self) -> &'static str {
        Mode::NAMES[self as usize]
    }
    /// The DMX channels of one fixture.
    pub fn footprint(self) -> usize {
        match self {
            Mode::Rgb => 3,
            Mode::Rgbw => 4,
            Mode::Dimmer => 1,
        }
    }
}

/// One metered flow: its id, its name, its channels.
#[derive(Clone, Debug, PartialEq)]
pub struct Meter {
    pub flow: String,
    pub label: String,
    pub channels: usize,
}

/// One patched bar.
#[derive(Clone, Debug, PartialEq)]
pub struct Placed {
    pub flow: String,
    pub label: String,
    /// the channel of the flow, from 0
    pub ch: usize,
    pub universe: u16,
    /// the DMX address of its first fixture, 1 … 512
    pub address: usize,
}

/// The patch of all the bars.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Patch {
    pub bars: Vec<Placed>,
    /// "flow ch" of the bars that did not fit in `max universes`
    pub unpatched: Vec<String>,
    /// the universes used, in order
    pub universes: Vec<u16>,
    pub fixtures_per_bar: usize,
    pub footprint: usize,
}

/// Patches `meters` with the scale, the mode, the start and the limit, the first bar in the first slot.
pub fn patch(meters: &[Meter], scale: Scale, mode: Mode, start_universe: u16, start_address: usize, max_universes: usize) -> Patch {
    patch_kept(meters, scale, mode, start_universe, start_address, max_universes, &mut Vec::new())
}

/// The key of a bar in the places: its flow and its channel.
fn place_key(flow: &str, channel: usize) -> String {
    format!("{flow}#{channel}")
}

/// Patches `meters` as [`patch`] does, each bar in the slot `places` remembers for it. `places[slot]` is the key of the
/// bar that owns the slot; new bars are added to it. Why: the address of a fixture must not move when other flows come
/// and go, or a lighting desk's patch is wrong.
pub fn patch_kept(meters: &[Meter], scale: Scale, mode: Mode, start_universe: u16, start_address: usize, max_universes: usize, places: &mut Vec<String>) -> Patch {
    let fixtures = scale.fixtures().len();
    let span = fixtures * mode.footprint();
    let last = (start_universe as usize + max_universes.max(1) - 1).min(crate::UNIVERSE_MAX as usize);
    let start_address = start_address.clamp(1, 512);
    // how many bars the first universe (from the start address) and each next one hold
    let (first_holds, each_holds) = ((513 - start_address) / span, 512 / span);
    let capacity = first_holds + (last + 1).saturating_sub(start_universe as usize + 1) * each_holds;
    places.truncate(capacity);
    let wanted: Vec<(&Meter, usize, String)> = meters.iter().flat_map(|meter| (0..meter.channels).map(move |channel| (meter, channel, place_key(&meter.flow, channel)))).collect();
    let present: HashSet<&str> = wanted.iter().map(|(_, _, key)| key.as_str()).collect();
    let mut slots: HashMap<String, usize> = places.iter().enumerate().map(|(slot, key)| (key.clone(), slot)).collect();
    let mut patched = Patch { fixtures_per_bar: fixtures, footprint: mode.footprint(), ..Default::default() };
    let mut placed: Vec<(usize, &Meter, usize)> = Vec::new();
    // where the search for a slot of an absent flow goes on
    let mut reuse_from = 0;
    for (meter, channel, key) in &wanted {
        let slot = if let Some(slot) = slots.get(key) {
            Some(*slot)
        } else if places.len() < capacity {
            places.push(key.clone());
            Some(places.len() - 1)
        } else {
            let free = (reuse_from..places.len()).find(|slot| !present.contains(places[*slot].as_str()));
            if let Some(slot) = free {
                reuse_from = slot + 1;
                places[slot] = key.clone();
            } else {
                reuse_from = places.len();
            }
            free
        };
        match slot {
            Some(slot) => {
                slots.insert(key.clone(), slot);
                placed.push((slot, meter, *channel));
            }
            None => patched.unpatched.push(format!("{} {}", meter.flow, channel + 1)),
        }
    }
    placed.sort_by_key(|(slot, _, _)| *slot);
    for (slot, meter, channel) in placed {
        let (universe, address) = if slot < first_holds {
            (start_universe as usize, start_address + slot * span)
        } else {
            let past = slot - first_holds;
            (start_universe as usize + 1 + past / each_holds, 1 + past % each_holds * span)
        };
        patched.bars.push(Placed { flow: meter.flow.clone(), label: meter.label.clone(), ch: channel, universe: universe as u16, address });
        if patched.universes.last() != Some(&(universe as u16)) {
            patched.universes.push(universe as u16);
        }
    }
    patched
}

impl Patch {
    /// Gives the map for the API: one row per bar.
    pub fn json(&self) -> Value {
        json!({
            "fixtures_per_bar": self.fixtures_per_bar,
            "footprint": self.footprint,
            "universes": self.universes,
            "bars": self.bars.iter().map(|b| json!({
                "flow": b.flow, "label": b.label, "ch": b.ch + 1, "universe": b.universe, "address": b.address,
                "last_address": b.address + self.fixtures_per_bar * self.footprint - 1,
            })).collect::<Vec<_>>(),
            "unpatched": self.unpatched,
        })
    }
}

/// How a lamp is written.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub mode: Mode,
    pub scale: Scale,
    /// the MXL colours (blue for green, purple for yellow)
    pub mxl: bool,
    /// an unlit lamp's level, 0 … 1 of its colour (0 = black)
    pub unlit: f64,
    /// the level of every lamp, 0 … 1
    pub level: f64,
}

/// Writes the fixtures of one bar (`lit`: one flag per fixture, the bottom first) into `dmx` at its address.
pub fn render_bar(dmx: &mut [u8; 512], address: usize, lit: &[bool], look: &Look) {
    let fixtures = look.scale.fixtures();
    let max_p = look.scale.max_p();
    let fp = look.mode.footprint();
    for (i, (p, on)) in fixtures.iter().zip(lit).enumerate() {
        let k = (if *on { 1.0 } else { look.unlit }) * look.level;
        let at = address - 1 + i * fp;
        if at + fp > 512 {
            return;
        }
        let rgb = seg_rgb(*p, max_p, look.mxl).map(|c| (c as f64 * k).round().clamp(0.0, 255.0) as u8);
        match look.mode {
            Mode::Rgb => dmx[at..at + 3].copy_from_slice(&rgb),
            Mode::Rgbw => {
                let w = rgb[0].min(rgb[1]).min(rgb[2]);
                dmx[at..at + 4].copy_from_slice(&[rgb[0] - w, rgb[1] - w, rgb[2] - w, w]);
            }
            Mode::Dimmer => dmx[at] = (255.0 * k).round().clamp(0.0, 255.0) as u8,
        }
    }
}

/// The bars and their state: the patch plus a Bar for each patched bar.
pub struct Rig {
    pub patch: Patch,
    pub bars: Vec<Bar>,
}

impl Rig {
    /// Makes the rig for a patch.
    pub fn new(patch: Patch) -> Rig {
        let n = patch.bars.len();
        Rig { patch, bars: vec![Bar::default(); n] }
    }

    /// Moves every bar `dt` seconds with `levels(flow, ch) → (peak_db, rms_db)`, and gives the DMX of each universe.
    pub fn frame(&mut self, look: &Look, law: crate::bar::Law, dt: f64, levels: &dyn Fn(&str, usize) -> (f64, f64)) -> Vec<(u16, [u8; 512])> {
        let mut out: Vec<(u16, [u8; 512])> = self.patch.universes.iter().map(|u| (*u, [0u8; 512])).collect();
        for (b, st) in self.patch.bars.iter().zip(self.bars.iter_mut()) {
            let (pk, rms) = levels(&b.flow, b.ch);
            let lit = st.step(look.scale, law, pk, rms, dt);
            if let Some((_, dmx)) = out.iter_mut().find(|(u, _)| *u == b.universe) {
                render_bar(dmx, b.address, &lit, look);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bar::Law;

    fn m(id: &str, ch: usize) -> Meter {
        Meter { flow: id.into(), label: id.to_uppercase(), channels: ch }
    }

    /// STD RGB: 123 channels a bar, four bars a universe at 1, 124, 247, 370; the fifth starts the next universe.
    #[test]
    fn std_rgb_packs_four_bars_a_universe() {
        let p = patch(&[m("a", 2), m("b", 6)], Scale::Std, Mode::Rgb, 1, 1, 64);
        let at: Vec<(u16, usize)> = p.bars.iter().map(|b| (b.universe, b.address)).collect();
        assert_eq!(at, [(1, 1), (1, 124), (1, 247), (1, 370), (2, 1), (2, 124), (2, 247), (2, 370)]);
        assert_eq!(p.universes, [1, 2]);
        assert_eq!(p.json()["bars"][3]["last_address"], 492);
    }

    /// The start address moves only the first universe; the limit leaves bars unpatched; RGBW and WIDE pack tighter.
    #[test]
    fn start_address_limit_and_modes() {
        let p = patch(&[m("a", 8)], Scale::Std, Mode::Rgb, 10, 300, 1);
        assert_eq!((p.bars[0].universe, p.bars[0].address), (10, 300));
        assert!(patch(&[m("a", 1)], Scale::Std, Mode::Rgb, 10, 400, 1).bars.is_empty(), "400 + 123 crosses 512: the bar moves to 11, past the limit");
        assert_eq!(p.bars.len(), 1, "the next bar would need universe 11");
        assert_eq!(p.unpatched.len(), 7);
        let w = patch(&[m("a", 8)], Scale::Wide, Mode::Rgbw, 1, 1, 64);
        assert_eq!(w.bars[7].address, 1 + 7 * 64);
        assert_eq!(w.universes, [1], "8 bars of 16 RGBW fill one universe exactly");
        let d = patch(&[m("a", 64)], Scale::Ext, Mode::Dimmer, 1, 1, 64);
        assert_eq!(d.universes.len(), 8, "8 bars of 57 dimmers a universe");
    }

    /// A flow that leaves moves nothing; it comes back to its place; a new flow takes a new one.
    #[test]
    fn places_are_kept_when_flows_come_and_go() {
        let mut places = Vec::new();
        let at = |meters: &[Meter], places: &mut Vec<String>| {
            patch_kept(meters, Scale::Std, Mode::Rgb, 1, 1, 64, places).bars.iter().map(|bar| (bar.flow.clone(), bar.universe, bar.address)).collect::<Vec<_>>()
        };
        let first = at(&[m("b", 2), m("c", 1)], &mut places);
        assert_eq!(first, [("b".into(), 1, 1), ("b".into(), 1, 124), ("c".into(), 1, 247)]);
        assert_eq!(at(&[m("c", 1)], &mut places), [("c".into(), 1, 247)], "b left: c stays");
        assert_eq!(at(&[m("a", 2), m("b", 2), m("c", 1)], &mut places)[..3], first[..], "a sorts first but takes the next places");
        assert_eq!(places, ["b#0", "b#1", "c#0", "a#0", "a#1"]);
    }

    /// When every slot is taken, a new flow takes the slot of one that is away, never of one that is there.
    #[test]
    fn a_full_rig_reuses_the_slots_of_absent_flows() {
        let mut places = Vec::new();
        patch_kept(&[m("old", 2), m("stays", 2)], Scale::Std, Mode::Rgb, 1, 1, 1, &mut places);
        let patched = patch_kept(&[m("new", 3), m("stays", 2)], Scale::Std, Mode::Rgb, 1, 1, 1, &mut places);
        let at: Vec<(&str, usize)> = patched.bars.iter().map(|bar| (bar.flow.as_str(), bar.address)).collect();
        assert_eq!(at, [("new", 1), ("new", 124), ("stays", 247), ("stays", 370)]);
        assert_eq!(patched.unpatched, ["new 3"]);
    }

    /// A lit fixture is its segment colour; an unlit one is its colour × unlit; RGBW splits the white; DIMMER is 255.
    #[test]
    fn render_colours() {
        let look = Look { mode: Mode::Rgb, scale: Scale::Std, mxl: false, unlit: 0.0, level: 1.0 };
        let mut dmx = [0u8; 512];
        let mut lit = vec![false; 41];
        lit[25] = true;
        lit[0] = true;
        render_bar(&mut dmx, 1, &lit, &look);
        assert_eq!(&dmx[0..3], &[0x22, 0xc5, 0x5e], "PR green");
        assert_eq!(&dmx[75..78], &[0xef, 0x44, 0x44], "0 VU red");
        assert_eq!(&dmx[3..6], &[0, 0, 0], "unlit black");
        render_bar(&mut dmx, 1, &lit, &Look { unlit: 0.1, ..look });
        assert_eq!(&dmx[3..6], &[3, 20, 9], "unlit at 10 %");
        render_bar(&mut dmx, 1, &lit, &Look { mode: Mode::Rgbw, ..look });
        assert_eq!(&dmx[100..104], &[0xef - 0x44, 0, 0, 0x44], "0 VU as RGBW");
        let mut dmx = [0u8; 512];
        render_bar(&mut dmx, 1, &lit, &Look { mode: Mode::Dimmer, ..look });
        assert_eq!((dmx[0], dmx[1], dmx[25]), (255, 0, 255));
    }

    /// A frame of the rig: a flow at 0 dBFS lights its whole bar red at PK; silence on the other leaves it black.
    #[test]
    fn rig_frame() {
        let p = patch(&[m("loud", 1), m("quiet", 1)], Scale::Std, Mode::Rgb, 5, 1, 64);
        let mut r = Rig::new(p);
        let look = Look { mode: Mode::Rgb, scale: Scale::Std, mxl: false, unlit: 0.0, level: 1.0 };
        let lv = |f: &str, _ch: usize| if f == "loud" { (0.0, 0.0) } else { (f64::NEG_INFINITY, f64::NEG_INFINITY) };
        let mut out = Vec::new();
        for _ in 0..22 {
            out = r.frame(&look, Law::Pod22, 1.0 / 44.0, &lv);
        }
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, 5);
        assert_eq!(&out[0].1[120..123], &[0xdc, 0x26, 0x26], "PK lit");
        assert!(out[0].1[123..246].iter().all(|c| *c == 0));
    }
}
