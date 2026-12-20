// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The state of the GRAPHICS bucket: the three modules' settings (kept in gfx.json) and what the refresher last read
//! from each browser source.
//!
//! Why a separate file: the state and its file are one job; lib.rs applies the API (Application Programming Interface) to it, character_generator.rs and the refresher
//! fill in what the far function says. The control elements come from SPOG (Like.audio SPOG) (LikeDotAudio, ours): graphics-engine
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
/// The ZONE ring of the X771: "local" is the Tap's own time of day (its LEITCH (Leitch Technology) clocks, /api/clocks), the others are
/// IANA zones the page converts to. Why: a network clock in another city.
pub const ZONES: &[&str] = &[
    "local", "UTC", "America/St_Johns", "America/Halifax", "America/Toronto", "America/Winnipeg", "America/Regina",
    "America/Edmonton", "America/Vancouver", "Europe/London", "Europe/Paris", "Asia/Tokyo", "Australia/Sydney",
];
/// The SIZE ring of the X772: the letter size of the prompter, pixels at 1080 lines. Why: SPOG's prompter `size` (34).
pub const SIZES: &[u32] = &[24, 28, 34, 40, 48, 56, 64, 80, 96, 120];
/// The top of the SPEED knob, pixels a second at 1080 lines. Why: SPOG's prompter `speed` (40) runs up to a fast read.
pub const SPEED_MAXIMUM: f64 = 300.0;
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
pub struct CharacterGenerator {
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

/// X771 CLOCK / TIMER GRAPHICS: the settings of the page and the browser source that shows it.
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
    /// the read, pixels from the top, at `since` (or now, while stopped)
    pub position_pixels: f64,
    pub since: Option<Instant>,
    pub online: bool,
    pub error: String,
    pub page_url: String,
}

/// The whole bucket. Why: one lock for the three modules.
#[derive(Clone, Debug)]
pub struct GraphicsBucket {
    /// The Tap as the browser sources reach it (they load the pages from here). Why: a container on another host or
    /// a bridge network reaches the Tap at another address than localhost.
    pub tap_url: String,
    pub character_generator: CharacterGenerator,
    pub clock: Clock,
    pub prompter: Prompter,
}

impl Default for GraphicsBucket {
    fn default() -> GraphicsBucket {
        GraphicsBucket {
            tap_url: "http://127.0.0.1:8467".into(),
            character_generator: CharacterGenerator {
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
                position_pixels: 0.0,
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

impl GraphicsBucket {
    /// The address of a page as the browser source loads it. Why: PAGE sends it; the lamp lights when it matches.
    pub fn page(&self, path: &str) -> String {
        format!("{}{}", self.tap_url.trim_end_matches('/'), path)
    }
}

impl CharacterGenerator {
    /// The graphic picked on the ring, if the library has it. Why: its fields and its step count.
    pub fn picked(&self) -> Option<&Graphic> {
        self.graphics.iter().find(|graphic| graphic.id == self.template)
    }
    /// True while the picked graphic plays on our layer. Why: the ON AIR lamp (an IS-07 tally).
    pub fn on_air(&self) -> bool {
        self.layer_state == "on" && !self.layer_graphic.is_empty() && self.layer_graphic == self.template
    }
    /// The data of the picked graphic for load / updateAction: each typed field, a number where the schema says so.
    /// Why: OGraf `params.data` is the graphic's own schema.
    pub fn data(&self) -> Value {
        let typed = self.values.get(&self.template);
        let mut data = Map::new();
        for (key, text) in typed.into_iter().flatten() {
            let is_number = self.picked().and_then(|graphic| graphic.fields.iter().find(|field| &field.key == key)).is_some_and(|field| field.number);
            let value = if is_number { text.trim().parse::<f64>().map(|number| json!(number)).unwrap_or_else(|_| json!(text)) } else { json!(text) };
            data.insert(key.clone(), value);
        }
        Value::Object(data)
    }
}

impl Prompter {
    /// Where the read is at `now`, pixels. Why: it runs on at SPEED while PLAY is on, with no tick in the Tap.
    pub fn position(&self, now: Instant) -> f64 {
        self.position_pixels + self.since.map_or(0.0, |started| now.saturating_duration_since(started).as_secs_f64() * self.speed)
    }
    /// Fixes the read at `now` and restarts the run from there. Why: before a change of SPEED or PLAY.
    pub fn settle(&mut self, now: Instant) {
        self.position_pixels = self.position(now);
        self.since = self.playing.then_some(now);
    }
    /// The script picked, if any. Why: its name and its text.
    pub fn current(&self) -> Option<&Script> {
        self.scripts.get(self.script)
    }
    /// The line being read (1 = the first) and the lines of the script. Why: the LINE readout; SPOG's `lines`.
    pub fn line(&self, now: Instant) -> (u64, u64) {
        let lines = self.current().map_or(0, |script| script.text.lines().count().max(1)) as u64;
        let pitch = self.size as f64 * LINE_PITCH;
        let at = (self.position(now) / pitch).floor().max(0.0) as u64 + 1;
        (at.min(lines.max(1)), lines)
    }
}

/// Gives the path of gfx.json: beside the Tap log. Why: each Tap setting file is in the same folder as the log.
fn save_path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("gfx.json")
}

/// Reads the settings and the scripts from gfx.json; a missing or bad file gives the defaults.
/// Why: the bucket comes back the same after a restart (what is on air is the browser source's own state).
pub fn load() -> GraphicsBucket {
    let mut bucket = GraphicsBucket::default();
    let Some(saved) = std::fs::read_to_string(save_path()).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()) else { return bucket };
    from_json(&mut bucket, &saved);
    bucket
}

/// Applies a saved document to `bucket`. Why: `load` and the test share it.
pub fn from_json(bucket: &mut GraphicsBucket, saved: &Value) {
    let set_text = |saved_value: &Value, destination: &mut String| {
        if let Some(text) = saved_value.as_str() {
            *destination = text.to_string();
        }
    };
    set_text(&saved["tap_url"], &mut bucket.tap_url);
    let generator_saved = &saved["cg"];
    set_text(&generator_saved["base"], &mut bucket.character_generator.base);
    set_text(&generator_saved["template"], &mut bucket.character_generator.template);
    set_text(&generator_saved["field"], &mut bucket.character_generator.field);
    if let Some(layer) = generator_saved["layer"].as_u64().filter(|layer| (1..=LAYERS as u64).contains(layer)) {
        bucket.character_generator.layer = layer as u8;
    }
    if let Some(values_object) = generator_saved["values"].as_object() {
        for (graphic_id, fields) in values_object {
            let field_values = fields.as_object().into_iter().flatten().filter_map(|(key, value)| value.as_str().map(|text| (key.clone(), text.to_string()))).collect();
            bucket.character_generator.values.insert(graphic_id.clone(), field_values);
        }
    }
    let clock_saved = &saved["clock"];
    set_text(&clock_saved["base"], &mut bucket.clock.base);
    for (key, list, destination) in [("face", FACES, &mut bucket.clock.face), ("zone", ZONES, &mut bucket.clock.zone), ("style", STYLES, &mut bucket.clock.style)] {
        if let Some(choice) = clock_saved[key].as_str().filter(|choice| list.contains(choice)) {
            *destination = choice.into();
        }
    }
    let prompter_saved = &saved["prompter"];
    set_text(&prompter_saved["base"], &mut bucket.prompter.base);
    if let Some(choice) = prompter_saved["speed"].as_f64() {
        bucket.prompter.speed = choice.clamp(0.0, SPEED_MAXIMUM);
    }
    if let Some(choice) = prompter_saved["size"].as_u64().filter(|choice| SIZES.contains(&(*choice as u32))) {
        bucket.prompter.size = choice as u32;
    }
    bucket.prompter.mirror = prompter_saved["mirror"].as_bool().unwrap_or(false);
    bucket.prompter.uppercase = prompter_saved["uppercase"].as_bool().unwrap_or(true);
    let scripts: Vec<Script> = prompter_saved["scripts"].as_array().into_iter().flatten()
        .filter_map(|choice| Some(Script { name: choice["name"].as_str()?.into(), text: choice["text"].as_str().unwrap_or("").into() }))
        .collect();
    if !scripts.is_empty() {
        bucket.prompter.scripts = scripts;
    }
    bucket.prompter.script = (prompter_saved["script"].as_u64().unwrap_or(0) as usize).min(bucket.prompter.scripts.len() - 1);
}

/// Gives the document gfx.json holds. Why: `save` writes it, the test reads it back.
pub fn to_json(bucket: &GraphicsBucket) -> Value {
    let prompter = &bucket.prompter;
    json!({
        "tap_url": bucket.tap_url,
        "cg": {"base": bucket.character_generator.base, "layer": bucket.character_generator.layer, "template": bucket.character_generator.template, "field": bucket.character_generator.field, "values": bucket.character_generator.values},
        "clock": {"base": bucket.clock.base, "face": bucket.clock.face, "zone": bucket.clock.zone, "style": bucket.clock.style},
        "prompter": {"base": prompter.base, "speed": prompter.speed, "size": prompter.size, "mirror": prompter.mirror, "uppercase": prompter.uppercase, "script": prompter.script,
            "scripts": prompter.scripts.iter().map(|script| json!({"name": script.name, "text": script.text})).collect::<Vec<_>>()},
    })
}

/// Writes gfx.json; a write error is ignored. Why: after each change of a setting.
pub fn save(bucket: &GraphicsBucket) {
    let _ = std::fs::write(save_path(), to_json(bucket).to_string());
}
