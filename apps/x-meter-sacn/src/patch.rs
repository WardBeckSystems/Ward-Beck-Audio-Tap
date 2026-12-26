// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The patch: meters → bars → fixtures → universes and addresses, and the DMX (Digital Multiplex lighting control) of each universe.
//!
//! The map (what a lighting desk patches):
//! - Each metered flow, in the order of the list (sorted by id when the list is "all"), gives one bar for each of its
//!   channels (a stereo POD-22: two bars; a 5.1 flow: six).
//! - Each bar is one fixture for each segment of the scale (`STD` 41, `EXT` 57, WIDE 16), the bottom segment first, `PK`
//!   last.
//! - Each fixture is `mode` channels: `RGB` 3 (red, green, blue), RGBW 4 (white = the grey part of the colour),
//!   DIMMER 1 (the lamp's level only).
//! - The first bar starts at `start universe` / `start address`. The bars follow on without gaps, but a bar never
//!   crosses into the next universe: a bar that does not fit starts at address 1 of the next universe. So a bar is
//!   always one block of one universe (`STD` `RGB`: 123 channels, four bars a universe: addresses 1, 124, 247, 370).
//! - At most `maximum universes`; the bars past them are not patched (the API (Application Programming Interface) lists them).
//! - A bar keeps its place: each (flow, channel) has a slot number, remembered while the flow is away, so no other
//!   fixture moves when flows come and go or the meter list changes. A new bar takes a new slot; when every slot is taken,
//!   the slot of a flow that is not there now. A smaller capacity (scale, mode, start, limit) forgets no slot: the bars
//!   past it wait unpatched. Only "re-address" forgets the slots (Ward-Beck-Audio-Tap#85).
//! - A universe that another sACN (Streaming Architecture for Control Networks) source of the Tap sends (LIGHTING) is
//!   never written: its bars are unpatched, and no other bar moves ([`Patch::withhold`]).

use crate::bar::Bar;
use crate::scale::{segment_colour_bytes, Scale};
use serde_json::{json, Value};
use std::collections::{BTreeSet, HashMap, HashSet};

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
    pub fn parse(text: &str) -> Option<Mode> {
        match text.to_ascii_uppercase().as_str() {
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
    pub channel: usize,
    pub universe: u16,
    /// the DMX address of its first fixture, 1 … 512
    pub address: usize,
}

/// The patch of all the bars.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Patch {
    pub bars: Vec<Placed>,
    /// "flow ch" of the bars that are not sent: they did not fit in `maximum universes`, or their universe is withheld
    pub unpatched: Vec<String>,
    /// the universes withheld because another source sends them, in order
    pub withheld: Vec<u16>,
    /// the universes used, in order
    pub universes: Vec<u16>,
    pub fixtures_per_bar: usize,
    pub footprint: usize,
}

/// Patches `meters` with the scale, the mode, the start and the limit, the first bar in the first slot.
pub fn patch(meters: &[Meter], scale: Scale, mode: Mode, start_universe: u16, start_address: usize, maximum_universes: usize) -> Patch {
    patch_kept(meters, scale, mode, start_universe, start_address, maximum_universes, &mut Vec::new())
}

/// The key of a bar in the places: its flow and its channel.
fn place_key(flow: &str, channel: usize) -> String {
    format!("{flow}#{channel}")
}

/// Patches `meters` as [`patch`] does, each bar in the slot `places` remembers for it. `places[slot]` is the key of the
/// bar that owns the slot; new bars are added to it. Why: the address of a fixture must not move when other flows come
/// and go, or a lighting desk's patch is wrong.
pub fn patch_kept(meters: &[Meter], scale: Scale, mode: Mode, start_universe: u16, start_address: usize, maximum_universes: usize, places: &mut Vec<String>) -> Patch {
    let fixtures = scale.fixtures().len();
    let span = fixtures * mode.footprint();
    let last = (start_universe as usize + maximum_universes.max(1) - 1).min(crate::UNIVERSE_MAXIMUM as usize);
    let start_address = start_address.clamp(1, 512);
    // how many bars the first universe (from the start address) and each next one hold
    let (first_holds, each_holds) = ((513 - start_address) / span, 512 / span);
    let capacity = first_holds + (last + 1).saturating_sub(start_universe as usize + 1) * each_holds;
    let wanted: Vec<(&Meter, usize, String)> = meters.iter().flat_map(|meter| (0..meter.channels).map(move |channel| (meter, channel, place_key(&meter.flow, channel)))).collect();
    let present: HashSet<&str> = wanted.iter().map(|(_, _, key)| key.as_str()).collect();
    let mut slots: HashMap<String, usize> = places.iter().enumerate().map(|(slot, key)| (key.clone(), slot)).collect();
    let mut patched = Patch { fixtures_per_bar: fixtures, footprint: mode.footprint(), ..Default::default() };
    let mut placed: Vec<(usize, &Meter, usize)> = Vec::new();
    // where the search for a slot of an absent flow goes on
    let mut reuse_from = 0;
    for (meter, channel, key) in &wanted {
        let slot = if let Some(slot) = slots.get(key) {
            // a slot past the capacity of now stays this bar's: the capacity can come back
            Some(*slot).filter(|slot| *slot < capacity)
        } else if places.len() < capacity {
            places.push(key.clone());
            Some(places.len() - 1)
        } else {
            let end = places.len().min(capacity);
            let free = (reuse_from..end).find(|slot| !present.contains(places[*slot].as_str()));
            if let Some(slot) = free {
                reuse_from = slot + 1;
                places[slot] = key.clone();
            } else {
                reuse_from = end;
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
        patched.bars.push(Placed { flow: meter.flow.clone(), label: meter.label.clone(), channel, universe: universe as u16, address });
        if patched.universes.last() != Some(&(universe as u16)) {
            patched.universes.push(universe as u16);
        }
    }
    patched
}

impl Patch {
    /// Takes the bars of the `reserved` universes out of the patch. Why: those universes belong to another source, and a
    /// lighting desk would merge the two. The other bars keep their addresses.
    pub fn withhold(&mut self, reserved: &BTreeSet<u16>) {
        self.withheld = self.universes.iter().filter(|universe| reserved.contains(universe)).copied().collect();
        if self.withheld.is_empty() {
            return;
        }
        self.universes.retain(|universe| !reserved.contains(universe));
        let unpatched = &mut self.unpatched;
        self.bars.retain(|bar| {
            let free = !reserved.contains(&bar.universe);
            if !free {
                unpatched.push(format!("{} {}", bar.flow, bar.channel + 1));
            }
            free
        });
    }

    /// Gives the map for the API: one row per bar.
    pub fn json(&self) -> Value {
        json!({
            "fixtures_per_bar": self.fixtures_per_bar,
            "footprint": self.footprint,
            "universes": self.universes,
            "bars": self.bars.iter().map(|bar| json!({
                "flow": bar.flow, "label": bar.label, "ch": bar.channel + 1, "universe": bar.universe, "address": bar.address,
                "last_address": bar.address + self.fixtures_per_bar * self.footprint - 1,
            })).collect::<Vec<_>>(),
            "unpatched": self.unpatched,
            "withheld": self.withheld,
        })
    }
}

/// How a lamp is written.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Look {
    pub mode: Mode,
    pub scale: Scale,
    /// the MXL (Media eXchange Layer) colours (blue for green, purple for yellow)
    pub mxl: bool,
    /// an unlit lamp's level, 0 … 1 of its colour (0 = black)
    pub unlit: f64,
    /// the level of every lamp, 0 … 1
    pub level: f64,
}

/// Writes the fixtures of one bar (`lit`: one flag per fixture, the bottom first) into `dmx` at its address.
pub fn render_bar(dmx: &mut [u8; 512], address: usize, lit: &[bool], look: &Look) {
    let fixtures = look.scale.fixtures();
    let maximum_position = look.scale.maximum_position();
    let footprint = look.mode.footprint();
    for (index, (position, on)) in fixtures.iter().zip(lit).enumerate() {
        let brightness = (if *on { 1.0 } else { look.unlit }) * look.level;
        let at = address - 1 + index * footprint;
        if at + footprint > 512 {
            return;
        }
        let colour_bytes = segment_colour_bytes(*position, maximum_position, look.mxl).map(|component| (component as f64 * brightness).round().clamp(0.0, 255.0) as u8);
        match look.mode {
            Mode::Rgb => dmx[at..at + 3].copy_from_slice(&colour_bytes),
            Mode::Rgbw => {
                let white = colour_bytes[0].min(colour_bytes[1]).min(colour_bytes[2]);
                dmx[at..at + 4].copy_from_slice(&[colour_bytes[0] - white, colour_bytes[1] - white, colour_bytes[2] - white, white]);
            }
            Mode::Dimmer => dmx[at] = (255.0 * brightness).round().clamp(0.0, 255.0) as u8,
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
        let bar_count = patch.bars.len();
        Rig { patch, bars: vec![Bar::default(); bar_count] }
    }

    /// Makes the rig for a patch, each bar going on from the state of the same (flow, channel) in `previous`. Why: a
    /// flow that comes or goes must not reset the fall and the hold dot of the other bars. A bar of another scale starts
    /// afresh: its hold dot is a segment of the old scale.
    pub fn following(patch: Patch, previous: Option<Rig>) -> Rig {
        let mut rig = Rig::new(patch);
        let Some(previous) = previous.filter(|previous| previous.patch.fixtures_per_bar == rig.patch.fixtures_per_bar) else { return rig };
        let mut states: HashMap<(String, usize), Bar> = previous.patch.bars.into_iter().map(|bar| (bar.flow, bar.channel)).zip(previous.bars).collect();
        for (bar, state_of_bar) in rig.patch.bars.iter().zip(rig.bars.iter_mut()) {
            if let Some(previous_state) = states.remove(&(bar.flow.clone(), bar.channel)) {
                *state_of_bar = previous_state;
            }
        }
        rig
    }

    /// Moves every bar `delta_seconds` seconds with `levels(flow, channel) → (peak_decibels, rms_decibels)`, and gives the DMX of each universe.
    pub fn frame(&mut self, look: &Look, law: crate::bar::Law, delta_seconds: f64, levels: &dyn Fn(&str, usize) -> (f64, f64)) -> Vec<(u16, [u8; 512])> {
        let mut out: Vec<(u16, [u8; 512])> = self.patch.universes.iter().map(|universe| (*universe, [0u8; 512])).collect();
        for (bar, state_of_bar) in self.patch.bars.iter().zip(self.bars.iter_mut()) {
            let (peak, rms) = levels(&bar.flow, bar.channel);
            let lit = state_of_bar.step(look.scale, law, peak, rms, delta_seconds);
            if let Some((_, dmx)) = out.iter_mut().find(|(universe, _)| *universe == bar.universe) {
                render_bar(dmx, bar.address, &lit, look);
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bar::Law;

    fn meter(id: &str, channel: usize) -> Meter {
        Meter { flow: id.into(), label: id.to_uppercase(), channels: channel }
    }

    /// `STD` `RGB`: 123 channels a bar, four bars a universe at 1, 124, 247, 370; the fifth starts the next universe.
    #[test]
    fn standard_colour_packs_four_bars_a_universe() {
        let patched = patch(&[meter("a", 2), meter("b", 6)], Scale::Std, Mode::Rgb, 1, 1, 64);
        let at: Vec<(u16, usize)> = patched.bars.iter().map(|bar| (bar.universe, bar.address)).collect();
        assert_eq!(at, [(1, 1), (1, 124), (1, 247), (1, 370), (2, 1), (2, 124), (2, 247), (2, 370)]);
        assert_eq!(patched.universes, [1, 2]);
        assert_eq!(patched.json()["bars"][3]["last_address"], 492);
    }

    /// The start address moves only the first universe; the limit leaves bars unpatched; RGBW and WIDE pack tighter.
    #[test]
    fn start_address_limit_and_modes() {
        let patched = patch(&[meter("a", 8)], Scale::Std, Mode::Rgb, 10, 300, 1);
        assert_eq!((patched.bars[0].universe, patched.bars[0].address), (10, 300));
        assert!(patch(&[meter("a", 1)], Scale::Std, Mode::Rgb, 10, 400, 1).bars.is_empty(), "400 + 123 crosses 512: the bar moves to 11, past the limit");
        assert_eq!(patched.bars.len(), 1, "the next bar would need universe 11");
        assert_eq!(patched.unpatched.len(), 7);
        let wide = patch(&[meter("a", 8)], Scale::Wide, Mode::Rgbw, 1, 1, 64);
        assert_eq!(wide.bars[7].address, 1 + 7 * 64);
        assert_eq!(wide.universes, [1], "8 bars of 16 RGBW fill one universe exactly");
        let dimmers = patch(&[meter("a", 64)], Scale::Ext, Mode::Dimmer, 1, 1, 64);
        assert_eq!(dimmers.universes.len(), 8, "8 bars of 57 dimmers a universe");
    }

    /// A flow that leaves moves nothing; it comes back to its place; a new flow takes a new one.
    #[test]
    fn places_are_kept_when_flows_come_and_go() {
        let mut places = Vec::new();
        let at = |meters: &[Meter], places: &mut Vec<String>| {
            patch_kept(meters, Scale::Std, Mode::Rgb, 1, 1, 64, places).bars.iter().map(|bar| (bar.flow.clone(), bar.universe, bar.address)).collect::<Vec<_>>()
        };
        let first = at(&[meter("b", 2), meter("c", 1)], &mut places);
        assert_eq!(first, [("b".into(), 1, 1), ("b".into(), 1, 124), ("c".into(), 1, 247)]);
        assert_eq!(at(&[meter("c", 1)], &mut places), [("c".into(), 1, 247)], "b left: c stays");
        assert_eq!(at(&[meter("a", 2), meter("b", 2), meter("c", 1)], &mut places)[..3], first[..], "a sorts first but takes the next places");
        assert_eq!(places, ["b#0", "b#1", "c#0", "a#0", "a#1"]);
    }

    /// When every slot is taken, a new flow takes the slot of one that is away, never of one that is there.
    #[test]
    fn a_full_rig_reuses_the_slots_of_absent_flows() {
        let mut places = Vec::new();
        patch_kept(&[meter("old", 2), meter("stays", 2)], Scale::Std, Mode::Rgb, 1, 1, 1, &mut places);
        let patched = patch_kept(&[meter("new", 3), meter("stays", 2)], Scale::Std, Mode::Rgb, 1, 1, 1, &mut places);
        let at: Vec<(&str, usize)> = patched.bars.iter().map(|bar| (bar.flow.as_str(), bar.address)).collect();
        assert_eq!(at, [("new", 1), ("new", 124), ("stays", 247), ("stays", 370)]);
        assert_eq!(patched.unpatched, ["new 3"]);
    }

    /// Gives (flow, channel, universe, address) of each bar.
    fn addresses(patched: &Patch) -> Vec<(String, usize, u16, usize)> {
        patched.bars.iter().map(|bar| (bar.flow.clone(), bar.channel, bar.universe, bar.address)).collect()
    }

    /// A smaller capacity forgets no slot: `STD`, then `EXT` in the same universes, then `STD` gives the same map.
    #[test]
    fn a_smaller_capacity_keeps_the_places() {
        let meters = [meter("a", 2), meter("b", 6)];
        let mut places = Vec::new();
        let first = patch_kept(&meters, Scale::Std, Mode::Rgb, 1, 1, 2, &mut places);
        assert_eq!(first.bars.len(), 8);
        let extended = patch_kept(&meters, Scale::Ext, Mode::Rgb, 1, 1, 2, &mut places);
        assert_eq!((extended.bars.len(), extended.unpatched.len()), (4, 4), "two extended bars a universe");
        assert_eq!(addresses(&patch_kept(&meters, Scale::Std, Mode::Rgb, 1, 1, 2, &mut places)), addresses(&first));
    }

    /// A withheld universe is never written: its bars are unpatched and the others stay where they are.
    #[test]
    fn a_withheld_universe_is_not_written() {
        let patched = patch(&[meter("a", 12)], Scale::Std, Mode::Rgb, 100, 1, 64);
        let mut withheld = patched.clone();
        withheld.withhold(&BTreeSet::from([101, 102, 500]));
        assert_eq!((withheld.universes.as_slice(), withheld.withheld.as_slice()), (&[100u16][..], &[101u16, 102][..]));
        assert_eq!(addresses(&withheld), addresses(&patched)[..4].to_vec());
        assert_eq!(withheld.unpatched.len(), 8);
        let mut rig = Rig::new(withheld);
        let look = Look { mode: Mode::Rgb, scale: Scale::Std, mxl: false, unlit: 1.0, level: 1.0 };
        let frames = rig.frame(&look, Law::Pod22, 1.0 / 44.0, &|_, _| (0.0, 0.0));
        assert_eq!(frames.iter().map(|(universe, _)| *universe).collect::<Vec<_>>(), [100]);
    }

    /// A new patch keeps the hold dot of a bar that was there; a new bar starts dark; another scale starts afresh.
    #[test]
    fn a_new_patch_keeps_the_movement() {
        let look = Look { mode: Mode::Dimmer, scale: Scale::Std, mxl: false, unlit: 0.0, level: 1.0 };
        let mut places = Vec::new();
        let mut rig = Rig::new(patch_kept(&[meter("b", 1)], Scale::Std, Mode::Dimmer, 1, 1, 64, &mut places));
        rig.frame(&look, Law::Pod22, 0.1, &|_, _| (-10.0, -60.0));
        let held = |frame: &[(u16, [u8; 512])], address: usize| frame[0].1[address - 1 + 33] == 255;
        let silence = |_: &str, _: usize| (f64::NEG_INFINITY, f64::NEG_INFINITY);
        let patched = patch_kept(&[meter("a", 1), meter("b", 1)], Scale::Std, Mode::Dimmer, 1, 1, 64, &mut places);
        let mut rig = Rig::following(patched.clone(), Some(rig));
        let frame = rig.frame(&look, Law::Pod22, 0.02, &silence);
        assert!(held(&frame, 1), "b holds its dot at +8");
        assert!(!held(&frame, 42), "a is new");
        let mut other_scale = patched;
        other_scale.fixtures_per_bar = 57;
        assert!(Rig::following(other_scale, Some(rig)).bars.iter().all(|bar| format!("{bar:?}") == format!("{:?}", Bar::default())));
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

    /// A frame of the rig: a flow at 0 dBFS lights its whole bar red at `PK`; silence on the other leaves it black.
    #[test]
    fn rig_frame() {
        let patched = patch(&[meter("loud", 1), meter("quiet", 1)], Scale::Std, Mode::Rgb, 5, 1, 64);
        let mut rig = Rig::new(patched);
        let look = Look { mode: Mode::Rgb, scale: Scale::Std, mxl: false, unlit: 0.0, level: 1.0 };
        let levels = |flow: &str, _channel: usize| if flow == "loud" { (0.0, 0.0) } else { (f64::NEG_INFINITY, f64::NEG_INFINITY) };
        let mut out = Vec::new();
        for _ in 0..22 {
            out = rig.frame(&look, Law::Pod22, 1.0 / 44.0, &levels);
        }
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].0, 5);
        assert_eq!(&out[0].1[120..123], &[0xdc, 0x26, 0x26], "PK lit");
        assert!(out[0].1[123..246].iter().all(|byte| *byte == 0));
    }
}
