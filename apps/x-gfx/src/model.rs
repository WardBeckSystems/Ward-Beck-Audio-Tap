// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The state of the GRAPHICS bucket: the three modules' settings (kept in gfx.json) and what the refresher last read
//! from each browser source.
//!
//! Why a separate file: the state and its file are one job; lib.rs applies the API to it, cg.rs and the refresher
//! fill in what the far function says. The control elements come from SPOG (LikeDotAudio, ours): graphics-engine
//! (template, fields, reveal), clock / timer / chronos (face, zone), prompter (speed, size, play, mirror, uppercase,
//! script, lines). No picture of SPOG's is taken.

use serde_json::{json, Map, Value};
use std::collections::BTreeMap;
use std::time::Instant;

/// The OGraf layers of a browser source (render targets 1 … 8, 8 on top). Why: the LAYER ring.
pub const LAYERS: u8 = 8;
/// The FACE ring of the X771: what the graphic shows. Why: SPOG clock / timer / chronos, as words on the page.
pub const FACES: &[&str] = &["clock", "timer-a", "timer-b", "clock-a", "a-b"];
/// The STYLE ring of the X771: where and how big. Why: a bug in a corner, a lower third or the whole raster.
pub const STYLES: &[&str] = &["bug-tr", "bug-tl", "lower", "full"];
/// The ZONE ring of the X771: "local" is the Tap's own time of day (its LEITCH clocks, /api/clocks), the others are
/// IANA zones the page converts to. Why: a network clock in another city.
pub const ZONES: &[&str] = &[
    "local", "UTC", "America/St_Johns", "America/Halifax", "America/Toronto", "America/Winnipeg", "America/Regina",
    "America/Edmonton", "America/Vancouver", "Europe/London", "Europe/Paris", "Asia/Tokyo", "Australia/Sydney",
];
/// The SIZE ring of the X772: the letter size of the prompter, px at 1080 lines. Why: SPOG's prompter `size` (34).
pub const SIZES: &[u32] = &[24, 28, 34, 40, 48, 56, 64, 80, 96, 120];
/// The top of the SPEED knob, px a second at 1080 lines. Why: SPOG's prompter `speed` (40) runs up to a fast read.
pub const SPEED_MAX: f64 = 300.0;
/// The line pitch of the prompter page, in letter sizes (pages/prompter.html `line-height`). Why: the LINE readout.
pub const LINE_PITCH: f64 = 1.3;

/// One field of an OGraf graphic, from its manifest's `schema.properties`. Why: the FIELD ring and the dot keyboard.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub key: String,
    pub label: String,
    /// a number in the schema: sent as a number when it reads as one
    pub number: bool,
}

/// One graphic of the browser source's library. Why: the TEMPLATE ring.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Graphic {
    pub id: String,
    pub name: String,
    pub steps: i64,
    pub fields: Vec<Field>,
}

/// X770 CG: the settings and what its layer shows.
#[derive(Clone, Debug)]
pub struct Cg {
    /// the mxl-browser-source that plays the OGraf graphics (its WEB_PORT)
    pub base: String,
    pub layer: u8,
    /// the graphic id picked on the TEMPLATE ring
    pub template: String,
    /// the field the dot keyboard types into
    pub field: String,
    /// the typed text of each field, by graphic id then key
    pub values: BTreeMap<String, BTreeMap<String, String>>,
    // what the refresher read
    pub online: bool,
    pub error: String,
    pub mode: String,
    pub graphics: Vec<Graphic>,
    pub layer_state: String,
    pub layer_graphic: String,
    pub instance: String,
    pub step: Option<i64>,
}

/// X771 CLOCK / TIMER GFX: the settings of the page and the browser source that shows it.
#[derive(Clone, Debug)]
pub struct Clock {
    pub base: String,
    pub face: String,
    pub zone: String,
    pub style: String,
    pub online: bool,
    pub error: String,
    /// the page the browser source shows now
    pub page_url: String,
}

/// One script of the prompter. Why: the SCRIPT ring.
#[derive(Clone, Debug, PartialEq)]
pub struct Script {
    pub name: String,
    pub text: String,
}

/// X772 PROMPTER: the settings, the scripts and where the read is.
#[derive(Clone, Debug)]
pub struct Prompter {
    pub base: String,
    pub speed: f64,
    pub size: u32,
    pub playing: bool,
    pub mirror: bool,
    pub uppercase: bool,
    pub script: usize,
    pub scripts: Vec<Script>,
    /// one more for each change of a script's text. Why: the page fetches the text again only then.
    pub rev: u64,
    /// the read, px from the top, at `since` (or now, while stopped)
    pub pos_px: f64,
    pub since: Option<Instant>,
    pub online: bool,
    pub error: String,
    pub page_url: String,
}

/// The whole bucket. Why: one lock for the three modules.
#[derive(Clone, Debug)]
pub struct Gfx {
    /// The Tap as the browser sources reach it (they load the pages from here). Why: a container on another host or
    /// a bridge network reaches the Tap at another address than localhost.
    pub tap_url: String,
    pub cg: Cg,
    pub clock: Clock,
    pub prompter: Prompter,
}

impl Default for Gfx {
    fn default() -> Gfx {
        Gfx {
            tap_url: "http://127.0.0.1:8467".into(),
            cg: Cg {
                base: "http://127.0.0.1:8160".into(),
                layer: 1,
                template: String::new(),
                field: String::new(),
                values: BTreeMap::new(),
                online: false,
                error: String::new(),
                mode: String::new(),
                graphics: Vec::new(),
                layer_state: String::new(),
                layer_graphic: String::new(),
                instance: String::new(),
                step: None,
            },
            clock: Clock {
                base: "http://127.0.0.1:8161".into(),
                face: "clock".into(),
                zone: "local".into(),
                style: "bug-tr".into(),
                online: false,
                error: String::new(),
                page_url: String::new(),
            },
            prompter: Prompter {
                base: "http://127.0.0.1:8162".into(),
                speed: 40.0,
                size: 34,
                playing: false,
                mirror: false,
                uppercase: true,
                script: 0,
                scripts: vec![Script { name: "SCRIPT 1".into(), text: "STAND BY.\n\nTHE PROMPTER READS THE SCRIPT PICKED ON THE X772.".into() }],
                rev: 1,
                pos_px: 0.0,
                since: None,
                online: false,
                error: String::new(),
                page_url: String::new(),
            },
        }
    }
}

/// The path of each graphic page the Tap serves. Why: the browser sources load them; the lamp compares with them.
pub const CLOCK_PAGE: &str = "/api/gfx/page/clock";
pub const PROMPTER_PAGE: &str = "/api/gfx/page/prompter";

impl Gfx {
    /// The address of a page as the browser source loads it. Why: PAGE sends it; the lamp lights when it matches.
    pub fn page(&self, path: &str) -> String {
        format!("{}{}", self.tap_url.trim_end_matches('/'), path)
    }
}

impl Cg {
    /// The graphic picked on the ring, if the library has it. Why: its fields and its step count.
    pub fn picked(&self) -> Option<&Graphic> {
        self.graphics.iter().find(|g| g.id == self.template)
    }
    /// True while the picked graphic plays on our layer. Why: the ON AIR lamp (an IS-07 tally).
    pub fn on_air(&self) -> bool {
        self.layer_state == "on" && !self.layer_graphic.is_empty() && self.layer_graphic == self.template
    }
    /// The data of the picked graphic for load / updateAction: each typed field, a number where the schema says so.
    /// Why: OGraf `params.data` is the graphic's own schema.
    pub fn data(&self) -> Value {
        let typed = self.values.get(&self.template);
        let mut m = Map::new();
        for (k, v) in typed.into_iter().flatten() {
            let num = self.picked().and_then(|g| g.fields.iter().find(|f| &f.key == k)).is_some_and(|f| f.number);
            let val = if num { v.trim().parse::<f64>().map(|n| json!(n)).unwrap_or_else(|_| json!(v)) } else { json!(v) };
            m.insert(k.clone(), val);
        }
        Value::Object(m)
    }
}

impl Prompter {
    /// Where the read is at `now`, px. Why: it runs on at SPEED while PLAY is on, with no tick in the Tap.
    pub fn pos(&self, now: Instant) -> f64 {
        self.pos_px + self.since.map_or(0.0, |t| now.saturating_duration_since(t).as_secs_f64() * self.speed)
    }
    /// Fixes the read at `now` and restarts the run from there. Why: before a change of SPEED or PLAY.
    pub fn settle(&mut self, now: Instant) {
        self.pos_px = self.pos(now);
        self.since = self.playing.then_some(now);
    }
    /// The script picked, if any. Why: its name and its text.
    pub fn current(&self) -> Option<&Script> {
        self.scripts.get(self.script)
    }
    /// The line being read (1 = the first) and the lines of the script. Why: the LINE readout; SPOG's `lines`.
    pub fn line(&self, now: Instant) -> (u64, u64) {
        let lines = self.current().map_or(0, |s| s.text.lines().count().max(1)) as u64;
        let pitch = self.size as f64 * LINE_PITCH;
        let at = (self.pos(now) / pitch).floor().max(0.0) as u64 + 1;
        (at.min(lines.max(1)), lines)
    }
}

/// Gives the path of gfx.json: beside the Tap log. Why: each Tap setting file is in the same folder as the log.
fn save_path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("gfx.json")
}

/// Reads the settings and the scripts from gfx.json; a missing or bad file gives the defaults.
/// Why: the bucket comes back the same after a restart (what is on air is the browser source's own state).
pub fn load() -> Gfx {
    let mut g = Gfx::default();
    let Some(v) = std::fs::read_to_string(save_path()).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()) else { return g };
    from_json(&mut g, &v);
    g
}

/// Applies a saved document to `g`. Why: `load` and the test share it.
pub fn from_json(g: &mut Gfx, v: &Value) {
    let s = |v: &Value, d: &mut String| {
        if let Some(x) = v.as_str() {
            *d = x.to_string();
        }
    };
    s(&v["tap_url"], &mut g.tap_url);
    let c = &v["cg"];
    s(&c["base"], &mut g.cg.base);
    s(&c["template"], &mut g.cg.template);
    s(&c["field"], &mut g.cg.field);
    if let Some(l) = c["layer"].as_u64().filter(|l| (1..=LAYERS as u64).contains(l)) {
        g.cg.layer = l as u8;
    }
    if let Some(o) = c["values"].as_object() {
        for (gid, fields) in o {
            let m = fields.as_object().into_iter().flatten().filter_map(|(k, v)| v.as_str().map(|s| (k.clone(), s.to_string()))).collect();
            g.cg.values.insert(gid.clone(), m);
        }
    }
    let k = &v["clock"];
    s(&k["base"], &mut g.clock.base);
    for (key, list, d) in [("face", FACES, &mut g.clock.face), ("zone", ZONES, &mut g.clock.zone), ("style", STYLES, &mut g.clock.style)] {
        if let Some(x) = k[key].as_str().filter(|x| list.contains(x)) {
            *d = x.into();
        }
    }
    let p = &v["prompter"];
    s(&p["base"], &mut g.prompter.base);
    if let Some(x) = p["speed"].as_f64() {
        g.prompter.speed = x.clamp(0.0, SPEED_MAX);
    }
    if let Some(x) = p["size"].as_u64().filter(|x| SIZES.contains(&(*x as u32))) {
        g.prompter.size = x as u32;
    }
    g.prompter.mirror = p["mirror"].as_bool().unwrap_or(false);
    g.prompter.uppercase = p["uppercase"].as_bool().unwrap_or(true);
    let scripts: Vec<Script> = p["scripts"].as_array().into_iter().flatten()
        .filter_map(|x| Some(Script { name: x["name"].as_str()?.into(), text: x["text"].as_str().unwrap_or("").into() }))
        .collect();
    if !scripts.is_empty() {
        g.prompter.scripts = scripts;
    }
    g.prompter.script = (p["script"].as_u64().unwrap_or(0) as usize).min(g.prompter.scripts.len() - 1);
}

/// Gives the document gfx.json holds. Why: `save` writes it, the test reads it back.
pub fn to_json(g: &Gfx) -> Value {
    let p = &g.prompter;
    json!({
        "tap_url": g.tap_url,
        "cg": {"base": g.cg.base, "layer": g.cg.layer, "template": g.cg.template, "field": g.cg.field, "values": g.cg.values},
        "clock": {"base": g.clock.base, "face": g.clock.face, "zone": g.clock.zone, "style": g.clock.style},
        "prompter": {"base": p.base, "speed": p.speed, "size": p.size, "mirror": p.mirror, "uppercase": p.uppercase, "script": p.script,
            "scripts": p.scripts.iter().map(|s| json!({"name": s.name, "text": s.text})).collect::<Vec<_>>()},
    })
}

/// Writes gfx.json; a write error is ignored. Why: after each change of a setting.
pub fn save(g: &Gfx) {
    let _ = std::fs::write(save_path(), to_json(g).to_string());
}
