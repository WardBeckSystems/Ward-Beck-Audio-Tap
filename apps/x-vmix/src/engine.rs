// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The state of the VISION MIXER and what each key does to it, with no I/O.
//!
//! Why a separate file: the keys and levers are one job, apart from the HTTP (HyperText Transfer Protocol) client (flowxer.rs) and the Tap (lib.rs).
//! `Vmix::apply` changes the state and gives the FlowXer requests that make the mixer follow; lib.rs sends them. Thus
//! the tests check each key's request without a network.
//!
//! The control elements come from SPOG (Like.audio SPOG)'s vision-mixer (LikeDotAudio/APK.softapp.SPOG, ours: `SwitcherDef` inputs 24,
//! keyersPerMe 4, dsks, auxes 6, mePresets, macros, scenes, stills 2, clips 2). The requests follow the FlowXer README
//! (github.com/firesh0ot/FlowXer, its API (Application Programming Interface) table, read 2026-12-19); no FlowXer code is used.

use crate::chroma::{self, Chroma};
use crate::video_follow::{Table, TABLE_SOURCES};
use serde_json::{json, Map, Value};

/// The first block of live sources on the buses (SPOG `inputs`: 24): sources 1-24. Why: two rows of keys, SHIFT for
/// 13-24. The live sources 29-64 follow the media, so the numbers of 1-28 never moved.
pub const LIVE: usize = 24;
/// The stills and the clips (SPOG `stills` 2, `clips` 2), sources 25-28 after the live ones.
pub const MEDIA: usize = 4;
/// The inputs of the surface (XTM.WBSps.ca#270): 24 live, STILL 1-2, CLIP 1-2, then 36 more live. FlowXer itself takes
/// at most 23 live inputs and clip players together; a key for an input it does not have shows its refusal.
pub const INPUTS: usize = 64;
/// The mix effects, FlowXer's panels `me-1` … `me-4`.
pub const MIX_EFFECTS: usize = 4;
/// Every source on the buses: the inputs, then the programme of M/E 2, 3 and 4 (re-entry).
pub const SOURCES: usize = INPUTS + MIX_EFFECTS - 1;
/// The keyers of the M/E (SPOG `keyersPerMe`).
pub const KEYERS: usize = 4;
/// The downstream keyers, DSK (Downstream Keyer) (the issue: DSK 1-2).
pub const DSKS: usize = 2;
/// The auxiliary buses (SPOG `auxes`: 6; XTM.WBSps.ca#270 asks for 64 outputs). The face shows six at a time.
pub const AUXES: usize = 64;
/// The ME preset keys (the issue: 8).
pub const PRESETS: usize = 8;
/// The macro slots.
pub const MACROS: usize = 8;
/// The scenes on the scene ring.
pub const SCENES: usize = 8;
/// The FlowXer snapshot number of scene 1 (scenes are whole-switcher snapshots 21-28; the presets are 1-8).
pub const SCENE_BASE: u32 = 20;
/// The longest macro (steps). Why: a forgotten recording must not grow without end.
pub const MACRO_STEPS: usize = 500;

/// The SMPTE wipe codes on the PATTERN ring, with their names. Why: FlowXer's wipe takes one of these 23 SMPTE codes
/// and refuses any other (its `WIPE_CODES`); the face shows the name, the request sends the code. SMPTE (Society of Motion
/// Picture and Television Engineers).
pub const PATTERNS: [(u16, &str); 23] = [
    (1, "BAR L-R"), (2, "BAR T-B"), (3, "CORNER TL"), (4, "CORNER TR"), (5, "CORNER BR"), (6, "CORNER BL"),
    (21, "BARN V"), (22, "BARN H"), (23, "BOX T"), (24, "BOX R"), (25, "BOX B"), (26, "BOX L"),
    (41, "DIAG TL"), (42, "DIAG TR"), (45, "DIAG BARN"), (46, "DIAG BARN2"),
    (101, "IRIS BOX"), (102, "IRIS DMND"), (119, "CIRCLE"),
    (201, "CLOCK 12"), (202, "CLOCK 3"), (203, "CLOCK 6"), (204, "CLOCK 9"),
];

/// The transition of the M/E. Why: the MIX / WIPE / STING keys; FlowXer's own three kinds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Mix,
    Wipe,
    Sting,
}
impl Kind {
    /// The word on the face and in the API. Why: GET and the parameter use it.
    pub fn name(self) -> &'static str {
        match self {
            Kind::Mix => "mix",
            Kind::Wipe => "wipe",
            Kind::Sting => "sting",
        }
    }
    /// The word FlowXer takes (`type` of PATCH /panels/{id}/transition).
    pub fn flowxer(self) -> &'static str {
        match self {
            Kind::Mix => "mix",
            Kind::Wipe => "wipe",
            Kind::Sting => "stinger",
        }
    }
    /// Reads a word. Why: the POST body.
    pub fn parse(word: &str) -> Option<Kind> {
        match word.to_ascii_lowercase().as_str() {
            "mix" => Some(Kind::Mix),
            "wipe" => Some(Kind::Wipe),
            "sting" | "stinger" => Some(Kind::Sting),
            _ => None,
        }
    }
}

/// The box presets of FlowXer's DVE (Digital Video Effects), its `POST /keyers/{id}/preset`.
pub const BOX_PRESETS: [&str; 7] = ["corner-tl", "corner-tr", "corner-bl", "corner-br", "split", "quad", "full"];
/// The range of a box centre (a fraction of the picture; outside 0 … 1 is off screen) and of its size (1 = full).
pub const BOX_CENTRE: (f64, f64) = (-1.0, 2.0);
pub const BOX_SIZE: (f64, f64) = (0.0, 2.0);

/// The type of a keyer (FlowXer `mode`). Why: the MODE keys of each keyer.
pub const KEY_MODES: [&str; 3] = ["linear", "luma", "pip"];

/// The name a source starts with. Why: its yellow dot-matrix name until the operator names it.
fn default_name(number: usize) -> String {
    match number {
        number if number <= LIVE => format!("CAM {number}"),
        number if number <= LIVE + 2 => format!("STILL {}", number - LIVE),
        number if number <= LIVE + MEDIA => format!("CLIP {}", number - LIVE - 2),
        number if number <= INPUTS => format!("CAM {}", number - MEDIA),
        number => format!("ME {}", number - INPUTS + 1),
    }
}

/// The FlowXer input identifier a source starts with. Why: FlowXer names its live inputs `cam-<n>` and its clip players
/// `clip-<n>`; it has no still inputs (a still is a library item that a clip player holds), so STILL 1-2 are its players
/// 1-2 and CLIP 1-2 its players 3-4 (set `FLOWXER_CLIP_PLAYERS=4`). Sources 29-64 are `cam-25` … `cam-60`, and 65-67
/// are `me-2` … `me-4`.
pub fn default_identifier(number: usize) -> String {
    match number {
        number if number <= LIVE => format!("cam-{number}"),
        number if number <= LIVE + MEDIA => format!("clip-{}", number - LIVE),
        number if number <= INPUTS => format!("cam-{}", number - MEDIA),
        // re-entry: FlowXer takes a higher M/E's programme by the M/E's id
        number => format!("me-{}", number - INPUTS + 1),
    }
}

/// One source on the buses. Why: its key, its yellow name and the FlowXer input it selects.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    /// the FlowXer input id (`input_id`), "" = not mapped (the key selects nothing there)
    pub id: String,
    /// the yellow dot-matrix name
    pub name: String,
    /// the NMOS (Networked Media Open Specifications) IS-05 sender id of this source, for an auxiliary that is a plain route ("" = none)
    pub sender: String,
}

/// The M/E transition. Why: CUT, AUTO, the T-bar, RATE, MIX / WIPE / STING and the wipe pattern.
#[derive(Clone, Debug, PartialEq)]
pub struct Trans {
    pub kind: Kind,
    /// the rate, in frames (1 … 999)
    pub rate: u32,
    /// the SMPTE wipe code (PATTERNS)
    pub pattern: u16,
    pub reverse: bool,
    pub flip_flop: bool,
    /// NEXT TRANSITION: the background goes too (off = only the tied keys; FlowXer `background`)
    pub bkgd: bool,
    /// the T-bar's handle, 0 top … 1 bottom (FlowXer `lever`)
    pub lever: f64,
    /// the next T-bar move starts at the top (false: at the bottom)
    pub from_top: bool,
}

/// One keyer of the M/E (or a DSK). Why: ON / TIE, the fill ring, CLIP and GAIN.
#[derive(Clone, Debug, PartialEq)]
pub struct Keyer {
    pub on: bool,
    /// goes with the next transition
    pub tie: bool,
    /// KEY_MODES index (a DSK: linear or luma only)
    pub mode: usize,
    /// the fill (and key) source, 1-based; 0 = none
    pub fill: usize,
    /// 0 … 1
    pub clip: f64,
    /// 0 … 1
    pub gain: f64,
    /// the DSK's own rate, frames (an M/E keyer uses the transition's)
    pub rate: u32,
    /// the key is in a box, DVE (Digital Video Effects); M/E keyers only
    pub box_on: bool,
    /// the box centre, fractions of the picture
    pub box_horizontal: f64,
    pub box_vertical: f64,
    /// the box size, 1 = the full picture
    pub box_size: f64,
    /// AUTO flies the box on and off instead of fading it
    pub fly: bool,
}
impl Default for Keyer {
    fn default() -> Keyer {
        Keyer { on: false, tie: false, mode: 0, fill: 0, clip: 0.5, gain: 0.5, rate: 25, box_on: false, box_horizontal: 0.5, box_vertical: 0.5, box_size: 0.5, fly: false }
    }
}

/// One auxiliary bus. Why: a row of source keys whose pick is a plain route over NMOS IS-05.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Auxiliary {
    pub name: String,
    /// the IS-05 staged URL (Uniform Resource Locator) of the receiver it feeds ("http://…/x-nmos/connection/v1.1/single/receivers/<id>/staged"),
    /// "" = not set (the pick is kept, nothing is routed)
    pub receiver: String,
    /// the source picked, 1-based; 0 = none
    pub source: usize,
}

/// One ME preset. Why: STORE then a key keeps the look; the key alone brings it back.
#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub program_source: usize,
    pub preview_source: usize,
    pub kind: Kind,
    pub rate: u32,
    pub keys: [bool; KEYERS],
    /// the CHROMA KEYER's keyers (None: a preset stored before there was one)
    pub chroma: Option<[chroma::Keyer; KEYERS]>,
}

/// One still or clip player (sources 25-28). Why: PLAY / STOP / LOOP / CUE.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Player {
    pub playing: bool,
    pub looped: bool,
}

/// What a macro records: each POST body after record, with the time since the one before. Why: PLAY sends them again.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Macro {
    pub steps: Vec<(u64, Value)>,
}

/// Where a request goes. Why: most go to FlowXer's /api/v1; an auxiliary route goes to an IS-05 receiver.
#[derive(Clone, Debug, PartialEq)]
pub enum To {
    /// a path under FlowXer's base (`/mixer/cut`)
    Flowxer(String),
    /// a whole URL (an IS-05 receiver's staged endpoint)
    Url(String),
}

/// One request that the mixer must get. Why: `apply` gives them, lib.rs sends them, the tests read them.
#[derive(Clone, Debug, PartialEq)]
pub struct Request {
    pub method: &'static str,
    pub to: To,
    pub body: Value,
}
impl Request {
    /// A request to FlowXer. Why: the short form for `apply`.
    fn to_flowxer(method: &'static str, path: impl Into<String>, body: Value) -> Request {
        Request { method, to: To::Flowxer(path.into()), body }
    }
}

/// What one mix effect holds. Why: the face and the keys work on one M/E at a time (the delegated one); the others
/// wait here.
#[derive(Clone, Debug, PartialEq)]
pub struct Bank {
    pub program_source: usize,
    pub preview_source: usize,
    pub trans: Trans,
    pub keyers: [Keyer; KEYERS],
    pub dsks: [Keyer; DSKS],
    pub presets: [Option<Preset>; PRESETS],
    pub last_preset: usize,
}
impl Default for Bank {
    fn default() -> Bank {
        Bank {
            program_source: 1,
            preview_source: 2,
            trans: Trans { kind: Kind::Mix, rate: 25, pattern: 1, reverse: false, flip_flop: false, bkgd: true, lever: 0.0, from_top: true },
            keyers: Default::default(),
            dsks: Default::default(),
            presets: Default::default(),
            last_preset: 0,
        }
    }
}

/// The whole VISION MIXER. Why: one state for the API, the tallies and the FlowXer link.
#[derive(Clone, Debug)]
pub struct Vmix {
    /// FlowXer's panel id of the delegated M/E (`me-1`): the fields below, from the programme source to the presets,
    /// are that M/E's
    pub panel: String,
    /// the delegated M/E, 0 … 3
    pub mix_effect: usize,
    /// the four M/Es; the place of the delegated one is not used (its state is in the fields)
    pub banks: [Bank; MIX_EFFECTS],
    /// the video frame rate, for the rates sent in milliseconds (the keyers' `rate_ms`)
    pub fps: u32,
    pub sources: Vec<Source>,
    /// the programme source, 1-based (0 none)
    pub program_source: usize,
    /// the preset source, 1-based (0 none)
    pub preview_source: usize,
    pub trans: Trans,
    pub keyers: [Keyer; KEYERS],
    pub dsks: [Keyer; DSKS],
    pub auxes: [Auxiliary; AUXES],
    pub presets: [Option<Preset>; PRESETS],
    /// STORE is armed: the next preset key stores
    pub store: bool,
    /// the preset last recalled or stored, 1-based (0 none)
    pub last_preset: usize,
    /// the scene on the scene ring, 1-based
    pub scene: usize,
    pub macros: [Macro; MACROS],
    /// the macro recording, 1-based (0 none)
    pub recording: usize,
    /// the macro playing, 1-based (0 none)
    pub playing: usize,
    pub players: [Player; MEDIA],
    /// the player on the STILL / CLIP ring, 1-based
    pub player: usize,
    /// the VIDEO FOLLOW's crosspoint table (video_follow.rs)
    pub video_follow: Table,
    /// the CHROMA KEYER on the outside keyer (chroma.rs)
    pub chroma: Chroma,
}

impl Default for Vmix {
    fn default() -> Vmix {
        let sources = (1..=SOURCES)
            .map(|position| Source { id: default_identifier(position), name: default_name(position), sender: String::new() })
            .collect();
        Vmix {
            panel: "me-1".into(),
            mix_effect: 0,
            banks: Default::default(),
            fps: 50,
            sources,
            program_source: 1,
            preview_source: 2,
            trans: Trans { kind: Kind::Mix, rate: 25, pattern: 1, reverse: false, flip_flop: false, bkgd: true, lever: 0.0, from_top: true },
            keyers: Default::default(),
            dsks: Default::default(),
            auxes: std::array::from_fn(|index| Auxiliary { name: format!("AUX {}", index + 1), ..Default::default() }),
            presets: Default::default(),
            store: false,
            last_preset: 0,
            scene: 1,
            macros: Default::default(),
            recording: 0,
            playing: 0,
            players: Default::default(),
            player: 1,
            video_follow: Table::default(),
            chroma: Chroma::default(),
        }
    }
}

/// Reads a 1-based index in 1 ..= maximum. Why: every numbered key of the body.
pub(crate) fn numbered(value: &Value, what: &str, maximum: usize) -> Result<usize, String> {
    match value.as_u64().or_else(|| value.as_f64().map(|float| float as u64)) {
        Some(number) if number >= 1 && number as usize <= maximum => Ok(number as usize),
        _ => Err(format!("{what}: 1 … {maximum}")),
    }
}
/// Reads a source number, 0 (none) allowed. Why: a fill or an auxiliary may pick nothing.
fn source_number(value: &Value, what: &str) -> Result<usize, String> {
    match value.as_u64().or_else(|| value.as_f64().map(|float| float as u64)) {
        Some(number) if number as usize <= SOURCES => Ok(number as usize),
        _ => Err(format!("{what}: 0 … {SOURCES}")),
    }
}
/// Reads a switch (true / false / 1 / 0). Why: the keys send booleans; a script may send numbers.
pub(crate) fn flag(value: &Value, what: &str) -> Result<bool, String> {
    match value {
        Value::Bool(on) => Ok(*on),
        Value::Number(number) => Ok(number.as_f64().unwrap_or(0.0) != 0.0),
        _ => Err(format!("{what}: true or false")),
    }
}
/// Reads a level 0 … 1 (clamped). Why: CLIP, GAIN and the T-bar.
fn unit(value: &Value, what: &str) -> Result<f64, String> {
    value.as_f64().map(|float| float.clamp(0.0, 1.0)).ok_or_else(|| format!("{what}: 0 … 1"))
}
/// Reads a rate in frames (clamped 1 … 999). Why: RATE knobs.
fn frames(value: &Value, what: &str) -> Result<u32, String> {
    value.as_f64().map(|float| float.round().clamp(1.0, 999.0) as u32).ok_or_else(|| format!("{what}: frames 1 … 999"))
}
/// Reads a text. Why: names, ids and URLs.
fn text(value: &Value, what: &str) -> Result<String, String> {
    value.as_str().map(|words| words.trim().to_string()).ok_or_else(|| format!("{what}: text"))
}
/// The value posted under a name (a null is as if not there). Why: every section of the body.
pub(crate) fn given<'a>(posted: &'a Map<String, Value>, name: &str) -> Option<&'a Value> {
    posted.get(name).filter(|value| !value.is_null())
}
/// True when a momentary key is posted as pressed (anything that is not a switch is not a press). Why: CUT, AUTO and
/// the scene keys.
fn pressed(posted: &Map<String, Value>, name: &str) -> bool {
    given(posted, name).is_some_and(|value| flag(value, name).unwrap_or(false))
}

impl Vmix {
    /// The FlowXer input id of source `number` (None: 0, out of range or not mapped). Why: each bus request names it.
    pub fn input_id(&self, number: usize) -> Option<&str> {
        self.sources.get(number.checked_sub(1)?).map(|source| source.id.as_str()).filter(|source| !source.is_empty())
    }
    /// The source number of a FlowXer input id. Why: the readback of GET /console.
    pub fn source_of(&self, id: &str) -> usize {
        self.sources.iter().position(|source| source.id == id).map_or(0, |position| position + 1)
    }
    /// FlowXer's id of M/E keyer `keyer_number` (1-based): `me-<panel>-key-<keyer_number>`. Why: the keyer routes.
    pub fn key_id(&self, keyer_number: usize) -> String {
        format!("{}-key-{keyer_number}", self.panel)
    }
    /// FlowXer's id of DSK `number` (1-based): `dsk-<number>` on ME 1, else `me-<panel>-dsk-<number>`. Why: the DSK uses the keyer routes.
    pub fn dsk_id(&self, number: usize) -> String {
        if self.panel == "me-1" { format!("dsk-{number}") } else { format!("{}-dsk-{number}", self.panel) }
    }
    /// The identifiers of the keyers tied to the next transition. Why: FlowXer's `ties`, which take the upstream
    /// keyers only (a tied DSK is run by `tied_downstream`).
    fn ties(&self) -> Vec<String> {
        (1..=KEYERS).filter(|number| self.keyers[number - 1].tie).map(|number| self.key_id(number)).collect()
    }
    /// True when the mixer itself has something to move: the background or a tied upstream keyer. Why: with BKGD off
    /// and only a DSK tied, CUT, AUTO and the T-bar move the DSK alone.
    fn moves(&self) -> bool {
        self.trans.bkgd || !self.ties().is_empty()
    }
    /// The requests that run each tied DSK with a transition that just completed (its `on` is already turned):
    /// `frames` fades it over that many frames, None cuts it. Why: FlowXer cannot tie a DSK to a transition.
    fn tied_downstream(&self, frames: Option<u32>) -> Vec<Request> {
        (1..=DSKS)
            .filter(|number| self.dsks[number - 1].tie)
            .map(|number| {
                let identifier = self.dsk_id(number);
                match frames {
                    Some(frames) => Request::to_flowxer("POST", format!("/keyers/{identifier}/auto"), json!({"duration_ms": self.frames_as_milliseconds(frames)})),
                    None => Request::to_flowxer("PATCH", format!("/keyers/{identifier}"), json!({"enabled": self.dsks[number - 1].on})),
                }
            })
            .collect()
    }
    /// The PATCH of the transition with all its settings. Why: each transition key sends the whole set, so FlowXer
    /// and the face never disagree on one field.
    fn trans_patch(&self) -> Request {
        let transition = &self.trans;
        Request::to_flowxer(
            "PATCH",
            format!("/panels/{}/transition", self.panel),
            json!({
                "type": transition.kind.flowxer(), "rate_frames": transition.rate,
                "wipe": {"pattern": transition.pattern, "reverse": transition.reverse, "alternate": transition.flip_flop},
                // FlowXer refuses BKGD off without a tied keyer: then no transition is sent to it at all (`moves`)
                "ties": self.ties(), "background": transition.bkgd || self.ties().is_empty(),
            }),
        )
    }
    /// A rate in frames as milliseconds at the mixer's frame rate. Why: the keyers take `rate_ms` / `duration_ms`.
    fn frames_as_milliseconds(&self, frames: u32) -> u64 {
        (frames as u64 * 1000).div_ceil(self.fps.max(1) as u64)
    }

    /// The T-bar now rests at the other end. Why: FlowXer moves its lever there when a transition ends (its
    /// `tbar_end`), so the next move must start from that end.
    fn turn_the_lever(&mut self) {
        self.trans.from_top = !self.trans.from_top;
        self.trans.lever = if self.trans.from_top { 0.0 } else { 1.0 };
    }

    /// The transition finished: programme and preset swap (when the background went), tied keys toggle, ties clear
    /// when the key went on air… as a switcher does. Why: CUT, AUTO and the T-bar at its end.
    fn complete(&mut self) {
        if self.trans.bkgd {
            std::mem::swap(&mut self.program_source, &mut self.preview_source);
        }
        for keyer in self.keyers.iter_mut().chain(self.dsks.iter_mut()).filter(|keyer| keyer.tie) {
            keyer.on = !keyer.on;
        }
    }

    /// Applies one POST body and gives the requests for the mixer. Errors change nothing: the whole body is checked
    /// on a copy first.
    ///
    /// Why: the face, the parameters (IS-12, IS-07, LOGIC) and a macro all drive the mixer through this one function.
    pub fn apply(&mut self, posted: &Map<String, Value>) -> Result<Vec<Request>, String> {
        let mut next = self.clone();
        // `delegate`: the panel moves to that M/E and stays. `me`: this body alone works on that M/E.
        if let Some(value) = given(posted, "delegate") {
            next.delegate(numbered(value, "delegate", MIX_EFFECTS)? - 1);
        }
        let panel_at = next.mix_effect;
        let scoped = given(posted, "me").map(|value| numbered(value, "me", MIX_EFFECTS)).transpose()?;
        if let Some(number) = scoped {
            next.delegate(number - 1);
        }
        let requests = next.apply_inner(posted)?;
        if scoped.is_some() {
            next.delegate(panel_at);
        }
        *self = next;
        Ok(requests)
    }

    /// One POST body, section by section. Why: the order of the requests is the order of the sections, and the
    /// transition is sent after every setting that changes it and before it is run.
    fn apply_inner(&mut self, posted: &Map<String, Value>) -> Result<Vec<Request>, String> {
        let mut requests = Vec::new();
        self.apply_buses(posted, &mut requests)?;
        let mut transition_changed = self.apply_transition_settings(posted)?;
        transition_changed |= self.apply_keyer(posted, &mut requests)?;
        transition_changed |= self.apply_downstream_keyer(posted, &mut requests)?;
        if transition_changed {
            requests.push(self.trans_patch());
        }
        // CUT / AUTO / T-bar after the settings, so that one body may set and run
        self.apply_cut(posted, &mut requests);
        self.apply_auto(posted, &mut requests);
        self.apply_lever(posted, &mut requests)?;
        self.apply_auxiliary(posted, &mut requests)?;
        self.apply_preset(posted, &mut requests)?;
        self.apply_scene(posted, &mut requests)?;
        self.apply_player(posted, &mut requests)?;
        self.apply_settings(posted)?;
        if let Some(value) = given(posted, "video_follow") {
            self.video_follow.apply(value.as_object().ok_or("video_follow: an object")?)?;
        }
        if let Some(value) = given(posted, "chroma") {
            self.chroma.apply(value.as_object().ok_or("chroma: an object")?)?;
        }
        Ok(requests)
    }

    /// `pgm` and `pvw`. Why: the programme and preset buses.
    fn apply_buses(&mut self, posted: &Map<String, Value>, requests: &mut Vec<Request>) -> Result<(), String> {
        if let Some(value) = given(posted, "pgm") {
            let number = numbered(value, "pgm", SOURCES)?;
            self.may_take(number)?;
            self.program_source = number;
            if let Some(id) = self.input_id(number) {
                requests.push(Request::to_flowxer("POST", "/mixer/take", json!({"input_id": id, "panel_id": self.panel, "transition": "cut"})));
            }
        }
        if let Some(value) = given(posted, "pvw") {
            let number = numbered(value, "pvw", SOURCES)?;
            self.may_take(number)?;
            self.preview_source = number;
            if let Some(id) = self.input_id(number) {
                requests.push(Request::to_flowxer("POST", "/mixer/preview", json!({"input_id": id, "panel_id": self.panel})));
            }
        }
        Ok(())
    }

    /// MIX / WIPE / STING, RATE, the wipe pattern, REVERSE, FLIP-FLOP and BKGD. Gives true when the transition is to
    /// be sent. Why: the settings of the M/E transition (a `rate` beside `dsk` is the DSK's).
    fn apply_transition_settings(&mut self, posted: &Map<String, Value>) -> Result<bool, String> {
        let mut transition_changed = false;
        if let Some(value) = given(posted, "trans") {
            self.trans.kind = Kind::parse(value.as_str().unwrap_or("")).ok_or("trans: mix, wipe or sting")?;
            transition_changed = true;
        }
        if let Some(value) = given(posted, "rate").filter(|_| given(posted, "dsk").is_none()) {
            self.trans.rate = frames(value, "rate")?;
            transition_changed = true;
        }
        if let Some(value) = given(posted, "pattern") {
            let code = value.as_u64().ok_or("pattern: a SMPTE wipe code")? as u16;
            if !PATTERNS.iter().any(|(pattern, _)| *pattern == code) {
                return Err(format!("pattern: one of {:?}", PATTERNS.iter().map(|pattern| pattern.0).collect::<Vec<_>>()));
            }
            self.trans.pattern = code;
            transition_changed = true;
        }
        if let Some(value) = given(posted, "reverse") {
            self.trans.reverse = flag(value, "reverse")?;
            transition_changed = true;
        }
        if let Some(value) = given(posted, "flip_flop") {
            self.trans.flip_flop = flag(value, "flip_flop")?;
            transition_changed = true;
        }
        if let Some(value) = given(posted, "bkgd") {
            self.trans.bkgd = flag(value, "bkgd")?;
            transition_changed = true;
        }
        Ok(transition_changed)
    }

    /// `key` with ON, TIE, MODE, CLIP, GAIN, the fill and AUTO. Gives true when the transition's ties are to be sent.
    /// Why: one keyer of the M/E.
    fn apply_keyer(&mut self, posted: &Map<String, Value>, requests: &mut Vec<Request>) -> Result<bool, String> {
        let Some(value) = given(posted, "key") else { return Ok(false) };
        let keyer_number = numbered(value, "key", KEYERS)?;
        let id = self.key_id(keyer_number);
        if let Some(value) = given(posted, "fill") {
            self.may_take(source_number(value, "fill")?)?;
        }
        let mut patch = Map::new();
        let mut ties_changed = false;
        let key = &mut self.keyers[keyer_number - 1];
        if let Some(value) = given(posted, "on") {
            key.on = flag(value, "on")?;
            patch.insert("enabled".into(), json!(key.on));
        }
        if let Some(value) = given(posted, "tie") {
            key.tie = flag(value, "tie")?;
            ties_changed = true;
        }
        if let Some(value) = given(posted, "mode") {
            let mode = value.as_str().and_then(|text| KEY_MODES.iter().position(|word| word.eq_ignore_ascii_case(text))).ok_or("mode: linear, luma or pip")?;
            key.mode = mode;
            patch.insert("mode".into(), json!(KEY_MODES[mode]));
        }
        if let Some(value) = given(posted, "clip") {
            key.clip = unit(value, "clip")?;
            patch.insert("clip".into(), json!(key.clip));
        }
        if let Some(value) = given(posted, "gain") {
            key.gain = unit(value, "gain")?;
            patch.insert("gain".into(), json!(key.gain));
        }
        if let Some(value) = given(posted, "fill") {
            key.fill = source_number(value, "fill")?;
            let fill = key.fill;
            patch.insert("source_id".into(), self.input_id(fill).map_or(Value::Null, |input| json!(input)));
        }
        self.apply_box(keyer_number, posted, &mut patch)?;
        if !patch.is_empty() {
            requests.push(Request::to_flowxer("PATCH", format!("/keyers/{id}"), Value::Object(patch)));
        }
        if let Some(value) = given(posted, "box_preset") {
            let name = value.as_str().filter(|name| BOX_PRESETS.contains(name)).ok_or_else(|| format!("box_preset: one of {}", BOX_PRESETS.join(", ")))?;
            self.keyers[keyer_number - 1].box_on = true;
            requests.push(Request::to_flowxer("POST", format!("/keyers/{id}/preset"), json!({"name": name})));
        }
        if pressed(posted, "auto") {
            let key = &mut self.keyers[keyer_number - 1];
            key.on = !key.on;
            let milliseconds = self.frames_as_milliseconds(self.trans.rate);
            requests.push(Request::to_flowxer("POST", format!("/keyers/{id}/auto"), json!({"duration_ms": milliseconds})));
        }
        Ok(ties_changed)
    }

    /// `box` {"on", "x", "y", "size"} and `fly` of the keyer `keyer_number`: the parts given go into the PATCH's `dme`.
    /// Why: the DVE box of a keyer.
    fn apply_box(&mut self, keyer_number: usize, posted: &Map<String, Value>, patch: &mut Map<String, Value>) -> Result<(), String> {
        let key = &mut self.keyers[keyer_number - 1];
        if let Some(value) = given(posted, "fly") {
            key.fly = flag(value, "fly")?;
            patch.insert("fly".into(), json!(key.fly));
        }
        let Some(value) = given(posted, "box") else { return Ok(()) };
        let fields = value.as_object().ok_or("box: an object")?;
        let mut geometry = Map::new();
        if let Some(value) = given(fields, "on") {
            key.box_on = flag(value, "box.on")?;
            geometry.insert("enabled".into(), json!(key.box_on));
        }
        for (name, field, (lowest, highest)) in [("x", &mut key.box_horizontal, BOX_CENTRE), ("y", &mut key.box_vertical, BOX_CENTRE), ("size", &mut key.box_size, BOX_SIZE)] {
            if let Some(value) = given(fields, name) {
                *field = value.as_f64().ok_or_else(|| format!("box.{name}: {lowest} … {highest}"))?.clamp(lowest, highest);
                geometry.insert(name.into(), json!(*field));
            }
        }
        if !geometry.is_empty() {
            patch.insert("dme".into(), Value::Object(geometry));
        }
        Ok(())
    }

    /// `dsk` with TIE, RATE, MODE, the fill, CUT and AUTO. Gives true when the transition is to be sent again.
    /// Why: one downstream keyer.
    fn apply_downstream_keyer(&mut self, posted: &Map<String, Value>, requests: &mut Vec<Request>) -> Result<bool, String> {
        let Some(value) = given(posted, "dsk") else { return Ok(false) };
        let number = numbered(value, "dsk", DSKS)?;
        let id = self.dsk_id(number);
        let mut patch = Map::new();
        let mut ties_changed = false;
        if let Some(value) = given(posted, "tie") {
            self.dsks[number - 1].tie = flag(value, "tie")?;
            ties_changed = true;
        }
        if let Some(value) = given(posted, "rate") {
            // a DSK's rate is its own (the transition's rate is not changed by it)
            let rate = frames(value, "rate")?;
            self.dsks[number - 1].rate = rate;
            patch.insert("rate_ms".into(), json!(self.frames_as_milliseconds(rate)));
        }
        if let Some(value) = given(posted, "mode") {
            let mode = value.as_str().and_then(|input| KEY_MODES[..2].iter().position(|word| word.eq_ignore_ascii_case(input))).ok_or("mode: linear or luma")?;
            self.dsks[number - 1].mode = mode;
            patch.insert("mode".into(), json!(KEY_MODES[mode]));
        }
        if let Some(value) = given(posted, "fill") {
            let fill = source_number(value, "fill")?;
            self.may_take(fill)?;
            self.dsks[number - 1].fill = fill;
            patch.insert("source_id".into(), self.input_id(fill).map_or(Value::Null, |input| json!(input)));
        }
        if pressed(posted, "cut") {
            let dsk = &mut self.dsks[number - 1];
            dsk.on = !dsk.on;
            patch.insert("enabled".into(), json!(dsk.on));
        }
        if !patch.is_empty() {
            requests.push(Request::to_flowxer("PATCH", format!("/keyers/{id}"), Value::Object(patch)));
        }
        if pressed(posted, "auto") {
            let dsk = &mut self.dsks[number - 1];
            dsk.on = !dsk.on;
            let rate = dsk.rate;
            requests.push(Request::to_flowxer("POST", format!("/keyers/{id}/auto"), json!({"duration_ms": self.frames_as_milliseconds(rate)})));
        }
        Ok(ties_changed)
    }

    /// The M/E's CUT (a `cut` beside `dsk` is the DSK's). Why: the CUT key.
    fn apply_cut(&mut self, posted: &Map<String, Value>, requests: &mut Vec<Request>) {
        if !pressed(posted, "cut") || given(posted, "dsk").is_some() {
            return;
        }
        if self.moves() {
            requests.push(Request::to_flowxer("POST", "/mixer/cut", json!({"panel_id": self.panel})));
        }
        self.complete();
        requests.extend(self.tied_downstream(None));
        // a cut that ends a transition held part way turns the lever too
        if self.trans.lever > 0.0 && self.trans.lever < 1.0 {
            self.turn_the_lever();
        }
    }

    /// The M/E's AUTO (an `auto` beside `dsk` or `key` is that keyer's). Why: the AUTO key.
    fn apply_auto(&mut self, posted: &Map<String, Value>, requests: &mut Vec<Request>) {
        if !pressed(posted, "auto") || given(posted, "dsk").is_some() || given(posted, "key").is_some() {
            return;
        }
        if self.moves() {
            requests.push(Request::to_flowxer("POST", "/mixer/auto", json!({"panel_id": self.panel, "frames": self.trans.rate})));
        }
        self.complete();
        requests.extend(self.tied_downstream(Some(self.trans.rate)));
        self.turn_the_lever();
    }

    /// `lever`. Why: the T-bar.
    fn apply_lever(&mut self, posted: &Map<String, Value>, requests: &mut Vec<Request>) -> Result<(), String> {
        let Some(value) = given(posted, "lever") else { return Ok(()) };
        let lever = unit(value, "lever")?;
        self.trans.lever = lever;
        // `from`: the end the move began at; without it FlowXer waits for a hardware lever to come back to that end
        let from = if self.trans.from_top { "top" } else { "bottom" };
        if self.moves() {
            requests.push(Request::to_flowxer("POST", "/mixer/position", json!({"panel_id": self.panel, "lever": lever, "from": from})));
        }
        let done = if self.trans.from_top { lever >= 1.0 } else { lever <= 0.0 };
        if done {
            self.complete();
            requests.extend(self.tied_downstream(None));
            self.trans.from_top = !self.trans.from_top;
        }
        Ok(())
    }

    /// `aux` with its name, receiver and source. Why: the auxiliary buses.
    fn apply_auxiliary(&mut self, posted: &Map<String, Value>, requests: &mut Vec<Request>) -> Result<(), String> {
        let Some(value) = given(posted, "aux") else { return Ok(()) };
        let auxiliary_number = numbered(value, "aux", AUXES)?;
        if let Some(value) = given(posted, "name") {
            self.auxes[auxiliary_number - 1].name = text(value, "name")?;
        }
        if let Some(value) = given(posted, "receiver") {
            let address = text(value, "receiver")?;
            if !address.is_empty() && !address.starts_with("http://") {
                return Err("receiver: an http:// IS-05 staged URL".into());
            }
            self.auxes[auxiliary_number - 1].receiver = address;
        }
        if let Some(value) = given(posted, "source") {
            let number = source_number(value, "source")?;
            self.auxes[auxiliary_number - 1].source = number;
            let sender = self.sources.get(number.wrapping_sub(1)).map(|source| source.sender.clone()).unwrap_or_default();
            let receiver = self.auxes[auxiliary_number - 1].receiver.clone();
            if !receiver.is_empty() {
                // IS-05: a plain route (null sender = disconnect)
                let sender_identifier = if number == 0 || sender.is_empty() { Value::Null } else { json!(sender) };
                requests.push(Request {
                    method: "PATCH",
                    to: To::Url(receiver),
                    body: json!({"sender_id": sender_identifier, "master_enable": !sender_identifier.is_null(), "activation": {"mode": "activate_immediate"}}),
                });
            }
        }
        Ok(())
    }

    /// `store` and `preset`. Why: the ME presets.
    fn apply_preset(&mut self, posted: &Map<String, Value>, requests: &mut Vec<Request>) -> Result<(), String> {
        if let Some(value) = given(posted, "store") {
            self.store = flag(value, "store")?;
        }
        let Some(value) = given(posted, "preset") else { return Ok(()) };
        let preset_number = numbered(value, "preset", PRESETS)?;
        self.last_preset = preset_number;
        if std::mem::take(&mut self.store) {
            self.presets[preset_number - 1] = Some(Preset { program_source: self.program_source, preview_source: self.preview_source, kind: self.trans.kind, rate: self.trans.rate, keys: std::array::from_fn(|index| self.keyers[index].on), chroma: Some(self.chroma.keyers.clone()) });
            requests.push(Request::to_flowxer("POST", "/snapshots", json!({"panel_id": self.panel, "number": self.snapshot_of_preset(preset_number), "name": format!("ME PRESET {preset_number}"), "options": {"program": true, "audio": false}})));
        } else {
            if let Some(preset) = self.presets[preset_number - 1].clone() {
                self.program_source = preset.program_source;
                self.preview_source = preset.preview_source;
                self.trans.kind = preset.kind;
                self.trans.rate = preset.rate;
                for (keyer, on) in self.keyers.iter_mut().zip(preset.keys) {
                    keyer.on = on;
                }
                if let Some(stored) = &preset.chroma {
                    self.chroma.recall(stored);
                }
            }
            requests.push(Request::to_flowxer("POST", format!("/snapshots/{}/recall", self.snapshot_of_preset(preset_number)), json!({"program": true, "audio": false})));
        }
        Ok(())
    }

    /// `scene`, `scene_store` and `scene_recall`. Why: the scenes are snapshots of the whole switcher.
    fn apply_scene(&mut self, posted: &Map<String, Value>, requests: &mut Vec<Request>) -> Result<(), String> {
        if let Some(value) = given(posted, "scene") {
            self.scene = numbered(value, "scene", SCENES)?;
        }
        let snapshot_number = SCENE_BASE + self.scene as u32;
        if pressed(posted, "scene_store") {
            requests.push(Request::to_flowxer("POST", "/snapshots", json!({"panel_id": "all", "number": snapshot_number, "name": format!("SCENE {}", self.scene), "options": {"program": true, "audio": false}})));
        }
        if pressed(posted, "scene_recall") {
            requests.push(Request::to_flowxer("POST", format!("/snapshots/{snapshot_number}/recall"), json!({"program": true, "audio": false})));
        }
        Ok(())
    }

    /// `player` with `loop` and `do`. Why: the stills and the clips.
    fn apply_player(&mut self, posted: &Map<String, Value>, requests: &mut Vec<Request>) -> Result<(), String> {
        let Some(value) = given(posted, "player") else { return Ok(()) };
        let player_number = numbered(value, "player", MEDIA)?;
        self.player = player_number;
        let id = self.sources[LIVE + player_number - 1].id.clone();
        if let Some(value) = given(posted, "loop") {
            let looped = flag(value, "loop")?;
            self.players[player_number - 1].looped = looped;
            requests.push(Request::to_flowxer("PATCH", format!("/inputs/{id}"), json!({"loop": looped})));
        }
        if let Some(value) = given(posted, "do") {
            let action = value.as_str().unwrap_or("");
            let body = match action {
                "play" => { self.players[player_number - 1].playing = true; json!({}) }
                "stop" | "pause" => { self.players[player_number - 1].playing = false; json!({}) }
                "cue" => { self.players[player_number - 1].playing = false; json!({"frame": 0}) }
                _ => return Err("do: play, pause, stop or cue".into()),
            };
            requests.push(Request::to_flowxer("POST", format!("/players/{id}/{action}"), body));
        }
        Ok(())
    }

    /// The settings: a source's name, ids (a `source` beside `aux` is that bus's pick), the panel and the frame rate.
    /// Why: they send nothing to the mixer.
    fn apply_settings(&mut self, posted: &Map<String, Value>) -> Result<(), String> {
        if let Some(value) = given(posted, "source").filter(|_| given(posted, "aux").is_none()) {
            let number = numbered(value, "source", SOURCES)?;
            let source = &mut self.sources[number - 1];
            if let Some(value) = given(posted, "name") {
                source.name = text(value, "name")?.to_uppercase();
            }
            if let Some(value) = given(posted, "id") {
                source.id = text(value, "id")?;
            }
            if let Some(value) = given(posted, "sender") {
                source.sender = text(value, "sender")?;
            }
        }
        if let Some(value) = given(posted, "panel") {
            let panel = text(value, "panel")?;
            let number = panel.strip_prefix("me-").and_then(|number| number.parse::<usize>().ok()).filter(|number| (1..=MIX_EFFECTS).contains(number)).ok_or("panel: me-1 … me-4")?;
            self.delegate(number - 1);
        }
        if let Some(value) = given(posted, "fps") {
            self.fps = value.as_u64().filter(|rate| (1..=120).contains(rate)).ok_or("fps: 1 … 120")? as u32;
        }
        Ok(())
    }

    /// Gives the state of mix effect `index` (0 … 3).
    pub fn bank(&self, index: usize) -> Bank {
        if index != self.mix_effect {
            return self.banks[index.min(MIX_EFFECTS - 1)].clone();
        }
        Bank { program_source: self.program_source, preview_source: self.preview_source, trans: self.trans.clone(), keyers: self.keyers.clone(), dsks: self.dsks.clone(), presets: self.presets.clone(), last_preset: self.last_preset }
    }

    /// Moves the panel to mix effect `index` (0 … 3): the one left is put away, the other is taken out.
    pub fn delegate(&mut self, index: usize) {
        let index = index.min(MIX_EFFECTS - 1);
        if index == self.mix_effect {
            return;
        }
        self.banks[self.mix_effect] = self.bank(self.mix_effect);
        let taken = self.banks[index].clone();
        (self.program_source, self.preview_source, self.trans, self.keyers, self.dsks, self.presets, self.last_preset) =
            (taken.program_source, taken.preview_source, taken.trans, taken.keyers, taken.dsks, taken.presets, taken.last_preset);
        self.mix_effect = index;
        self.panel = format!("me-{}", index + 1);
    }

    /// The FlowXer snapshot number of ME preset `number` on the delegated M/E: 1-8 on M/E 1, then 31-38, 41-48, 51-58.
    /// Why: FlowXer numbers its snapshots once for the whole switcher; 21-28 are the scenes.
    fn snapshot_of_preset(&self, number: usize) -> usize {
        if self.mix_effect == 0 { number } else { 20 + 10 * self.mix_effect + number }
    }

    /// Refuses the programme of an M/E that is not higher than the delegated one. Why: FlowXer renders M/E 4 first, so
    /// only a higher M/E can be taken again, and no loop can be made.
    fn may_take(&self, source: usize) -> Result<(), String> {
        if source > INPUTS && source - INPUTS <= self.mix_effect {
            return Err(format!("M/E {} takes only the programme of a higher M/E", self.mix_effect + 1));
        }
        Ok(())
    }

    /// Walks the picture of mix effect `index`: `add` gets each source in it with how much of it shows (0 … 1); a
    /// re-entry source is walked into. `followed(index, downstream, keyer)` says which keys count.
    fn walk(&self, index: usize, weight: f64, followed: &dyn Fn(usize, bool, usize) -> bool, add: &mut dyn FnMut(usize, f64)) {
        let bank = self.bank(index);
        let lever = bank.trans.lever;
        let progress = if lever <= 0.0 || lever >= 1.0 { 0.0 } else if bank.trans.from_top { lever } else { 1.0 - lever };
        let mut layers = Vec::new();
        if bank.trans.bkgd {
            layers.push((bank.program_source, 1.0 - progress));
            layers.push((bank.preview_source, progress));
        } else {
            layers.push((bank.program_source, 1.0));
        }
        let keyers = bank.keyers.iter().enumerate().map(|(position, keyer)| (false, position, keyer));
        let downstream_keyers = bank.dsks.iter().enumerate().map(|(position, keyer)| (true, position, keyer));
        for (downstream, position, keyer) in keyers.chain(downstream_keyers) {
            if followed(index, downstream, position) {
                let share = match (keyer.on, keyer.tie) {
                    (true, false) => 1.0,
                    (true, true) => 1.0 - progress,
                    (false, true) => progress,
                    (false, false) => 0.0,
                };
                layers.push((keyer.fill, share));
            }
        }
        for (source, share) in layers {
            if source == 0 || source > SOURCES || share <= 0.0 {
                continue;
            }
            add(source, weight * share);
            // only a higher M/E is walked into, so the walk ends
            if source > INPUTS && source - INPUTS > index {
                self.walk(source - INPUTS, weight * share, followed, add);
            }
        }
    }

    /// The sources on programme now (M/E 1, through every M/E it shows): the programme bus, the fills of the keys on
    /// air, and both buses while the T-bar is part way. Why: the tallies (red) and the TALLY bucket.
    pub fn program(&self) -> Vec<usize> {
        let mut on_air = Vec::new();
        self.walk(0, 1.0, &|_, _, _| true, &mut |source, _| on_air.push(source));
        on_air.sort_unstable();
        on_air.dedup();
        on_air
    }
    /// The sources on preset now: the delegated M/E's PST bus and the fills of keys tied to go on, through any M/E
    /// they show. Why: the tallies (green).
    pub fn preview(&self) -> Vec<usize> {
        let mut ready = vec![self.preview_source];
        for keyer in self.keyers.iter().chain(self.dsks.iter()).filter(|keyer| keyer.tie && !keyer.on) {
            ready.push(keyer.fill);
        }
        for source in ready.clone() {
            if source > INPUTS && source - INPUTS > self.mix_effect {
                self.walk(source - INPUTS, 1.0, &|_, _, _| true, &mut |inner, _| ready.push(inner));
            }
        }
        let on_program = self.program();
        ready.retain(|number| *number >= 1 && *number <= SOURCES && !on_program.contains(number));
        ready.sort_unstable();
        ready.dedup();
        ready
    }

    /// How much of each input is in the programme picture, 0 … 1, source n at n - 1: the mix effects and keys that the
    /// VIDEO FOLLOW follows, re-entry walked through, and the T-bar's position while it is part way. Why:
    /// video_follow.rs takes these.
    pub fn shares(&self) -> Vec<f64> {
        let mut shares = vec![0.0f64; TABLE_SOURCES];
        let table = &self.video_follow;
        let followed = |index: usize, downstream: bool, position: usize| if downstream { table.downstream_keyers[index][position] } else { table.keyers[index][position] };
        for index in (0..MIX_EFFECTS).filter(|&index| table.mix_effects[index]) {
            self.walk(index, 1.0, &followed, &mut |source, share| {
                if let Some(entry) = shares.get_mut(source - 1) {
                    *entry = entry.max(share);
                }
            });
        }
        shares
    }

    /// Takes what FlowXer says it does (GET /console): programme, preset, the T-bar, keyers on air. A field that is
    /// not there changes nothing. Gives true when something changed.
    ///
    /// Why: someone may drive FlowXer from its own GUI (Graphical User Interface); the keys must show what is on air. The README names the
    /// console's parts (`panels[].transition`, `tbar`, `on_air`) but not every field, so this reads the likely names
    /// and ignores the rest (to be confirmed against the OpenAPI at /docs on a test host).
    pub fn readback(&mut self, console: &Value) -> bool {
        let before: [Bank; MIX_EFFECTS] = std::array::from_fn(|index| self.bank(index));
        let panel_at = self.mix_effect;
        for index in 0..MIX_EFFECTS {
            self.delegate(index);
            self.readback_delegated(console);
        }
        self.delegate(panel_at);
        before != std::array::from_fn(|index| self.bank(index))
    }

    /// Takes what the console says of the delegated M/E.
    fn readback_delegated(&mut self, console: &Value) {
        let panel = console["panels"].as_array().and_then(|panels| panels.iter().find(|one| one["id"].as_str() == Some(&self.panel))).cloned().unwrap_or(Value::Null);
        let pick = |object: &Value, names: &[&str]| names.iter().find_map(|name| object[*name].as_str().map(str::to_string).or_else(|| object[*name]["input_id"].as_str().map(str::to_string)));
        if let Some(identifier) = pick(&panel, &["program_input_id", "program", "pgm"]) {
            let number = self.source_of(&identifier);
            if number > 0 {
                self.program_source = number;
            }
        }
        if let Some(identifier) = pick(&panel, &["preview_input_id", "preview", "pvw"]) {
            let number = self.source_of(&identifier);
            if number > 0 {
                self.preview_source = number;
            }
        }
        let tbar = if panel["tbar"].is_object() { &panel["tbar"] } else { &console["tbar"][&self.panel] };
        if let Some(lever) = tbar["lever"].as_f64() {
            self.trans.lever = lever.clamp(0.0, 1.0);
        }
        if let Some(end) = tbar["end"].as_str() {
            // the end it rests at: the next move starts from there
            self.trans.from_top = end == "top";
        }
        for keyer in console["keyers"].as_array().into_iter().flatten() {
            let Some(identifier) = keyer["id"].as_str() else { continue };
            if let Some(position) = (1..=KEYERS).find(|position| self.key_id(*position) == identifier) {
                let kept = &mut self.keyers[position - 1];
                kept.on = keyer["enabled"].as_bool().unwrap_or(kept.on);
                let geometry = &keyer["dme"];
                kept.box_on = geometry["enabled"].as_bool().unwrap_or(kept.box_on);
                kept.box_horizontal = geometry["x"].as_f64().unwrap_or(kept.box_horizontal);
                kept.box_vertical = geometry["y"].as_f64().unwrap_or(kept.box_vertical);
                kept.box_size = geometry["size"].as_f64().unwrap_or(kept.box_size);
            }
            if let Some(position) = (1..=DSKS).find(|position| self.dsk_id(*position) == identifier) {
                self.dsks[position - 1].on = keyer["enabled"].as_bool().unwrap_or(self.dsks[position - 1].on);
            }
        }
    }
}

#[cfg(test)]
#[path = "mix_effect_tests.rs"]
mod mix_effect_tests;

#[cfg(test)]
mod tests {
    use super::*;

    fn body(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }
    fn flowxer_request(method: &'static str, path: &str, body: Value) -> Request {
        Request { method, to: To::Flowxer(path.into()), body }
    }

    /// Programme takes a cut on FlowXer, PST selects the preview: the README's /mixer/take and /mixer/preview.
    #[test]
    fn buses_select() {
        let mut mixer = Vmix::default();
        assert_eq!(mixer.apply(&body(json!({"pgm": 3}))).unwrap(), [flowxer_request("POST", "/mixer/take", json!({"input_id": "cam-3", "panel_id": "me-1", "transition": "cut"}))]);
        assert_eq!(mixer.apply(&body(json!({"pvw": 26}))).unwrap(), [flowxer_request("POST", "/mixer/preview", json!({"input_id": "clip-2", "panel_id": "me-1"}))]);
        assert_eq!((mixer.program_source, mixer.preview_source), (3, 26));
        assert!(mixer.apply(&body(json!({"pgm": 68}))).is_err());
        assert_eq!(mixer.program_source, 3, "an error changes nothing");
    }

    /// CUT and AUTO swap programme and PST; AUTO sends the rate in frames.
    #[test]
    fn cut_and_auto_swap() {
        let mut mixer = Vmix::default();
        assert_eq!(mixer.apply(&body(json!({"cut": true}))).unwrap(), [flowxer_request("POST", "/mixer/cut", json!({"panel_id": "me-1"}))]);
        assert_eq!((mixer.program_source, mixer.preview_source), (2, 1));
        mixer.apply(&body(json!({"rate": 30}))).unwrap();
        let requests = mixer.apply(&body(json!({"auto": true}))).unwrap();
        assert_eq!(requests, [flowxer_request("POST", "/mixer/auto", json!({"panel_id": "me-1", "frames": 30}))]);
        assert_eq!((mixer.program_source, mixer.preview_source), (1, 2));
    }

    /// The transition keys PATCH the whole transition: type, rate, wipe, ties and background.
    #[test]
    fn transition_patch_is_whole() {
        let mut mixer = Vmix::default();
        let requests = mixer.apply(&body(json!({"trans": "wipe", "pattern": 23, "reverse": true}))).unwrap();
        assert_eq!(requests, [flowxer_request("PATCH", "/panels/me-1/transition", json!({
            "type": "wipe", "rate_frames": 25, "wipe": {"pattern": 23, "reverse": true, "alternate": false},
            "ties": [], "background": true}))]);
        let requests = mixer.apply(&body(json!({"key": 2, "tie": true}))).unwrap();
        assert_eq!(requests[0].body["ties"], json!(["me-1-key-2"]));
        let requests = mixer.apply(&body(json!({"trans": "sting"}))).unwrap();
        assert_eq!(requests[0].body["type"], "stinger");
        assert!(mixer.apply(&body(json!({"pattern": 9}))).is_err(), "9 is not a SMPTE code on the ring");
    }

    /// The T-bar sends the handle (`lever`); at its far end the buses swap and the next move starts there.
    #[test]
    fn tbar_completes_at_the_end() {
        let mut mixer = Vmix::default();
        assert_eq!(mixer.apply(&body(json!({"lever": 0.5}))).unwrap(), [flowxer_request("POST", "/mixer/position", json!({"panel_id": "me-1", "lever": 0.5, "from": "top"}))]);
        assert_eq!(mixer.program(), vec![1, 2], "both on air part way");
        mixer.apply(&body(json!({"lever": 1.0}))).unwrap();
        assert_eq!((mixer.program_source, mixer.preview_source, mixer.trans.from_top), (2, 1, false));
        let requests = mixer.apply(&body(json!({"lever": 0.0}))).unwrap();
        assert_eq!(requests[0].body["from"], "bottom");
        assert_eq!((mixer.program_source, mixer.preview_source, mixer.trans.from_top), (1, 2, true));
        // AUTO turns the lever as FlowXer does
        mixer.apply(&body(json!({"auto": true}))).unwrap();
        assert_eq!((mixer.trans.from_top, mixer.trans.lever), (false, 1.0));
    }

    /// FlowXer ties upstream keyers only: a tied DSK stays out of `ties` and is run beside the transition.
    #[test]
    fn tied_downstream_keyer_runs_with_the_transition() {
        let mut mixer = Vmix::default();
        let requests = mixer.apply(&body(json!({"dsk": 1, "tie": true}))).unwrap();
        assert_eq!(requests[0].body["ties"], json!([]));
        let requests = mixer.apply(&body(json!({"cut": true}))).unwrap();
        assert_eq!(requests, [flowxer_request("POST", "/mixer/cut", json!({"panel_id": "me-1"})), flowxer_request("PATCH", "/keyers/dsk-1", json!({"enabled": true}))]);
        let requests = mixer.apply(&body(json!({"auto": true}))).unwrap();
        assert_eq!(requests[1], flowxer_request("POST", "/keyers/dsk-1/auto", json!({"duration_ms": 500})));
        assert!(!mixer.dsks[0].on);
        mixer.apply(&body(json!({"bkgd": false}))).unwrap();
        let requests = mixer.apply(&body(json!({"cut": true}))).unwrap();
        assert_eq!(requests, [flowxer_request("PATCH", "/keyers/dsk-1", json!({"enabled": true}))], "no background and no tied keyer: the DSK only");
    }

    /// A keyer PATCHes only what changed; its fill is the FlowXer input id; CLIP / GAIN clamp to 0 … 1.
    #[test]
    fn keyer_patch() {
        let mut mixer = Vmix::default();
        let requests = mixer.apply(&body(json!({"key": 1, "on": true, "fill": 20, "clip": 1.4}))).unwrap();
        assert_eq!(requests, [flowxer_request("PATCH", "/keyers/me-1-key-1", json!({"enabled": true, "clip": 1.0, "source_id": "cam-20"}))]);
        assert_eq!(mixer.program(), vec![1, 20]);
        let requests = mixer.apply(&body(json!({"key": 4, "mode": "luma", "gain": 0.25}))).unwrap();
        assert_eq!(requests, [flowxer_request("PATCH", "/keyers/me-1-key-4", json!({"mode": "luma", "gain": 0.25}))]);
    }

    /// DSK CUT toggles it, AUTO runs it at its own rate in milliseconds; DSK 1 on ME 1 is `dsk-1`.
    #[test]
    fn dsk_cut_auto() {
        let mut mixer = Vmix::default();
        assert_eq!(mixer.apply(&body(json!({"dsk": 1, "cut": true}))).unwrap(), [flowxer_request("PATCH", "/keyers/dsk-1", json!({"enabled": true}))]);
        assert!(mixer.dsks[0].on);
        mixer.apply(&body(json!({"dsk": 2, "rate": 50}))).unwrap();
        let requests = mixer.apply(&body(json!({"dsk": 2, "auto": true}))).unwrap();
        assert_eq!(requests, [flowxer_request("POST", "/keyers/dsk-2/auto", json!({"duration_ms": 1000}))]);
        assert_eq!((mixer.program_source, mixer.preview_source), (1, 2), "a DSK never moves the buses");
    }

    /// An auxiliary pick is an IS-05 PATCH to its receiver when both ends are known; else it is kept only.
    #[test]
    fn auxiliary_routes_over_is05() {
        let mut mixer = Vmix::default();
        assert!(mixer.apply(&body(json!({"aux": 1, "source": 4}))).unwrap().is_empty());
        let receiver_url = "http://10.0.0.9:3252/x-nmos/connection/v1.1/single/receivers/abc/staged";
        mixer.apply(&body(json!({"aux": 1, "receiver": receiver_url}))).unwrap();
        mixer.apply(&body(json!({"source": 4, "sender": "s-4"}))).unwrap();
        let requests = mixer.apply(&body(json!({"aux": 1, "source": 4}))).unwrap();
        assert_eq!(requests, [Request { method: "PATCH", to: To::Url(receiver_url.into()), body: json!({"sender_id": "s-4", "master_enable": true, "activation": {"mode": "activate_immediate"}}) }]);
        let requests = mixer.apply(&body(json!({"aux": 1, "source": 0}))).unwrap();
        assert_eq!(requests[0].body, json!({"sender_id": null, "master_enable": false, "activation": {"mode": "activate_immediate"}}));
        assert!(mixer.apply(&body(json!({"aux": 2, "receiver": "ftp://x"}))).is_err());
    }

    /// STORE + a preset key stores a FlowXer snapshot; the key alone recalls it and the look comes back.
    #[test]
    fn presets_store_and_recall() {
        let mut mixer = Vmix::default();
        mixer.apply(&body(json!({"pgm": 5, "key": 3, "on": true}))).unwrap();
        let requests = mixer.apply(&body(json!({"store": true, "preset": 2}))).unwrap();
        assert_eq!(requests, [flowxer_request("POST", "/snapshots", json!({"panel_id": "me-1", "number": 2, "name": "ME PRESET 2", "options": {"program": true, "audio": false}}))]);
        assert!(!mixer.store, "STORE is one shot");
        mixer.apply(&body(json!({"pgm": 7, "key": 3, "on": false}))).unwrap();
        let requests = mixer.apply(&body(json!({"preset": 2}))).unwrap();
        assert_eq!(requests, [flowxer_request("POST", "/snapshots/2/recall", json!({"program": true, "audio": false}))]);
        assert_eq!(mixer.program_source, 5);
        assert!(mixer.keyers[2].on);
    }

    /// Scenes are whole-switcher snapshots 21-28.
    #[test]
    fn scenes_are_snapshots() {
        let mut mixer = Vmix::default();
        let requests = mixer.apply(&body(json!({"scene": 3, "scene_recall": true}))).unwrap();
        assert_eq!(requests, [flowxer_request("POST", "/snapshots/23/recall", json!({"program": true, "audio": false}))]);
        let requests = mixer.apply(&body(json!({"scene_store": true}))).unwrap();
        assert_eq!(requests[0].body["panel_id"], "all");
        assert_eq!(requests[0].body["number"], 23);
    }

    /// The players: PLAY / STOP / CUE / LOOP on the input of STILL 1-2, CLIP 1-2.
    #[test]
    fn players() {
        let mut mixer = Vmix::default();
        assert_eq!(mixer.apply(&body(json!({"player": 3, "do": "cue"}))).unwrap(), [flowxer_request("POST", "/players/clip-3/cue", json!({"frame": 0}))]);
        assert_eq!(mixer.apply(&body(json!({"player": 3, "do": "play"}))).unwrap(), [flowxer_request("POST", "/players/clip-3/play", json!({}))]);
        assert!(mixer.players[2].playing);
        assert_eq!(mixer.apply(&body(json!({"player": 4, "loop": true}))).unwrap(), [flowxer_request("PATCH", "/inputs/clip-4", json!({"loop": true}))]);
        assert!(mixer.apply(&body(json!({"player": 4, "do": "rewind"}))).is_err());
    }

    /// The picture for the VIDEO FOLLOW: the bar shares programme and preset, a followed key counts, another does not.
    #[test]
    fn shares_of_the_picture() {
        let mut mixer = Vmix::default();
        mixer.apply(&body(json!({"key": 1, "on": true, "fill": 7}))).unwrap();
        mixer.apply(&body(json!({"dsk": 1, "fill": 9, "cut": true}))).unwrap();
        mixer.apply(&body(json!({"video_follow": {"dsk": 1, "follow": false}}))).unwrap();
        mixer.apply(&body(json!({"lever": 0.25}))).unwrap();
        let shares = mixer.shares();
        assert_eq!((shares.len(), shares[0], shares[1], shares[6], shares[8]), (64, 0.75, 0.25, 1.0, 0.0));
    }

    /// The readback follows FlowXer: programme, preset, the T-bar and the keyers.
    #[test]
    fn readback_follows_console() {
        let mut mixer = Vmix::default();
        let console = json!({"panels": [{"id": "me-1", "program_input_id": "cam-9", "preview_input_id": "clip-3", "tbar": {"lever": 1.0, "end": "bottom"}}],
                       "keyers": [{"id": "dsk-2", "enabled": true}, {"id": "me-1-key-1", "enabled": true}]});
        assert!(mixer.readback(&console));
        assert_eq!((mixer.program_source, mixer.preview_source), (9, 27));
        assert!(!mixer.trans.from_top && mixer.dsks[1].on && mixer.keyers[0].on);
        assert!(!mixer.readback(&console), "the same console changes nothing");
        assert!(!mixer.readback(&json!({"panels": []})), "fields not there change nothing");
    }
}
