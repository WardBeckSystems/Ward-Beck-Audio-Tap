// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The state of the VISION MIXER and what each key does to it, with no I/O.
//!
//! Why a separate file: the keys and levers are one job, apart from the HTTP client (flowxer.rs) and the Tap (lib.rs).
//! `Vmix::apply` changes the state and gives the FlowXer requests that make the mixer follow; lib.rs sends them. Thus
//! the tests check each key's request without a network.
//!
//! The control elements come from SPOG's vision-mixer (LikeDotAudio/APK.softapp.SPOG, ours: `SwitcherDef` inputs 24,
//! keyersPerMe 4, dsks, auxes 6, mePresets, macros, scenes, stills 2, clips 2). The requests follow the FlowXer README
//! (github.com/firesh0ot/FlowXer, its API table, read 2026-12-19); no FlowXer code is used.

use serde_json::{json, Map, Value};

/// The live sources on the buses (SPOG `inputs`: 24). Why: two rows of keys, SHIFT for 13-24.
pub const LIVE: usize = 24;
/// The stills and the clips (SPOG `stills` 2, `clips` 2), sources 25-28 after the live ones.
pub const MEDIA: usize = 4;
/// Every source on the buses: 24 live, STILL 1-2, CLIP 1-2.
pub const SOURCES: usize = LIVE + MEDIA;
/// The keyers of the M/E (SPOG `keyersPerMe`).
pub const KEYERS: usize = 4;
/// The downstream keyers (the issue: DSK 1-2).
pub const DSKS: usize = 2;
/// The aux buses (SPOG `auxes`, the issue: 6).
pub const AUXES: usize = 6;
/// The ME preset keys (the issue: 8).
pub const PRESETS: usize = 8;
/// The macro slots.
pub const MACROS: usize = 8;
/// The scenes on the scene ring.
pub const SCENES: usize = 8;
/// The FlowXer snapshot number of scene 1 (scenes are whole-switcher snapshots 21-28; the presets are 1-8).
pub const SCENE_BASE: u32 = 20;
/// The longest macro (steps). Why: a forgotten REC must not grow without end.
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
    pub fn parse(s: &str) -> Option<Kind> {
        match s.to_ascii_lowercase().as_str() {
            "mix" => Some(Kind::Mix),
            "wipe" => Some(Kind::Wipe),
            "sting" | "stinger" => Some(Kind::Sting),
            _ => None,
        }
    }
}

/// The type of a keyer (FlowXer `mode`). Why: the MODE keys of each keyer.
pub const KEY_MODES: [&str; 3] = ["linear", "luma", "pip"];

/// The FlowXer input identifier a source starts with. Why: FlowXer names its live inputs `cam-<n>` and its clip players
/// `clip-<n>`; it has no still inputs (a still is a library item that a clip player holds), so STILL 1-2 are its players
/// 1-2 and CLIP 1-2 its players 3-4 (set `FLOWXER_CLIP_PLAYERS=4`).
pub fn default_identifier(number: usize) -> String {
    if number <= LIVE { format!("cam-{number}") } else { format!("clip-{}", number - LIVE) }
}

/// One source on the buses. Why: its key, its yellow name and the FlowXer input it selects.
#[derive(Clone, Debug, PartialEq)]
pub struct Source {
    /// the FlowXer input id (`input_id`), "" = not mapped (the key selects nothing there)
    pub id: String,
    /// the yellow dot-matrix name
    pub name: String,
    /// the NMOS IS-05 sender id of this source, for an aux that is a plain route ("" = none)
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
}
impl Default for Keyer {
    fn default() -> Keyer {
        Keyer { on: false, tie: false, mode: 0, fill: 0, clip: 0.5, gain: 0.5, rate: 25 }
    }
}

/// One aux bus. Why: a row of source keys whose pick is a plain route over NMOS IS-05.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Aux {
    pub name: String,
    /// the IS-05 staged URL of the receiver it feeds ("http://…/x-nmos/connection/v1.1/single/receivers/<id>/staged"),
    /// "" = not set (the pick is kept, nothing is routed)
    pub receiver: String,
    /// the source picked, 1-based; 0 = none
    pub source: usize,
}

/// One ME preset. Why: STORE then a key keeps the look; the key alone brings it back.
#[derive(Clone, Debug, PartialEq)]
pub struct Preset {
    pub pgm: usize,
    pub pvw: usize,
    pub kind: Kind,
    pub rate: u32,
    pub keys: [bool; KEYERS],
}

/// One still or clip player (sources 25-28). Why: PLAY / STOP / LOOP / CUE.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Player {
    pub playing: bool,
    pub looped: bool,
}

/// What a macro records: each POST body after REC, with the time since the one before. Why: PLAY sends them again.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Macro {
    pub steps: Vec<(u64, Value)>,
}

/// Where a request goes. Why: most go to FlowXer's /api/v1; an aux route goes to an IS-05 receiver.
#[derive(Clone, Debug, PartialEq)]
pub enum To {
    /// a path under FlowXer's base (`/mixer/cut`)
    Flowxer(String),
    /// a whole URL (an IS-05 receiver's staged endpoint)
    Url(String),
}

/// One request that the mixer must get. Why: `apply` gives them, lib.rs sends them, the tests read them.
#[derive(Clone, Debug, PartialEq)]
pub struct Req {
    pub method: &'static str,
    pub to: To,
    pub body: Value,
}
impl Req {
    /// A request to FlowXer. Why: the short form for `apply`.
    fn fx(method: &'static str, path: impl Into<String>, body: Value) -> Req {
        Req { method, to: To::Flowxer(path.into()), body }
    }
}

/// The whole VISION MIXER. Why: one state for the API, the tallies and the FlowXer link.
#[derive(Clone, Debug)]
pub struct Vmix {
    /// FlowXer's panel id of this M/E (`me-1`)
    pub panel: String,
    /// the video frame rate, for the rates sent in ms (the keyers' `rate_ms`)
    pub fps: u32,
    pub sources: Vec<Source>,
    /// the programme source, 1-based (0 none)
    pub pgm: usize,
    /// the preset source, 1-based (0 none)
    pub pvw: usize,
    pub trans: Trans,
    pub keyers: [Keyer; KEYERS],
    pub dsks: [Keyer; DSKS],
    pub auxes: [Aux; AUXES],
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
}

impl Default for Vmix {
    fn default() -> Vmix {
        let sources = (1..=SOURCES)
            .map(|n| {
                let name = match n {
                    number if number <= LIVE => format!("CAM {number}"),
                    number if number <= LIVE + 2 => format!("STILL {}", number - LIVE),
                    number => format!("CLIP {}", number - LIVE - 2),
                };
                Source { id: default_identifier(n), name, sender: String::new() }
            })
            .collect();
        Vmix {
            panel: "me-1".into(),
            fps: 50,
            sources,
            pgm: 1,
            pvw: 2,
            trans: Trans { kind: Kind::Mix, rate: 25, pattern: 1, reverse: false, flip_flop: false, bkgd: true, lever: 0.0, from_top: true },
            keyers: Default::default(),
            dsks: Default::default(),
            auxes: std::array::from_fn(|i| Aux { name: format!("AUX {}", i + 1), ..Default::default() }),
            presets: Default::default(),
            store: false,
            last_preset: 0,
            scene: 1,
            macros: Default::default(),
            recording: 0,
            playing: 0,
            players: Default::default(),
            player: 1,
        }
    }
}

/// Reads a 1-based index in 1 ..= max. Why: every numbered key of the body.
fn idx(v: &Value, what: &str, max: usize) -> Result<usize, String> {
    match v.as_u64().or_else(|| v.as_f64().map(|f| f as u64)) {
        Some(n) if n >= 1 && n as usize <= max => Ok(n as usize),
        _ => Err(format!("{what}: 1 … {max}")),
    }
}
/// Reads a source number, 0 (none) allowed. Why: a fill or an aux may pick nothing.
fn src(v: &Value, what: &str) -> Result<usize, String> {
    match v.as_u64().or_else(|| v.as_f64().map(|f| f as u64)) {
        Some(n) if n as usize <= SOURCES => Ok(n as usize),
        _ => Err(format!("{what}: 0 … {SOURCES}")),
    }
}
/// Reads a switch (true / false / 1 / 0). Why: the keys send booleans; a script may send numbers.
fn flag(v: &Value, what: &str) -> Result<bool, String> {
    match v {
        Value::Bool(b) => Ok(*b),
        Value::Number(n) => Ok(n.as_f64().unwrap_or(0.0) != 0.0),
        _ => Err(format!("{what}: true or false")),
    }
}
/// Reads a level 0 … 1 (clamped). Why: CLIP, GAIN and the T-bar.
fn unit(v: &Value, what: &str) -> Result<f64, String> {
    v.as_f64().map(|f| f.clamp(0.0, 1.0)).ok_or_else(|| format!("{what}: 0 … 1"))
}
/// Reads a rate in frames (clamped 1 … 999). Why: RATE knobs.
fn frames(v: &Value, what: &str) -> Result<u32, String> {
    v.as_f64().map(|f| f.round().clamp(1.0, 999.0) as u32).ok_or_else(|| format!("{what}: frames 1 … 999"))
}
/// Reads a text. Why: names, ids and URLs.
fn text(v: &Value, what: &str) -> Result<String, String> {
    v.as_str().map(|s| s.trim().to_string()).ok_or_else(|| format!("{what}: text"))
}

impl Vmix {
    /// The FlowXer input id of source `n` (None: 0, out of range or not mapped). Why: each bus request names it.
    pub fn input_id(&self, n: usize) -> Option<&str> {
        self.sources.get(n.checked_sub(1)?).map(|s| s.id.as_str()).filter(|s| !s.is_empty())
    }
    /// The source number of a FlowXer input id. Why: the readback of GET /console.
    pub fn source_of(&self, id: &str) -> usize {
        self.sources.iter().position(|s| s.id == id).map_or(0, |i| i + 1)
    }
    /// FlowXer's id of M/E keyer `k` (1-based): `me-<n>-key-<k>`. Why: the keyer routes.
    pub fn key_id(&self, k: usize) -> String {
        format!("{}-key-{k}", self.panel)
    }
    /// FlowXer's id of DSK `d` (1-based): `dsk-<d>` on ME 1, else `me-<n>-dsk-<d>`. Why: the DSK uses the keyer routes.
    pub fn dsk_id(&self, d: usize) -> String {
        if self.panel == "me-1" { format!("dsk-{d}") } else { format!("{}-dsk-{d}", self.panel) }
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
    fn tied_downstream(&self, frames: Option<u32>) -> Vec<Req> {
        (1..=DSKS)
            .filter(|number| self.dsks[number - 1].tie)
            .map(|number| {
                let identifier = self.dsk_id(number);
                match frames {
                    Some(frames) => Req::fx("POST", format!("/keyers/{identifier}/auto"), json!({"duration_ms": self.ms(frames)})),
                    None => Req::fx("PATCH", format!("/keyers/{identifier}"), json!({"enabled": self.dsks[number - 1].on})),
                }
            })
            .collect()
    }
    /// The PATCH of the transition with all its settings. Why: each transition key sends the whole set, so FlowXer
    /// and the face never disagree on one field.
    fn trans_patch(&self) -> Req {
        let t = &self.trans;
        Req::fx(
            "PATCH",
            format!("/panels/{}/transition", self.panel),
            json!({
                "type": t.kind.flowxer(), "rate_frames": t.rate,
                "wipe": {"pattern": t.pattern, "reverse": t.reverse, "alternate": t.flip_flop},
                // FlowXer refuses BKGD off without a tied keyer: then no transition is sent to it at all (`moves`)
                "ties": self.ties(), "background": t.bkgd || self.ties().is_empty(),
            }),
        )
    }
    /// A rate in frames as ms at the mixer's frame rate. Why: the keyers take `rate_ms` / `duration_ms`.
    fn ms(&self, frames: u32) -> u64 {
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
            std::mem::swap(&mut self.pgm, &mut self.pvw);
        }
        for k in self.keyers.iter_mut().chain(self.dsks.iter_mut()).filter(|k| k.tie) {
            k.on = !k.on;
        }
    }

    /// Applies one POST body and gives the requests for the mixer. Errors change nothing: the whole body is checked
    /// on a copy first.
    ///
    /// Why: the face, the parameters (IS-12, IS-07, LOGIC) and a macro all drive the mixer through this one function.
    pub fn apply(&mut self, d: &Map<String, Value>) -> Result<Vec<Req>, String> {
        let mut next = self.clone();
        let reqs = next.apply_inner(d)?;
        *self = next;
        Ok(reqs)
    }

    fn apply_inner(&mut self, d: &Map<String, Value>) -> Result<Vec<Req>, String> {
        let mut out = Vec::new();
        let g = |k: &str| d.get(k).filter(|v| !v.is_null());
        // --- PGM / PST BUSES
        if let Some(v) = g("pgm") {
            let n = idx(v, "pgm", SOURCES)?;
            self.pgm = n;
            if let Some(id) = self.input_id(n) {
                out.push(Req::fx("POST", "/mixer/take", json!({"input_id": id, "panel_id": self.panel, "transition": "cut"})));
            }
        }
        if let Some(v) = g("pvw") {
            let n = idx(v, "pvw", SOURCES)?;
            self.pvw = n;
            if let Some(id) = self.input_id(n) {
                out.push(Req::fx("POST", "/mixer/preview", json!({"input_id": id, "panel_id": self.panel})));
            }
        }
        // --- M/E TRANSITION
        let mut trans_changed = false;
        if let Some(v) = g("trans") {
            self.trans.kind = Kind::parse(v.as_str().unwrap_or("")).ok_or("trans: mix, wipe or sting")?;
            trans_changed = true;
        }
        if let Some(v) = g("rate").filter(|_| g("dsk").is_none()) {
            self.trans.rate = frames(v, "rate")?;
            trans_changed = true;
        }
        if let Some(v) = g("pattern") {
            let c = v.as_u64().ok_or("pattern: a SMPTE wipe code")? as u16;
            if !PATTERNS.iter().any(|(p, _)| *p == c) {
                return Err(format!("pattern: one of {:?}", PATTERNS.iter().map(|p| p.0).collect::<Vec<_>>()));
            }
            self.trans.pattern = c;
            trans_changed = true;
        }
        if let Some(v) = g("reverse") {
            self.trans.reverse = flag(v, "reverse")?;
            trans_changed = true;
        }
        if let Some(v) = g("flip_flop") {
            self.trans.flip_flop = flag(v, "flip_flop")?;
            trans_changed = true;
        }
        if let Some(v) = g("bkgd") {
            self.trans.bkgd = flag(v, "bkgd")?;
            trans_changed = true;
        }
        // --- KEYERS (tie changes the transition's ties too)
        if let Some(v) = g("key") {
            let k = idx(v, "key", KEYERS)?;
            let id = self.key_id(k);
            let mut patch = Map::new();
            let key = &mut self.keyers[k - 1];
            if let Some(v) = g("on") {
                key.on = flag(v, "on")?;
                patch.insert("enabled".into(), json!(key.on));
            }
            if let Some(v) = g("tie") {
                key.tie = flag(v, "tie")?;
                trans_changed = true;
            }
            if let Some(v) = g("mode") {
                let m = v.as_str().and_then(|s| KEY_MODES.iter().position(|x| x.eq_ignore_ascii_case(s))).ok_or("mode: linear, luma or pip")?;
                key.mode = m;
                patch.insert("mode".into(), json!(KEY_MODES[m]));
            }
            if let Some(v) = g("clip") {
                key.clip = unit(v, "clip")?;
                patch.insert("clip".into(), json!(key.clip));
            }
            if let Some(v) = g("gain") {
                key.gain = unit(v, "gain")?;
                patch.insert("gain".into(), json!(key.gain));
            }
            if let Some(v) = g("fill") {
                key.fill = src(v, "fill")?;
                let fill = key.fill;
                patch.insert("source_id".into(), self.input_id(fill).map_or(Value::Null, |s| json!(s)));
            }
            if !patch.is_empty() {
                out.push(Req::fx("PATCH", format!("/keyers/{id}"), Value::Object(patch)));
            }
            if g("auto").is_some_and(|v| flag(v, "auto").unwrap_or(false)) {
                let key = &mut self.keyers[k - 1];
                key.on = !key.on;
                let ms = self.ms(self.trans.rate);
                out.push(Req::fx("POST", format!("/keyers/{id}/auto"), json!({"duration_ms": ms})));
            }
        }
        // --- DSK
        if let Some(v) = g("dsk") {
            let n = idx(v, "dsk", DSKS)?;
            let id = self.dsk_id(n);
            let mut patch = Map::new();
            let dsk = &mut self.dsks[n - 1];
            if let Some(v) = g("tie") {
                dsk.tie = flag(v, "tie")?;
                trans_changed = true;
            }
            if let Some(v) = g("rate") {
                // a DSK's rate is its own (the transition's rate is not changed by it)
                dsk.rate = frames(v, "rate")?;
                let ms = (dsk.rate as u64 * 1000).div_ceil(self.fps.max(1) as u64);
                patch.insert("rate_ms".into(), json!(ms));
            }
            let dsk = &mut self.dsks[n - 1];
            if let Some(v) = g("mode") {
                let m = v.as_str().and_then(|s| KEY_MODES[..2].iter().position(|x| x.eq_ignore_ascii_case(s))).ok_or("mode: linear or luma")?;
                dsk.mode = m;
                patch.insert("mode".into(), json!(KEY_MODES[m]));
            }
            if let Some(v) = g("fill") {
                dsk.fill = src(v, "fill")?;
                let fill = dsk.fill;
                patch.insert("source_id".into(), self.input_id(fill).map_or(Value::Null, |s| json!(s)));
            }
            let dsk = &mut self.dsks[n - 1];
            if g("cut").is_some_and(|v| flag(v, "cut").unwrap_or(false)) {
                dsk.on = !dsk.on;
                patch.insert("enabled".into(), json!(dsk.on));
            }
            if !patch.is_empty() {
                out.push(Req::fx("PATCH", format!("/keyers/{id}"), Value::Object(patch)));
            }
            if g("auto").is_some_and(|v| flag(v, "auto").unwrap_or(false)) {
                let dsk = &mut self.dsks[n - 1];
                dsk.on = !dsk.on;
                let ms = (dsk.rate as u64 * 1000).div_ceil(self.fps.max(1) as u64);
                out.push(Req::fx("POST", format!("/keyers/{id}/auto"), json!({"duration_ms": ms})));
            }
        }
        if trans_changed {
            out.push(self.trans_patch());
        }
        // CUT / AUTO / T-bar after the settings, so that one body may set and run
        if g("cut").is_some_and(|v| flag(v, "cut").unwrap_or(false)) && g("dsk").is_none() {
            if self.moves() {
                out.push(Req::fx("POST", "/mixer/cut", json!({"panel_id": self.panel})));
            }
            self.complete();
            out.extend(self.tied_downstream(None));
            // a cut that ends a transition held part way turns the lever too
            if self.trans.lever > 0.0 && self.trans.lever < 1.0 {
                self.turn_the_lever();
            }
        }
        if g("auto").is_some_and(|v| flag(v, "auto").unwrap_or(false)) && g("dsk").is_none() && g("key").is_none() {
            if self.moves() {
                out.push(Req::fx("POST", "/mixer/auto", json!({"panel_id": self.panel, "frames": self.trans.rate})));
            }
            self.complete();
            out.extend(self.tied_downstream(Some(self.trans.rate)));
            self.turn_the_lever();
        }
        if let Some(v) = g("lever") {
            let lever = unit(v, "lever")?;
            self.trans.lever = lever;
            // `from`: the end the move began at; without it FlowXer waits for a hardware lever to come back to that end
            let from = if self.trans.from_top { "top" } else { "bottom" };
            if self.moves() {
                out.push(Req::fx("POST", "/mixer/position", json!({"panel_id": self.panel, "lever": lever, "from": from})));
            }
            let done = if self.trans.from_top { lever >= 1.0 } else { lever <= 0.0 };
            if done {
                self.complete();
                out.extend(self.tied_downstream(None));
                self.trans.from_top = !self.trans.from_top;
            }
        }
        // --- AUX BUSES
        if let Some(v) = g("aux") {
            let a = idx(v, "aux", AUXES)?;
            if let Some(v) = g("name") {
                self.auxes[a - 1].name = text(v, "name")?;
            }
            if let Some(v) = g("receiver") {
                let r = text(v, "receiver")?;
                if !r.is_empty() && !r.starts_with("http://") {
                    return Err("receiver: an http:// IS-05 staged URL".into());
                }
                self.auxes[a - 1].receiver = r;
            }
            if let Some(v) = g("source") {
                let n = src(v, "source")?;
                self.auxes[a - 1].source = n;
                let sender = self.sources.get(n.wrapping_sub(1)).map(|s| s.sender.clone()).unwrap_or_default();
                let rx = self.auxes[a - 1].receiver.clone();
                if !rx.is_empty() {
                    // IS-05: a plain route (null sender = disconnect)
                    let sid = if n == 0 || sender.is_empty() { Value::Null } else { json!(sender) };
                    out.push(Req {
                        method: "PATCH",
                        to: To::Url(rx),
                        body: json!({"sender_id": sid, "master_enable": !sid.is_null(), "activation": {"mode": "activate_immediate"}}),
                    });
                }
            }
        }
        // --- ME PRESETS
        if let Some(v) = g("store") {
            self.store = flag(v, "store")?;
        }
        if let Some(v) = g("preset") {
            let p = idx(v, "preset", PRESETS)?;
            self.last_preset = p;
            if std::mem::take(&mut self.store) {
                self.presets[p - 1] = Some(Preset { pgm: self.pgm, pvw: self.pvw, kind: self.trans.kind, rate: self.trans.rate, keys: std::array::from_fn(|i| self.keyers[i].on) });
                out.push(Req::fx("POST", "/snapshots", json!({"panel_id": self.panel, "number": p, "name": format!("ME PRESET {p}"), "options": {"program": true, "audio": false}})));
            } else {
                if let Some(pr) = self.presets[p - 1].clone() {
                    self.pgm = pr.pgm;
                    self.pvw = pr.pvw;
                    self.trans.kind = pr.kind;
                    self.trans.rate = pr.rate;
                    for (k, on) in self.keyers.iter_mut().zip(pr.keys) {
                        k.on = on;
                    }
                }
                out.push(Req::fx("POST", format!("/snapshots/{p}/recall"), json!({"program": true, "audio": false})));
            }
        }
        // --- SCENES (whole switcher)
        if let Some(v) = g("scene") {
            self.scene = idx(v, "scene", SCENES)?;
        }
        let snap = SCENE_BASE + self.scene as u32;
        if g("scene_store").is_some_and(|v| flag(v, "scene_store").unwrap_or(false)) {
            out.push(Req::fx("POST", "/snapshots", json!({"panel_id": "all", "number": snap, "name": format!("SCENE {}", self.scene), "options": {"program": true, "audio": false}})));
        }
        if g("scene_recall").is_some_and(|v| flag(v, "scene_recall").unwrap_or(false)) {
            out.push(Req::fx("POST", format!("/snapshots/{snap}/recall"), json!({"program": true, "audio": false})));
        }
        // --- STILLS / CLIPS
        if let Some(v) = g("player") {
            let p = idx(v, "player", MEDIA)?;
            self.player = p;
            let id = self.sources[LIVE + p - 1].id.clone();
            if let Some(v) = g("loop") {
                let l = flag(v, "loop")?;
                self.players[p - 1].looped = l;
                out.push(Req::fx("PATCH", format!("/inputs/{id}"), json!({"loop": l})));
            }
            if let Some(v) = g("do") {
                let act = v.as_str().unwrap_or("");
                let body = match act {
                    "play" => { self.players[p - 1].playing = true; json!({}) }
                    "stop" | "pause" => { self.players[p - 1].playing = false; json!({}) }
                    "cue" => { self.players[p - 1].playing = false; json!({"frame": 0}) }
                    _ => return Err("do: play, pause, stop or cue".into()),
                };
                out.push(Req::fx("POST", format!("/players/{id}/{act}"), body));
            }
        }
        // --- SETTINGS (names, ids, the panel and the frame rate)
        if let Some(v) = g("source") {
            if g("aux").is_none() {
                let n = idx(v, "source", SOURCES)?;
                let s = &mut self.sources[n - 1];
                if let Some(v) = g("name") {
                    s.name = text(v, "name")?.to_uppercase();
                }
                if let Some(v) = g("id") {
                    s.id = text(v, "id")?;
                }
                if let Some(v) = g("sender") {
                    s.sender = text(v, "sender")?;
                }
            }
        }
        if let Some(v) = g("panel") {
            let p = text(v, "panel")?;
            if !p.starts_with("me-") {
                return Err("panel: me-<n>".into());
            }
            self.panel = p;
        }
        if let Some(v) = g("fps") {
            self.fps = v.as_u64().filter(|f| (1..=120).contains(f)).ok_or("fps: 1 … 120")? as u32;
        }
        Ok(out)
    }

    /// The sources on programme now: the PGM bus, the fills of the keys on air, and both buses while the T-bar is
    /// part way. Why: the tallies (red) and the TALLY bucket.
    pub fn program(&self) -> Vec<usize> {
        let mut v = vec![self.pgm];
        let mid = self.trans.lever > 0.0 && self.trans.lever < 1.0;
        if mid && self.trans.bkgd {
            v.push(self.pvw);
        }
        for k in self.keyers.iter().chain(self.dsks.iter()).filter(|k| k.on) {
            v.push(k.fill);
        }
        v.retain(|n| *n >= 1 && *n <= SOURCES);
        v.sort_unstable();
        v.dedup();
        v
    }
    /// The sources on preset now: the PST bus and the fills of keys tied to go on. Why: the tallies (green).
    pub fn preview(&self) -> Vec<usize> {
        let mut v = vec![self.pvw];
        for k in self.keyers.iter().chain(self.dsks.iter()).filter(|k| k.tie && !k.on) {
            v.push(k.fill);
        }
        let pgm = self.program();
        v.retain(|n| *n >= 1 && *n <= SOURCES && !pgm.contains(n));
        v.sort_unstable();
        v.dedup();
        v
    }

    /// Takes what FlowXer says it does (GET /console): programme, preset, the T-bar, keyers on air. A field that is
    /// not there changes nothing. Gives true when something changed.
    ///
    /// Why: someone may drive FlowXer from its own GUI; the keys must show what is on air. The README names the
    /// console's parts (`panels[].transition`, `tbar`, `on_air`) but not every field, so this reads the likely names
    /// and ignores the rest (to be confirmed against the OpenAPI at /docs on a test host).
    pub fn readback(&mut self, c: &Value) -> bool {
        let before = (self.pgm, self.pvw, self.trans.lever.to_bits(), self.keyers.clone(), self.dsks.clone());
        let panel = c["panels"].as_array().and_then(|ps| ps.iter().find(|p| p["id"].as_str() == Some(&self.panel))).cloned().unwrap_or(Value::Null);
        let pick = |o: &Value, keys: &[&str]| keys.iter().find_map(|k| o[*k].as_str().map(str::to_string).or_else(|| o[*k]["input_id"].as_str().map(str::to_string)));
        if let Some(id) = pick(&panel, &["program_input_id", "program", "pgm"]) {
            let n = self.source_of(&id);
            if n > 0 {
                self.pgm = n;
            }
        }
        if let Some(id) = pick(&panel, &["preview_input_id", "preview", "pvw"]) {
            let n = self.source_of(&id);
            if n > 0 {
                self.pvw = n;
            }
        }
        let tbar = if panel["tbar"].is_object() { &panel["tbar"] } else { &c["tbar"][&self.panel] };
        if let Some(l) = tbar["lever"].as_f64() {
            self.trans.lever = l.clamp(0.0, 1.0);
        }
        if let Some(e) = tbar["end"].as_str() {
            // the end it rests at: the next move starts from there
            self.trans.from_top = e == "top";
        }
        for k in c["keyers"].as_array().into_iter().flatten() {
            let (Some(id), Some(on)) = (k["id"].as_str(), k["enabled"].as_bool()) else { continue };
            if let Some(i) = (1..=KEYERS).find(|i| self.key_id(*i) == id) {
                self.keyers[i - 1].on = on;
            }
            if let Some(i) = (1..=DSKS).find(|i| self.dsk_id(*i) == id) {
                self.dsks[i - 1].on = on;
            }
        }
        before != (self.pgm, self.pvw, self.trans.lever.to_bits(), self.keyers.clone(), self.dsks.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn body(v: Value) -> Map<String, Value> {
        v.as_object().unwrap().clone()
    }
    fn fx(method: &'static str, path: &str, body: Value) -> Req {
        Req { method, to: To::Flowxer(path.into()), body }
    }

    /// PGM takes a cut on FlowXer, PST selects the preview: the README's /mixer/take and /mixer/preview.
    #[test]
    fn buses_select() {
        let mut m = Vmix::default();
        assert_eq!(m.apply(&body(json!({"pgm": 3}))).unwrap(), [fx("POST", "/mixer/take", json!({"input_id": "cam-3", "panel_id": "me-1", "transition": "cut"}))]);
        assert_eq!(m.apply(&body(json!({"pvw": 26}))).unwrap(), [fx("POST", "/mixer/preview", json!({"input_id": "clip-2", "panel_id": "me-1"}))]);
        assert_eq!((m.pgm, m.pvw), (3, 26));
        assert!(m.apply(&body(json!({"pgm": 29}))).is_err());
        assert_eq!(m.pgm, 3, "an error changes nothing");
    }

    /// CUT and AUTO swap PGM and PST; AUTO sends the rate in frames.
    #[test]
    fn cut_and_auto_swap() {
        let mut m = Vmix::default();
        assert_eq!(m.apply(&body(json!({"cut": true}))).unwrap(), [fx("POST", "/mixer/cut", json!({"panel_id": "me-1"}))]);
        assert_eq!((m.pgm, m.pvw), (2, 1));
        m.apply(&body(json!({"rate": 30}))).unwrap();
        let r = m.apply(&body(json!({"auto": true}))).unwrap();
        assert_eq!(r, [fx("POST", "/mixer/auto", json!({"panel_id": "me-1", "frames": 30}))]);
        assert_eq!((m.pgm, m.pvw), (1, 2));
    }

    /// The transition keys PATCH the whole transition: type, rate, wipe, ties and background.
    #[test]
    fn transition_patch_is_whole() {
        let mut m = Vmix::default();
        let r = m.apply(&body(json!({"trans": "wipe", "pattern": 23, "reverse": true}))).unwrap();
        assert_eq!(r, [fx("PATCH", "/panels/me-1/transition", json!({
            "type": "wipe", "rate_frames": 25, "wipe": {"pattern": 23, "reverse": true, "alternate": false},
            "ties": [], "background": true}))]);
        let r = m.apply(&body(json!({"key": 2, "tie": true}))).unwrap();
        assert_eq!(r[0].body["ties"], json!(["me-1-key-2"]));
        let r = m.apply(&body(json!({"trans": "sting"}))).unwrap();
        assert_eq!(r[0].body["type"], "stinger");
        assert!(m.apply(&body(json!({"pattern": 9}))).is_err(), "9 is not a SMPTE code on the ring");
    }

    /// The T-bar sends the handle (`lever`); at its far end the buses swap and the next move starts there.
    #[test]
    fn tbar_completes_at_the_end() {
        let mut m = Vmix::default();
        assert_eq!(m.apply(&body(json!({"lever": 0.5}))).unwrap(), [fx("POST", "/mixer/position", json!({"panel_id": "me-1", "lever": 0.5, "from": "top"}))]);
        assert_eq!(m.program(), vec![1, 2], "both on air part way");
        m.apply(&body(json!({"lever": 1.0}))).unwrap();
        assert_eq!((m.pgm, m.pvw, m.trans.from_top), (2, 1, false));
        let r = m.apply(&body(json!({"lever": 0.0}))).unwrap();
        assert_eq!(r[0].body["from"], "bottom");
        assert_eq!((m.pgm, m.pvw, m.trans.from_top), (1, 2, true));
        // AUTO turns the lever as FlowXer does
        m.apply(&body(json!({"auto": true}))).unwrap();
        assert_eq!((m.trans.from_top, m.trans.lever), (false, 1.0));
    }

    /// FlowXer ties upstream keyers only: a tied DSK stays out of `ties` and is run beside the transition.
    #[test]
    fn tied_downstream_keyer_runs_with_the_transition() {
        let mut m = Vmix::default();
        let r = m.apply(&body(json!({"dsk": 1, "tie": true}))).unwrap();
        assert_eq!(r[0].body["ties"], json!([]));
        let r = m.apply(&body(json!({"cut": true}))).unwrap();
        assert_eq!(r, [fx("POST", "/mixer/cut", json!({"panel_id": "me-1"})), fx("PATCH", "/keyers/dsk-1", json!({"enabled": true}))]);
        let r = m.apply(&body(json!({"auto": true}))).unwrap();
        assert_eq!(r[1], fx("POST", "/keyers/dsk-1/auto", json!({"duration_ms": 500})));
        assert!(!m.dsks[0].on);
        m.apply(&body(json!({"bkgd": false}))).unwrap();
        let r = m.apply(&body(json!({"cut": true}))).unwrap();
        assert_eq!(r, [fx("PATCH", "/keyers/dsk-1", json!({"enabled": true}))], "no background and no tied keyer: the DSK only");
    }

    /// A keyer PATCHes only what changed; its fill is the FlowXer input id; CLIP / GAIN clamp to 0 … 1.
    #[test]
    fn keyer_patch() {
        let mut m = Vmix::default();
        let r = m.apply(&body(json!({"key": 1, "on": true, "fill": 20, "clip": 1.4}))).unwrap();
        assert_eq!(r, [fx("PATCH", "/keyers/me-1-key-1", json!({"enabled": true, "clip": 1.0, "source_id": "cam-20"}))]);
        assert_eq!(m.program(), vec![1, 20]);
        let r = m.apply(&body(json!({"key": 4, "mode": "luma", "gain": 0.25}))).unwrap();
        assert_eq!(r, [fx("PATCH", "/keyers/me-1-key-4", json!({"mode": "luma", "gain": 0.25}))]);
    }

    /// DSK CUT toggles it, AUTO runs it at its own rate in ms; DSK 1 on ME 1 is `dsk-1`.
    #[test]
    fn dsk_cut_auto() {
        let mut m = Vmix::default();
        assert_eq!(m.apply(&body(json!({"dsk": 1, "cut": true}))).unwrap(), [fx("PATCH", "/keyers/dsk-1", json!({"enabled": true}))]);
        assert!(m.dsks[0].on);
        m.apply(&body(json!({"dsk": 2, "rate": 50}))).unwrap();
        let r = m.apply(&body(json!({"dsk": 2, "auto": true}))).unwrap();
        assert_eq!(r, [fx("POST", "/keyers/dsk-2/auto", json!({"duration_ms": 1000}))]);
        assert_eq!((m.pgm, m.pvw), (1, 2), "a DSK never moves the buses");
    }

    /// An aux pick is an IS-05 PATCH to its receiver when both ends are known; else it is kept only.
    #[test]
    fn aux_routes_over_is05() {
        let mut m = Vmix::default();
        assert!(m.apply(&body(json!({"aux": 1, "source": 4}))).unwrap().is_empty());
        let rx = "http://10.0.0.9:3252/x-nmos/connection/v1.1/single/receivers/abc/staged";
        m.apply(&body(json!({"aux": 1, "receiver": rx}))).unwrap();
        m.apply(&body(json!({"source": 4, "sender": "s-4"}))).unwrap();
        let r = m.apply(&body(json!({"aux": 1, "source": 4}))).unwrap();
        assert_eq!(r, [Req { method: "PATCH", to: To::Url(rx.into()), body: json!({"sender_id": "s-4", "master_enable": true, "activation": {"mode": "activate_immediate"}}) }]);
        let r = m.apply(&body(json!({"aux": 1, "source": 0}))).unwrap();
        assert_eq!(r[0].body, json!({"sender_id": null, "master_enable": false, "activation": {"mode": "activate_immediate"}}));
        assert!(m.apply(&body(json!({"aux": 2, "receiver": "ftp://x"}))).is_err());
    }

    /// STORE + a preset key stores a FlowXer snapshot; the key alone recalls it and the look comes back.
    #[test]
    fn presets_store_and_recall() {
        let mut m = Vmix::default();
        m.apply(&body(json!({"pgm": 5, "key": 3, "on": true}))).unwrap();
        let r = m.apply(&body(json!({"store": true, "preset": 2}))).unwrap();
        assert_eq!(r, [fx("POST", "/snapshots", json!({"panel_id": "me-1", "number": 2, "name": "ME PRESET 2", "options": {"program": true, "audio": false}}))]);
        assert!(!m.store, "STORE is one shot");
        m.apply(&body(json!({"pgm": 7, "key": 3, "on": false}))).unwrap();
        let r = m.apply(&body(json!({"preset": 2}))).unwrap();
        assert_eq!(r, [fx("POST", "/snapshots/2/recall", json!({"program": true, "audio": false}))]);
        assert_eq!(m.pgm, 5);
        assert!(m.keyers[2].on);
    }

    /// Scenes are whole-switcher snapshots 21-28.
    #[test]
    fn scenes_are_snapshots() {
        let mut m = Vmix::default();
        let r = m.apply(&body(json!({"scene": 3, "scene_recall": true}))).unwrap();
        assert_eq!(r, [fx("POST", "/snapshots/23/recall", json!({"program": true, "audio": false}))]);
        let r = m.apply(&body(json!({"scene_store": true}))).unwrap();
        assert_eq!(r[0].body["panel_id"], "all");
        assert_eq!(r[0].body["number"], 23);
    }

    /// The players: PLAY / STOP / CUE / LOOP on the input of STILL 1-2, CLIP 1-2.
    #[test]
    fn players() {
        let mut m = Vmix::default();
        assert_eq!(m.apply(&body(json!({"player": 3, "do": "cue"}))).unwrap(), [fx("POST", "/players/clip-3/cue", json!({"frame": 0}))]);
        assert_eq!(m.apply(&body(json!({"player": 3, "do": "play"}))).unwrap(), [fx("POST", "/players/clip-3/play", json!({}))]);
        assert!(m.players[2].playing);
        assert_eq!(m.apply(&body(json!({"player": 4, "loop": true}))).unwrap(), [fx("PATCH", "/inputs/clip-4", json!({"loop": true}))]);
        assert!(m.apply(&body(json!({"player": 4, "do": "rewind"}))).is_err());
    }

    /// The readback follows FlowXer: programme, preset, the T-bar and the keyers.
    #[test]
    fn readback_follows_console() {
        let mut m = Vmix::default();
        let c = json!({"panels": [{"id": "me-1", "program_input_id": "cam-9", "preview_input_id": "clip-3", "tbar": {"lever": 1.0, "end": "bottom"}}],
                       "keyers": [{"id": "dsk-2", "enabled": true}, {"id": "me-1-key-1", "enabled": true}]});
        assert!(m.readback(&c));
        assert_eq!((m.pgm, m.pvw), (9, 27));
        assert!(!m.trans.from_top && m.dsks[1].on && m.keyers[0].on);
        assert!(!m.readback(&c), "the same console changes nothing");
        assert!(!m.readback(&json!({"panels": []})), "fields not there change nothing");
    }
}
