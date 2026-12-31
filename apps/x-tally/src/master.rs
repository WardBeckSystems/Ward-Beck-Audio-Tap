// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The TALLY MASTER and the TSL (Television Systems Limited tally protocol) OUT destinations, with no I/O.
//!
//! Why a separate file: who lights what is one job, apart from the sockets (lib.rs). The control elements come from
//! SPOG (Like.audio SPOG)'s signaling editor (LikeDotAudio/APK.softapp.SPOG, ours): the LIVE / REH mode, programme red / preview green, a lamp
//! per camera.
//!
//! - LIVE: programme red, preset green.
//! - REH (rehearsal): programme amber, preset green; nothing red goes out, so no camera operator thinks it is air.
//! - TEST ALL: every lamp red (amber in REH) while it is held on.
//!
//! The mode follows the shows (XTM (Ward-Beck XTM console) #399): each lamp follows one show (`shows`, 0 is the
//! console state). A lamp whose show is in REHEARSE is amber; ON AIR and OFF AIR give red, as LIVE. `mode` reads `reh`
//! while the console state is `rehearse`. While no show is known, the saved mode holds for all lamps, as before.

use crate::tsl::Colour;
use serde_json::{json, Map, Value};
use std::collections::HashMap;

/// The lamps of the TALLY MASTER (cameras, monitors …). Why: SPOG's grid of cams; 16 covers a truck.
pub const LAMPS: usize = 16;
/// The TSL (Television Systems Limited tally protocol) OUT destinations (multiviewer, replay, cameras …).
pub const DESTINATIONS: usize = 8;
/// The sources of the VISION MIXER (vmix/src/1 … 28).
pub const SOURCES: usize = 28;
/// The highest PTZ (Pan-Tilt-Zoom) camera number a lamp can light (the PTZ bucket's CAMERA parameter goes to 64).
pub const CAMERAS: usize = 64;

/// The slots of the shows (the parameters `shows/1/state` … `shows/24/state` of the shows plugin).
pub const SHOW_SLOTS: usize = 24;

/// The states of the shows, as the tally store has them.
///
/// Why: the lamps follow the shows, and the shows are in another plugin. The store is the one place that both read.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct ShowStates {
    /// The console state: "", "off_air", "rehearse" or "on_air".
    pub console: String,
    /// The state of the show in each slot; "" where there is no show.
    pub slots: [String; SHOW_SLOTS],
}

impl ShowStates {
    /// Reads the states from the tallies under `shows/`. None: the store does not have them (yet).
    pub fn from_store(values: &HashMap<String, Value>) -> Option<ShowStates> {
        let text = |path: &str| values.get(path).and_then(Value::as_str).map(str::to_string);
        let console = text("shows/console/state")?;
        Some(ShowStates { console, slots: std::array::from_fn(|index| text(&format!("shows/{}/state", index + 1)).unwrap_or_default()) })
    }

    /// True when a show is declared. Why: with no show, the saved mode holds.
    pub fn known(&self) -> bool {
        self.slots.iter().any(|state| !state.is_empty())
    }

    /// The state that a lamp follows: the state of its show, else the console state.
    fn followed(&self, slot: usize) -> &str {
        match slot.checked_sub(1).and_then(|index| self.slots.get(index)) {
            Some(state) if !state.is_empty() => state,
            _ => &self.console,
        }
    }
}

/// LIVE or REH. Why: the MODE keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Live,
    Reh,
}

/// The TSL version of a destination. Why: the v3.1 / v5 keys.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Version {
    V31,
    V5,
}

/// One TSL destination. Why: per destination: name, host, port, UDP (User Datagram Protocol) / TCP (Transmission Control Protocol), version, address, ON.
#[derive(Clone, Debug, PartialEq)]
pub struct Destination {
    pub name: String,
    pub host: String,
    pub port: u16,
    pub tcp: bool,
    pub version: Version,
    /// the first display: v3.1 address (0 … 126 - 15), v5 index; lamp n goes to address + n - 1
    pub address: u16,
    /// v5 screen
    pub screen: u16,
    pub on: bool,
}

/// The whole TALLY bucket. Why: one state for the API (Application Programming Interface), the lamps and the sender.
#[derive(Clone, Debug)]
pub struct Master {
    pub mode: Mode,
    pub test: bool,
    /// lamp n ← source map[n-1] (1-based; 0 = nothing)
    pub map: [usize; LAMPS],
    /// lamp n → PTZ camera cams[n-1] (0 = none). Kept in the STATEBASE, not tally.json (cams.rs, XTM (Ward-Beck XTM console)#203).
    pub cams: [u32; LAMPS],
    /// lamp n follows the show in slot shows[n-1] (0 = the console state)
    pub shows: [usize; LAMPS],
    /// lamp n is in rehearsal: its programme colour is amber. Saved, so that no lamp is red at the start of the Tap
    /// while its show is in REHEARSE.
    pub rehearse: [bool; LAMPS],
    /// the saved mode was passed to the shows once (a REH from before the shows were in the Tap)
    pub shows_joined: bool,
    pub destinations: [Destination; DESTINATIONS],
}

impl Default for Master {
    fn default() -> Master {
        const NAMES: [&str; DESTINATIONS] = ["MULTIVIEWER", "REPLAY", "CAMERAS", "DEST 4", "DEST 5", "DEST 6", "DEST 7", "DEST 8"];
        Master {
            mode: Mode::Live,
            test: false,
            map: std::array::from_fn(|index| index + 1),
            cams: [0; LAMPS],
            shows: [0; LAMPS],
            rehearse: [false; LAMPS],
            shows_joined: false,
            destinations: std::array::from_fn(|index| Destination {
                name: NAMES[index].into(),
                host: String::new(),
                // the default TSL ports: 8900 (FlowXer's default receiver), v3.1 often 4000
                port: 8900,
                tcp: false,
                version: Version::V5,
                address: 0,
                screen: 0,
                on: false,
            }),
        }
    }
}

/// One lamp's state. Why: the face, the IS-07 tallies and TSL read it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lamp {
    pub source: usize,
    pub name: String,
    pub colour: Colour,
}

fn whole_number_in_range(value: &Value, what: &str, lowest: usize, highest: usize) -> Result<usize, String> {
    match value.as_u64() {
        Some(number) if (lowest..=highest).contains(&(number as usize)) => Ok(number as usize),
        _ => Err(format!("{what}: {lowest} … {highest}")),
    }
}
fn flag(value: &Value, what: &str) -> Result<bool, String> {
    match value {
        Value::Bool(on) => Ok(*on),
        Value::Number(number) => Ok(number.as_f64().unwrap_or(0.0) != 0.0),
        _ => Err(format!("{what}: true or false")),
    }
}

impl Master {
    /// Applies a POST body (all of it checked on a copy first). Why: the face, the parameters and LOGIC.
    pub fn apply(&mut self, request: &Map<String, Value>) -> Result<(), String> {
        let mut changed = self.clone();
        changed.apply_inner(request)?;
        *self = changed;
        Ok(())
    }

    fn apply_inner(&mut self, request: &Map<String, Value>) -> Result<(), String> {
        let given = |key: &str| request.get(key).filter(|value| !value.is_null());
        if let Some(value) = given("mode") {
            self.mode = match value.as_str().unwrap_or("") {
                "live" => Mode::Live,
                "reh" => Mode::Reh,
                _ => return Err("mode: live or reh".into()),
            };
            self.rehearse = [self.mode == Mode::Reh; LAMPS];
        }
        if let Some(value) = given("test") {
            self.test = flag(value, "test")?;
        }
        if let Some(value) = given("lamp") {
            let lamp = whole_number_in_range(value, "lamp", 1, LAMPS)?;
            if let Some(source) = given("source") {
                self.map[lamp - 1] = whole_number_in_range(source, "source", 0, SOURCES)?;
            }
            if let Some(show) = given("show") {
                self.shows[lamp - 1] = whole_number_in_range(show, "show", 0, SHOW_SLOTS)?;
            }
            if let Some(camera) = given("camera") {
                self.cams[lamp - 1] = whole_number_in_range(camera, "camera", 0, CAMERAS)? as u32;
            }
        }
        if let Some(value) = given("dest") {
            let index = whole_number_in_range(value, "dest", 1, DESTINATIONS)? - 1;
            let destination = &mut self.destinations[index];
            if let Some(value) = given("name") {
                destination.name = value.as_str().ok_or("name: text")?.trim().to_uppercase();
            }
            if let Some(value) = given("host") {
                let host = value.as_str().ok_or("host: an address")?.trim().to_string();
                if !host.is_empty() && host.parse::<std::net::IpAddr>().is_err() && !host.chars().all(|camera| camera.is_ascii_alphanumeric() || camera == '.' || camera == '-') {
                    return Err("host: an IP address or a host name".into());
                }
                destination.host = host;
            }
            if let Some(value) = given("port") {
                destination.port = whole_number_in_range(value, "port", 1, 65535)? as u16;
            }
            if let Some(value) = given("proto") {
                destination.tcp = match value.as_str().unwrap_or("") {
                    "udp" => false,
                    "tcp" => true,
                    _ => return Err("proto: udp or tcp".into()),
                };
            }
            if let Some(value) = given("version") {
                destination.version = match value.as_str().unwrap_or("") {
                    "3.1" | "v3.1" => Version::V31,
                    "5" | "5.0" | "v5" => Version::V5,
                    _ => return Err("version: 3.1 or 5".into()),
                };
            }
            if let Some(value) = given("address") {
                destination.address = whole_number_in_range(value, "address", 0, 65534)? as u16;
            }
            if let Some(value) = given("screen") {
                destination.screen = whole_number_in_range(value, "screen", 0, 65535)? as u16;
            }
            if let Some(value) = given("on") {
                destination.on = flag(value, "on")?;
            }
            if destination.on && destination.host.is_empty() {
                return Err("on: set the host first".into());
            }
            if destination.version == Version::V31 && destination.address as usize + LAMPS - 1 > 126 {
                return Err(format!("address: 0 … {} for TSL 3.1 (16 lamps)", 127 - LAMPS));
            }
        }
        Ok(())
    }

    /// The colour of lamp `l` (0-based) from what is on air. Why: the one rule of the bucket (the file's header).
    pub fn colour(&self, lamp: usize, program: &[usize], preview: &[usize]) -> Colour {
        let red = if self.rehearse[lamp] { Colour::Amber } else { Colour::Red };
        if self.test {
            return red;
        }
        let source = self.map[lamp];
        if source == 0 {
            Colour::Off
        } else if program.contains(&source) {
            red
        } else if preview.contains(&source) {
            Colour::Green
        } else {
            Colour::Off
        }
    }

    /// Takes the mode and the rehearsal of each lamp from the shows. Gives true when something changed. With no
    /// show declared it changes nothing: the saved mode holds.
    ///
    /// Why: there is one rehearse state, the one of the show, not a second one in TALLY MASTER (XTM #399).
    pub fn follow_shows(&mut self, states: &ShowStates) -> bool {
        if !states.known() {
            return false;
        }
        let mode = if states.console == "rehearse" { Mode::Reh } else { Mode::Live };
        let rehearse: [bool; LAMPS] = std::array::from_fn(|lamp| states.followed(self.shows[lamp]) == "rehearse");
        let changed = mode != self.mode || rehearse != self.rehearse;
        self.mode = mode;
        self.rehearse = rehearse;
        changed
    }

    /// Gives what the LIVE and REH keys ask of the shows: (slot, new state) for each followed show that moves.
    /// REH moves the followed shows from OFF AIR to REHEARSE, LIVE moves them back. Neither touches a show that is
    /// ON AIR. A lamp that follows the console state follows every show.
    pub fn mode_moves(&self, mode: Mode, states: &ShowStates) -> Vec<(usize, &'static str)> {
        let all = self.shows.contains(&0);
        let (from, to) = if mode == Mode::Reh { ("off_air", "rehearse") } else { ("rehearse", "off_air") };
        (1..=SHOW_SLOTS).filter(|slot| (all || self.shows.contains(slot)) && states.slots[slot - 1] == from).map(|slot| (slot, to)).collect()
    }

    /// Every lamp, from what is on air and the source names. Why: the API, the tallies and TSL.
    pub fn lamps(&self, program: &[usize], preview: &[usize], names: &dyn Fn(usize) -> String) -> Vec<Lamp> {
        (0..LAMPS)
            .map(|lamp| {
                let source = self.map[lamp];
                Lamp { source, name: if source == 0 { String::new() } else { names(source) }, colour: self.colour(lamp, program, preview) }
            })
            .collect()
    }
}

/// The settings as JSON (JavaScript Object Notation) (tally.json). Why: they stay after a restart.
pub fn to_json(master: &Master) -> Value {
    json!({
        "mode": if master.mode == Mode::Reh { "reh" } else { "live" },
        "map": master.map,
        "shows": master.shows,
        "rehearse": master.rehearse,
        "shows_joined": master.shows_joined,
        "dests": master.destinations.iter().map(|destination| json!({"name": destination.name, "host": destination.host, "port": destination.port, "proto": if destination.tcp { "tcp" } else { "udp" },
            "version": if destination.version == Version::V31 { "3.1" } else { "5" }, "address": destination.address, "screen": destination.screen, "on": destination.on})).collect::<Vec<_>>(),
    })
}

/// Reads tally.json over the defaults; a bad part keeps its default. TEST is never saved on.
pub fn from_json(saved: &Value) -> Master {
    let mut master = Master::default();
    if saved["mode"] == "reh" {
        master.mode = Mode::Reh;
    }
    // a file from before the shows: no lamp follows a show, and every lamp has the saved mode
    master.rehearse = [master.mode == Mode::Reh; LAMPS];
    for (lamp, stored) in saved["rehearse"].as_array().into_iter().flatten().enumerate().take(LAMPS) {
        master.rehearse[lamp] = stored.as_bool().unwrap_or(false);
    }
    for (slot, stored) in master.shows.iter_mut().zip(saved["shows"].as_array().into_iter().flatten()) {
        *slot = stored.as_u64().filter(|show| *show <= SHOW_SLOTS as u64).unwrap_or(0) as usize;
    }
    master.shows_joined = saved["shows_joined"].as_bool().unwrap_or(false);
    for (slot, stored) in master.map.iter_mut().zip(saved["map"].as_array().into_iter().flatten()) {
        *slot = stored.as_u64().unwrap_or(0).min(SOURCES as u64) as usize;
    }
    for (index, stored) in saved["dests"].as_array().into_iter().flatten().enumerate().take(DESTINATIONS) {
        if let Some(object) = stored.as_object() {
            let mut request = object.clone();
            request.insert("dest".into(), json!(index + 1));
            let mut trial = master.clone();
            if trial.apply(&request).is_ok() {
                master = trial;
            }
        }
    }
    master
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object_of(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    /// LIVE: programme red, preset green; REH: programme amber; TEST: all lit.
    #[test]
    fn colours_by_mode() {
        let mut master = Master::default();
        assert_eq!(master.colour(0, &[1], &[2]), Colour::Red);
        assert_eq!(master.colour(1, &[1], &[2]), Colour::Green);
        assert_eq!(master.colour(2, &[1], &[2]), Colour::Off);
        master.apply(&object_of(json!({"mode": "reh"}))).unwrap();
        assert_eq!(master.colour(0, &[1], &[2]), Colour::Amber);
        master.apply(&object_of(json!({"test": true}))).unwrap();
        assert_eq!(master.colour(5, &[], &[]), Colour::Amber);
    }

    /// The map: lamp 3 ← source 20; 0 is dark.
    #[test]
    fn map_lamps() {
        let mut master = Master::default();
        master.apply(&object_of(json!({"lamp": 3, "source": 20}))).unwrap();
        master.apply(&object_of(json!({"lamp": 4, "source": 0}))).unwrap();
        let lamps = master.lamps(&[20], &[4], &|source| format!("SRC {source}"));
        assert_eq!(lamps[2], Lamp { source: 20, name: "SRC 20".into(), colour: Colour::Red });
        assert_eq!(lamps[3].colour, Colour::Off);
        assert!(master.apply(&object_of(json!({"lamp": 17, "source": 1}))).is_err());
        master.apply(&object_of(json!({"lamp": 3, "camera": 2}))).unwrap();
        assert_eq!(master.cams[2], 2);
        assert!(master.apply(&object_of(json!({"lamp": 3, "camera": 65}))).is_err());
        assert_eq!(from_json(&to_json(&master)).cams, [0; LAMPS], "the camera map is the STATEBASE's, not tally.json's");
    }

    fn states_of(console: &str, slots: &[(usize, &str)]) -> ShowStates {
        let mut states = ShowStates { console: console.into(), ..ShowStates::default() };
        for (slot, state) in slots {
            states.slots[slot - 1] = state.to_string();
        }
        states
    }

    /// A lamp follows its show: REHEARSE is amber, never red; ON AIR and OFF AIR are red. Lamp 0 follows the console.
    #[test]
    fn a_lamp_follows_its_show() {
        let mut master = Master::default();
        master.apply(&object_of(json!({"lamp": 1, "show": 1}))).unwrap();
        master.apply(&object_of(json!({"lamp": 2, "show": 2}))).unwrap();
        assert!(master.apply(&object_of(json!({"lamp": 2, "show": 25}))).is_err());
        let states = states_of("on_air", &[(1, "rehearse"), (2, "on_air")]);
        assert!(master.follow_shows(&states));
        assert!(!master.follow_shows(&states), "nothing changed the second time");
        assert_eq!(master.colour(0, &[1, 2, 3], &[]), Colour::Amber, "a lamp of a show in REHEARSE is never red");
        assert_eq!(master.colour(1, &[1, 2, 3], &[]), Colour::Red);
        assert_eq!(master.colour(2, &[1, 2, 3], &[]), Colour::Red, "the console is ON AIR");
        assert_eq!(master.mode, Mode::Live);
        // the console in REHEARSE: the mode reads reh, and a lamp of an OFF AIR show is red as LIVE
        master.follow_shows(&states_of("rehearse", &[(1, "rehearse"), (2, "off_air")]));
        assert_eq!(master.mode, Mode::Reh);
        assert_eq!((master.colour(1, &[2], &[]), master.colour(2, &[3], &[])), (Colour::Red, Colour::Amber));
        // a restart keeps the map and the rehearsal of each lamp, so that no lamp is red before the store answers
        let back = from_json(&to_json(&master));
        assert_eq!((back.shows, back.rehearse, back.mode), (master.shows, master.rehearse, master.mode));
        assert_eq!(back.colour(0, &[1], &[]), Colour::Amber);
    }

    /// With no show declared the saved mode holds; an old tally.json gives the console state to every lamp.
    #[test]
    fn no_show_keeps_the_saved_mode() {
        let mut master = from_json(&json!({"mode": "reh", "map": [1, 2]}));
        assert_eq!((master.shows, master.rehearse, master.shows_joined), ([0; LAMPS], [true; LAMPS], false));
        assert!(!master.follow_shows(&states_of("", &[])));
        assert!(!master.follow_shows(&states_of("off_air", &[])), "known, with no show declared");
        assert_eq!(master.colour(0, &[1], &[]), Colour::Amber);
        assert!(ShowStates::from_store(&HashMap::new()).is_none());
        let store: HashMap<String, Value> = [("shows/console/state".to_string(), json!("rehearse")), ("shows/3/state".to_string(), json!("rehearse"))].into();
        assert_eq!(ShowStates::from_store(&store).unwrap(), states_of("rehearse", &[(3, "rehearse")]));
    }

    /// REH moves the followed shows from OFF AIR to REHEARSE and LIVE moves them back; a show ON AIR is not touched.
    #[test]
    fn the_mode_keys_move_the_followed_shows() {
        let mut master = Master::default();
        let states = states_of("on_air", &[(1, "off_air"), (2, "on_air"), (3, "rehearse"), (4, "off_air")]);
        assert_eq!(master.mode_moves(Mode::Reh, &states), [(1, "rehearse"), (4, "rehearse")], "the console state follows every show");
        assert_eq!(master.mode_moves(Mode::Live, &states), [(3, "off_air")]);
        for lamp in 1..=LAMPS {
            master.apply(&object_of(json!({"lamp": lamp, "show": if lamp == 1 { 4 } else { 3 }}))).unwrap();
        }
        assert_eq!(master.mode_moves(Mode::Reh, &states), [(4, "rehearse")], "only the shows that a lamp follows");
    }

    /// A destination checks its host before ON, and the v3.1 address range for 16 lamps.
    #[test]
    fn destination_checks() {
        let mut master = Master::default();
        assert!(master.apply(&object_of(json!({"dest": 1, "on": true}))).is_err());
        master.apply(&object_of(json!({"dest": 1, "host": "10.0.0.7", "port": 4000, "version": "3.1", "proto": "udp", "on": true}))).unwrap();
        assert!(master.apply(&object_of(json!({"dest": 1, "address": 112}))).is_err());
        master.apply(&object_of(json!({"dest": 1, "address": 111}))).unwrap();
        assert!(master.apply(&object_of(json!({"dest": 2, "host": "bad host!"}))).is_err());
        let back = from_json(&to_json(&master));
        assert_eq!(back.destinations[0], master.destinations[0]);
        assert_eq!(back.map, master.map);
    }
}
