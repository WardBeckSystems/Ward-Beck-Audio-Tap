// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! TEST SIGNALS: known video for lining up, as control (XTM (Ward-Beck XTM console) #201, MXL (Media eXchange Layer) VIDEO set #185). The XTM shows it as the
//! MXL VIDEO ▸ TEST SIGNALS bucket, in the MXL look only.
//!
//! Four modules (the first a TSG (Test Signal Generator)), each a set of IS-12 parameters of this plugin (`tsig`), each driving an MXL function in its own
//! container over HTTP (HyperText Transfer Protocol). The Tap never links their code and never draws their picture.
//!
//!   X765 TSG                 mxl-test-player output 1: pattern ring (SPOG's (Like.audio SPOG) catalogue names), IDENT burn-in, ON AIR
//!   X766 TEST PLAYER         mxl-test-player output 1 / 2: FORMAT, AUDIO CHANNEL, CLIP (its library), PLAY, LOOP
//!   X767 AV SYNC GENERATOR   mxl-avsync (role generator): GENERATE, OFFSET (orange, milliseconds), MUTE; FORMAT read
//!                            only (the generator takes its raster when its container starts)
//!   X768 AV SYNC ANALYZER    mxl-avsync (role analyzer): ANALYZE source (an MXL video flow, by NMOS (Networked Media Open Specifications) IS-05), OFFSET
//!                            and LATENCY in milliseconds, PASS / WARN / FAIL
//!
//! The video they make is the functions' own MXL flows (UUIDs the functions work out from their NMOS seed; they
//! cannot be named). The POOL MANAGER finds them as video by their media type. The Tap names the outputs it drives
//! (the flow label `WBS TSG 1`, `WBS PLAYER 2`) and lists them as devices `wbs-tsg-1`, `wbs-vgen-player-2`,
//! `wbs-vgen-avsync`, so that the pool's V grouping (ids ^wbs-(video|vid|tsg|vgen|…)-) holds them by id as well.
//!
//! The Tap's audio test signals (the Ward-Beck Test Signals domain, apps/mxl, Generators) stay as they are: this
//! crate makes no signal of its own and duplicates none of them.
//!
//! API (Application Programming Interface):
//! - GET  /api/tsig  the state (types: `State`); the functions are read by a poll each second, not by the GET
//! - POST /api/tsig  {"tsg": {"pattern": "ebubars" | "ident": "CAM 1" | "on_air": true | "output": 1}}
//!   {"player": {"output": 2 | "format": "1080p50" | "audio_channels": 16 | "clip": "<id>" |
//!   "play": true | "loop": true}}
//!   {"avgen": {"generate": true | "offset_ms": 0 | "muted": false}}
//!   {"avana": {"source": "<MXL video flow id>"}}
//!   {"urls": {"player": "http://…", "avgen": …, "avana": …, "avana_nmos": …}}

mod catalog;
pub mod http;
mod plugin;
#[cfg(test)]
mod real;
#[cfg(test)]
mod tests;
pub use plugin::plug;

use serde::Serialize;
use serde_json::{json, Map, Value};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

/// What the Tap keeps of its own (the functions keep the rest): where the functions answer, and the picks that the
/// functions cannot hold (SPOG's pattern id, the ident, which output each module drives, the analyzer's source).
#[derive(Clone, Debug, PartialEq)]
pub struct Settings {
    pub player: String,
    pub avgen: String,
    pub avana: String,
    pub avana_nmos: String,
    pub tsg_output: u8,
    pub pattern: String,
    pub ident: String,
    pub player_output: u8,
    pub av_source: String,
    pub av_source_label: String,
}

impl Default for Settings {
    /// The ports of the install's Compose file (INTEGRATION.md): each function its own WEB_PORT.
    fn default() -> Settings {
        Settings {
            player: "http://127.0.0.1:8130".into(),
            avgen: "http://127.0.0.1:8180".into(),
            avana: "http://127.0.0.1:8181".into(),
            avana_nmos: "http://127.0.0.1:3333".into(),
            tsg_output: 1,
            pattern: "ebubars".into(),
            ident: String::new(),
            player_output: 2,
            av_source: String::new(),
            av_source_label: String::new(),
        }
    }
}

impl Settings {
    /// Reads the settings from JSON (JavaScript Object Notation) (missing keys: the defaults). Why: tsig.json after a restart.
    fn from_json(saved: &Value) -> Settings {
        let defaults = Settings::default();
        let text_of = |key: &str, fallback: &str| saved[key].as_str().unwrap_or(fallback).to_string();
        let output_of = |key: &str, fallback: u8| saved[key].as_u64().filter(|number| (1..=2).contains(number)).map_or(fallback, |number| number as u8);
        Settings {
            player: text_of("player", &defaults.player),
            avgen: text_of("avgen", &defaults.avgen),
            avana: text_of("avana", &defaults.avana),
            avana_nmos: text_of("avana_nmos", &defaults.avana_nmos),
            tsg_output: output_of("tsg_output", defaults.tsg_output),
            pattern: saved["pattern"].as_str().filter(|pattern_id| catalog::pattern(pattern_id).is_some()).unwrap_or(&defaults.pattern).to_string(),
            ident: text_of("ident", ""),
            player_output: output_of("player_output", defaults.player_output),
            av_source: text_of("av_source", ""),
            av_source_label: text_of("av_source_label", ""),
        }
    }
    /// Gives the settings as JSON. Why: tsig.json.
    fn json(&self) -> Value {
        json!({"player": self.player, "avgen": self.avgen, "avana": self.avana, "avana_nmos": self.avana_nmos,
            "tsg_output": self.tsg_output, "pattern": self.pattern, "ident": self.ident, "player_output": self.player_output,
            "av_source": self.av_source, "av_source_label": self.av_source_label})
    }
}

/// The last replies of the functions. Why: GET answers from them at once; only the poll waits on the network.
#[derive(Default, Clone)]
struct Seen {
    outputs: Option<Vec<Value>>,
    library: Vec<Value>,
    generator: Option<Value>,
    generator_status: Option<Value>,
    measurement: Option<Value>,
    errors: [String; 3],
}

/// One function: where it answers, whether it answered the last poll, and what went wrong.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Link {
    pub url: String,
    pub online: bool,
    pub error: String,
}

/// The three functions. Why: the face greys out a module whose function does not answer.
#[derive(Serialize, Clone, Debug)]
pub struct Links {
    pub player: Link,
    pub avgen: Link,
    pub avana: Link,
}

/// X765 TSG.
#[derive(Serialize, Clone, Debug)]
pub struct Tsg {
    /// the player output it drives (1 …)
    pub output: u8,
    /// SPOG's pattern id
    pub pattern: String,
    pub label: String,
    /// the player draws this very pattern (false: its nearest SDR (Standard Dynamic Range) picture)
    pub exact: bool,
    pub ident: String,
    /// the output plays: the lamp (an IS-07 tally)
    pub on_air: bool,
    pub format: String,
    pub flow_id: String,
    pub flow_label: String,
}

/// One clip of the player's library.
#[derive(Serialize, Clone, Debug)]
pub struct Clip {
    pub id: String,
    pub name: String,
    pub kind: String,
}

/// X766 TEST PLAYER.
#[derive(Serialize, Clone, Debug)]
pub struct Player {
    pub output: u8,
    pub outputs: u8,
    pub format: String,
    pub audio_channels: u32,
    /// the library item it plays ("" = a pattern)
    pub clip: String,
    pub playing: bool,
    #[serde(rename = "loop")]
    pub looping: bool,
    pub transport: String,
    #[serde(rename = "remaining_s")]
    pub remaining_seconds: f64,
    pub flow_id: String,
    pub clips: Vec<Clip>,
}

/// X767 AV SYNC GENERATOR.
#[derive(Serialize, Clone, Debug)]
pub struct AvSyncGenerator {
    pub generate: bool,
    pub format: String,
    /// the trim of the audio against the video, milliseconds (−500 … +500): the orange OFFSET knob
    #[serde(rename = "offset_ms")]
    pub offset_milliseconds: f64,
    pub muted: bool,
    pub flow_id: String,
}

/// X768 AV SYNC ANALYZER.
#[derive(Serialize, Clone, Debug)]
pub struct AvSyncAnalyzer {
    /// the MXL video flow it analyzes ("" = none)
    pub source: String,
    pub source_label: String,
    /// audio − video in milliseconds (positive: the audio is late); null: no measurement
    #[serde(rename = "offset_ms")]
    pub offset_milliseconds: Option<f64>,
    /// the video's latency in milliseconds (null: no locked clock)
    #[serde(rename = "latency_ms")]
    pub latency_milliseconds: Option<f64>,
    /// pass / warn / fail / invalid / off
    pub grade: String,
    /// the PASS lamp (an IS-07 tally)
    pub pass: bool,
    pub sentence: String,
    pub input_state: String,
}

/// One pattern of the ring, for the face.
#[derive(Serialize, Clone, Debug)]
pub struct PatternReference {
    pub id: &'static str,
    pub label: &'static str,
    pub group: &'static str,
    pub screen: [&'static str; 2],
    pub exact: bool,
}

/// GET /api/tsig.
#[derive(Serialize, Clone, Debug)]
pub struct State {
    pub links: Links,
    pub tsg: Tsg,
    pub player: Player,
    pub avgen: AvSyncGenerator,
    pub avana: AvSyncAnalyzer,
    pub patterns: Vec<PatternReference>,
    pub formats: Vec<&'static str>,
    pub audio_channels: Vec<&'static str>,
    pub av_formats: Vec<&'static str>,
}

/// The TEST SIGNALS controller: its settings, the last replies and the HTTP agent.
///
/// Why a struct, not globals: each test makes its own, against its own mock functions. The plugin keeps one.
pub struct Tsig {
    settings: Mutex<Settings>,
    seen: Mutex<Seen>,
    agent: ureq::Agent,
    save: Option<PathBuf>,
    ticks: Mutex<u64>,
}

/// Locks a mutex; a poisoned lock still gives its value. Why: a panic in one thread must not stop the bucket.
fn lock<Guarded>(mutex: &Mutex<Guarded>) -> MutexGuard<'_, Guarded> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Gives a string field of `value` ("" when missing).
fn string_field(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_string()
}

impl Tsig {
    /// Makes the controller with settings `settings`; `save`: the file that keeps them (None: not kept).
    pub fn new(settings: Settings, save: Option<PathBuf>) -> Tsig {
        Tsig { settings: Mutex::new(settings), seen: Mutex::new(Seen::default()), agent: http::agent(), save, ticks: Mutex::new(0) }
    }
    /// Makes the controller from tsig.json at `path` (missing: the defaults). Why: the plugin, at start.
    pub fn load(path: PathBuf) -> Tsig {
        let saved = std::fs::read_to_string(&path).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()).unwrap_or(Value::Null);
        Tsig::new(Settings::from_json(&saved), Some(path))
    }
    /// Gives a copy of the settings.
    pub fn settings(&self) -> Settings {
        lock(&self.settings).clone()
    }
    fn keep(&self) {
        if let Some(path) = &self.save {
            let _ = std::fs::write(path, self.settings().json().to_string());
        }
    }

    /// Reads every function once: the player's outputs (and its library each 10th time), the generator and the
    /// analyzer's measurement. Why: the poll thread calls it each second; the tests call it directly.
    pub fn refresh(&self) {
        let settings = self.settings();
        let tick = {
            let mut ticks = lock(&self.ticks);
            *ticks += 1;
            *ticks
        };
        let agent = &self.agent;
        let outputs = http::get(agent, &settings.player, "/api/v1/outputs");
        let library = if tick % 10 == 1 { Some(http::get(agent, &settings.player, "/api/v1/library")) } else { None };
        let generator = http::get(agent, &settings.avgen, "/api/v1/generator");
        let generator_status = generator.as_ref().ok().and_then(|_| http::get(agent, &settings.avgen, "/api/v1/status").ok());
        let measurement = http::get(agent, &settings.avana, "/api/v1/measurement");
        let mut seen = lock(&self.seen);
        seen.errors[0] = outputs.as_ref().err().cloned().unwrap_or_default();
        seen.outputs = outputs.ok().and_then(|answer| answer.as_array().cloned());
        if let Some(Ok(library_answer)) = library {
            seen.library = library_answer.as_array().cloned().or_else(|| library_answer["items"].as_array().cloned()).unwrap_or_default();
        }
        seen.errors[1] = generator.as_ref().err().cloned().unwrap_or_default();
        seen.generator = generator.ok();
        seen.generator_status = generator_status;
        seen.errors[2] = measurement.as_ref().err().cloned().unwrap_or_default();
        seen.measurement = measurement.ok();
    }

    /// Gives the state for GET /api/tsig. Why: the face, IS-12 and IS-07 read it.
    pub fn status(&self) -> State {
        let settings = self.settings();
        let seen = lock(&self.seen).clone();
        let outputs = seen.outputs.clone().unwrap_or_default();
        let output_of = |number: u8| outputs.get(number as usize - 1).cloned().unwrap_or(Value::Null);
        let pattern = catalog::pattern(&settings.pattern).unwrap_or(&catalog::PATTERNS[1]);
        let tsg_output = output_of(settings.tsg_output);
        let playing = |output: &Value| output["transport"] == "play";
        let tsg = Tsg {
            output: settings.tsg_output,
            pattern: pattern.id.into(),
            label: pattern.label.into(),
            exact: pattern.exact,
            ident: settings.ident.clone(),
            on_air: playing(&tsg_output) && is_true_or_missing(&tsg_output, "master_video"),
            format: string_field(&tsg_output, "format"),
            flow_id: string_field(&tsg_output, "video_flow_id"),
            flow_label: string_field(&tsg_output, "label"),
        };
        let player_output = output_of(settings.player_output);
        let clip = player_output["source"]["item_id"].as_str().or_else(|| player_output["source"]["item"].as_str()).unwrap_or_default().to_string();
        let player = Player {
            output: settings.player_output,
            outputs: outputs.len().max(2) as u8,
            format: string_field(&player_output, "format"),
            audio_channels: player_output["audio_channels"].as_u64().unwrap_or(0) as u32,
            clip,
            playing: playing(&player_output),
            looping: player_output["loop"].as_bool().unwrap_or(false),
            transport: string_field(&player_output, "transport"),
            remaining_seconds: player_output["remaining_s"].as_f64().unwrap_or(0.0),
            flow_id: string_field(&player_output, "video_flow_id"),
            clips: seen.library.iter().map(|item| Clip { id: string_field(item, "id"), name: string_field(item, "name"), kind: string_field(item, "type") }).collect(),
        };
        let generator = seen.generator.clone().unwrap_or(Value::Null);
        let avgen = AvSyncGenerator {
            generate: seen.generator.is_some() && !generator["stopped"].as_bool().unwrap_or(true),
            format: seen.generator_status.as_ref().and_then(running_format).unwrap_or_else(|| string_field(&generator, "format")),
            offset_milliseconds: generator["offset_ms"].as_f64().unwrap_or(0.0),
            muted: generator["muted"].as_bool().unwrap_or(false),
            flow_id: seen.generator_status.as_ref().map(|status| string_field(status, "video_flow")).unwrap_or_default(),
        };
        let measurement = seen.measurement.clone().unwrap_or(Value::Null);
        let grade = if seen.measurement.is_none() { "off".to_string() } else { measurement["grade"].as_str().unwrap_or("invalid").to_string() };
        let avana = AvSyncAnalyzer {
            source: settings.av_source.clone(),
            source_label: settings.av_source_label.clone(),
            offset_milliseconds: measurement["offset_ms"].as_f64().or_else(|| measurement["av_sync_ms"].as_f64()),
            latency_milliseconds: measurement["video_latency_ms"].as_f64(),
            pass: grade == "pass",
            grade,
            sentence: string_field(&measurement, "sentence"),
            input_state: string_field(&measurement, "input_state"),
        };
        let link = |url: &str, online: bool, error: &str| Link { url: url.into(), online, error: error.into() };
        State {
            links: Links {
                player: link(&settings.player, seen.outputs.is_some(), &seen.errors[0]),
                avgen: link(&settings.avgen, seen.generator.is_some(), &seen.errors[1]),
                avana: link(&settings.avana, seen.measurement.is_some(), &seen.errors[2]),
            },
            tsg,
            player,
            avgen,
            avana,
            patterns: catalog::PATTERNS.iter().map(|pattern| PatternReference { id: pattern.id, label: pattern.label, group: pattern.group, screen: pattern.screen, exact: pattern.exact }).collect(),
            formats: catalog::FORMATS.to_vec(),
            audio_channels: catalog::AUDIO_CHANNELS.to_vec(),
            av_formats: catalog::AV_FORMATS.to_vec(),
        }
    }

    /// Gives the state as JSON. Why: GET /api/tsig and the parameters' pointers.
    pub fn status_json(&self) -> Value {
        serde_json::to_value(self.status()).unwrap_or(Value::Null)
    }

    /// Applies POST /api/tsig. `scan` gives the Tap's MXL domain scan (for the analyzer's source). Then it reads the
    /// functions again and gives the new state. Errors: what the function said, or the field that is wrong.
    ///
    /// Why: each key of the face and each IS-12 set comes here. The whole body is read before anything is sent.
    pub fn post(&self, body: &Map<String, Value>, scan: &dyn Fn() -> Value) -> Result<Value, String> {
        let changes = parse(body)?;
        for change in changes {
            self.apply(change, scan)?;
        }
        self.keep();
        self.refresh();
        Ok(self.status_json())
    }

    /// Sends one change to its function. Why: `post` calls it for each change of the body.
    fn apply(&self, change: Change, scan: &dyn Fn() -> Value) -> Result<(), String> {
        let settings = self.settings();
        let agent = &self.agent;
        let output_path = |number: u8| format!("/api/v1/outputs/{}", number - 1);
        match change {
            Change::TsgOutput(number) => lock(&self.settings).tsg_output = number,
            Change::PlayerOutput(number) => lock(&self.settings).player_output = number,
            Change::Pattern(id) => {
                let pattern = catalog::pattern(&id).ok_or_else(|| format!("tsg.pattern is one of {}", catalog::pattern_ids().join(", ")))?;
                self.name_output(settings.tsg_output, &format!("WBS TSG {}", settings.tsg_output))?;
                let body = json!({"type": "pattern", "pattern": pattern.player, "pluge": false, "audio": "sine", "frequency": 1000, "level_dbfs": -18});
                http::call(agent, "PUT", &settings.player, &format!("{}/source", output_path(settings.tsg_output)), Some(&body))?;
                lock(&self.settings).pattern = id;
            }
            Change::Ident(text) => {
                let texts = if text.is_empty() { json!([]) } else { json!([{"text": text, "anchor": "bc", "box": true}]) };
                http::call(agent, "PATCH", &settings.player, &format!("{}/burnin", output_path(settings.tsg_output)), Some(&json!({"texts": texts})))?;
                lock(&self.settings).ident = text;
            }
            Change::OnAir(on) => self.transport(settings.tsg_output, on)?,
            Change::Format(format) => {
                http::call(agent, "PATCH", &settings.player, &output_path(settings.player_output), Some(&json!({"format": format})))?;
            }
            Change::AudioChannels(number) => {
                http::call(agent, "PATCH", &settings.player, &output_path(settings.player_output), Some(&json!({"audio_channels": number})))?;
            }
            Change::Clip(id) => {
                let kind = lock(&self.seen).library.iter().find(|item| item["id"].as_str() == Some(&id)).map(|item| string_field(item, "type")).unwrap_or_default();
                let source_type = if kind == "still" { "still" } else { "video" };
                self.name_output(settings.player_output, &format!("WBS PLAYER {}", settings.player_output))?;
                http::call(agent, "PUT", &settings.player, &format!("{}/source", output_path(settings.player_output)), Some(&json!({"type": source_type, "item_id": id})))?;
            }
            Change::Play(on) => self.transport(settings.player_output, on)?,
            Change::Loop(on) => {
                http::call(agent, "PATCH", &settings.player, &output_path(settings.player_output), Some(&json!({"loop": on})))?;
            }
            Change::Generate(on) => {
                http::call(agent, "POST", &settings.avgen, if on { "/api/v1/generator/start" } else { "/api/v1/generator/stop" }, None)?;
            }
            Change::AvOffset(milliseconds) => {
                http::call(agent, "PATCH", &settings.avgen, "/api/v1/generator", Some(&json!({"offset_ms": milliseconds})))?;
            }
            Change::Mute(on) => {
                http::call(agent, "PATCH", &settings.avgen, "/api/v1/generator", Some(&json!({"muted": on})))?;
            }
            Change::Source(flow) => {
                if flow.is_empty() {
                    let mut settings_guard = lock(&self.settings);
                    settings_guard.av_source.clear();
                    settings_guard.av_source_label.clear();
                    return Ok(());
                }
                let (domain, label, audio) = http::find_flow(&scan(), &flow).ok_or_else(|| format!("avana.source: {flow} is in no MXL domain of this Tap"))?;
                let receiver = http::receiver_id(agent, &settings.avana_nmos, "AVSync In Video", "video")?;
                http::connect_mxl(agent, &settings.avana_nmos, &receiver, &domain, &flow)?;
                if let Some(audio_flow) = audio {
                    let receiver = http::receiver_id(agent, &settings.avana_nmos, "AVSync In Audio", "audio")?;
                    http::connect_mxl(agent, &settings.avana_nmos, &receiver, &domain, &audio_flow)?;
                }
                let mut settings_guard = lock(&self.settings);
                settings_guard.av_source = flow;
                settings_guard.av_source_label = label;
            }
            Change::Urls(urls) => {
                let mut settings_guard = lock(&self.settings);
                for (key, url) in urls {
                    match key.as_str() {
                        "player" => settings_guard.player = url,
                        "avgen" => settings_guard.avgen = url,
                        "avana" => settings_guard.avana = url,
                        "avana_nmos" => settings_guard.avana_nmos = url,
                        _ => {}
                    }
                }
            }
        }
        Ok(())
    }

    /// Plays or stops player output `output`. Why: ON AIR of the TSG, PLAY of the TEST PLAYER.
    fn transport(&self, output: u8, on: bool) -> Result<(), String> {
        let settings = self.settings();
        http::call(&self.agent, "POST", &settings.player, &format!("/api/v1/outputs/{}/transport", output - 1), Some(&json!({"action": if on { "play" } else { "stop" }})))?;
        Ok(())
    }

    /// Names player output `output` `label` (its MXL flow label), when it has another name. A label keeps the flow id.
    /// Why: the POOL MANAGER and the MXL EXPLORER show the flow by this name.
    fn name_output(&self, output: u8, label: &str) -> Result<(), String> {
        let have = lock(&self.seen).outputs.as_ref().and_then(|outputs| outputs.get(output as usize - 1).map(|entry| string_field(entry, "label")));
        if have.as_deref() == Some(label) {
            return Ok(());
        }
        let settings = self.settings();
        http::call(&self.agent, "PATCH", &settings.player, &format!("/api/v1/outputs/{}", output - 1), Some(&json!({"label": label})))?;
        Ok(())
    }

    /// Gives the four modules as devices, with the flows their functions write. Why: GET /api/plugins, NMOS, the
    /// signal path.
    pub fn devices(&self) -> Vec<wbs_plugin::Device> {
        let state = self.status();
        let device = |id: String, label: &str, kind: &str, on: bool, flow: &str, reads: Vec<String>, anchor: &str, extra: Value| wbs_plugin::Device {
            id,
            label: label.into(),
            kind: kind.into(),
            on,
            writes: if flow.is_empty() { vec![] } else { vec![flow.to_string()] },
            reads,
            endpoints: vec![format!("/api/tsig#{anchor}")],
            extra,
        };
        vec![
            device(format!("wbs-tsg-{}", state.tsg.output), "X765 TSG", "video-generator", state.tsg.on_air, &state.tsg.flow_id, vec![], "tsg", json!({"pattern": state.tsg.pattern, "function": "mxl-test-player"})),
            device(format!("wbs-vgen-player-{}", state.player.output), "X766 TEST PLAYER", "video-player", state.player.playing, &state.player.flow_id, vec![], "player", json!({"clip": state.player.clip, "function": "mxl-test-player"})),
            device("wbs-vgen-avsync".into(), "X767 AV SYNC GENERATOR", "video-generator", state.avgen.generate, &state.avgen.flow_id, vec![], "avgen", json!({"function": "mxl-avsync"})),
            device("x768-avsync-analyzer".into(), "X768 AV SYNC ANALYZER", "analyzer", !state.avana.source.is_empty(), "", if state.avana.source.is_empty() { vec![] } else { vec![state.avana.source.clone()] }, "avana", json!({"grade": state.avana.grade, "function": "mxl-avsync"})),
        ]
    }
}

/// Gives the raster the generator writes now ("1080p50", "1080i25"), from its status.
fn running_format(status: &Value) -> Option<String> {
    let height = status["height"].as_u64()?;
    let rate = status["video_rate_fps"].as_f64()?;
    let scan = if status["interlaced"].as_bool() == Some(true) { "i" } else { "p" };
    let rate = if rate.fract() == 0.0 { format!("{rate:.0}") } else { format!("{rate:.2}") };
    Some(format!("{height}{scan}{rate}"))
}

/// Tells if `output[key]` is true (missing: true, as the functions default their senders on).
fn is_true_or_missing(output: &Value, key: &str) -> bool {
    output[key].as_bool().unwrap_or(true)
}

/// One change of a POST body.
#[derive(Debug, PartialEq)]
enum Change {
    TsgOutput(u8),
    Pattern(String),
    Ident(String),
    OnAir(bool),
    PlayerOutput(u8),
    Format(String),
    AudioChannels(u32),
    Clip(String),
    Play(bool),
    Loop(bool),
    Generate(bool),
    AvOffset(f64),
    Mute(bool),
    Source(String),
    Urls(Vec<(String, String)>),
}

/// Reads a boolean as the Tap does (true, 1, "on", "true"). Why: IS-12 and LOGIC send any of them.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().unwrap_or(0.0) != 0.0,
        Value::String(text) => matches!(text.to_lowercase().as_str(), "1" | "true" | "on" | "yes"),
        _ => false,
    }
}

/// Reads a number or a number in text. Why: the IS-12 enums send text ("16").
fn number_of(value: &Value) -> Option<f64> {
    value.as_f64().or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
}

/// Reads the whole POST body into its changes, in order, before anything is sent. Errors: the field that is wrong.
fn parse(body: &Map<String, Value>) -> Result<Vec<Change>, String> {
    let mut changes = Vec::new();
    let output = |value: &Value, key: &str| number_of(value).filter(|number| *number == 1.0 || *number == 2.0).map(|number| number as u8).ok_or(format!("{key}.output is 1 or 2"));
    let text = |value: &Value, key: &str| value.as_str().map(String::from).ok_or(format!("{key} wants text"));
    let pick = |value: &Value, key: &str, list: &[&str]| -> Result<String, String> {
        let picked = value.as_str().map(String::from).unwrap_or_else(|| value.to_string());
        if list.contains(&picked.as_str()) { Ok(picked) } else { Err(format!("{key} is one of {}", list.join(", "))) }
    };
    if let Some(section) = body.get("tsg").and_then(|value| value.as_object()) {
        for (key, value) in section {
            changes.push(match key.as_str() {
                "output" => Change::TsgOutput(output(value, "tsg")?),
                "pattern" => Change::Pattern(pick(value, "tsg.pattern", &catalog::pattern_ids())?),
                "ident" => Change::Ident(text(value, "tsg.ident")?.to_uppercase().chars().take(32).collect()),
                "on_air" => Change::OnAir(truthy(value)),
                _ => return Err(format!("tsg.{key} is not a control")),
            });
        }
    }
    if let Some(section) = body.get("player").and_then(|value| value.as_object()) {
        for (key, value) in section {
            changes.push(match key.as_str() {
                "output" => Change::PlayerOutput(output(value, "player")?),
                "format" => Change::Format(pick(value, "player.format", &catalog::FORMATS)?),
                "audio_channels" => Change::AudioChannels(pick(value, "player.audio_channels", &catalog::AUDIO_CHANNELS)?.parse().unwrap_or(2)),
                "clip" => Change::Clip(text(value, "player.clip")?),
                "play" => Change::Play(truthy(value)),
                "loop" => Change::Loop(truthy(value)),
                _ => return Err(format!("player.{key} is not a control")),
            });
        }
    }
    if let Some(section) = body.get("avgen").and_then(|value| value.as_object()) {
        for (key, value) in section {
            changes.push(match key.as_str() {
                "generate" => Change::Generate(truthy(value)),
                "offset_ms" => Change::AvOffset(number_of(value).filter(|number| (-500.0..=500.0).contains(number)).ok_or("avgen.offset_ms is −500 … 500")?),
                "muted" => Change::Mute(truthy(value)),
                // mxl-avsync 2.2 takes AVSYNC_VIDEO_FORMAT at run time but keeps its raster: refuse, do not pretend.
                "format" => return Err("avgen.format is fixed when the generator's container starts (AVSYNC_VIDEO_FORMAT)".into()),
                _ => return Err(format!("avgen.{key} is not a control")),
            });
        }
    }
    if let Some(section) = body.get("avana").and_then(|value| value.as_object()) {
        for (key, value) in section {
            changes.push(match key.as_str() {
                // the pickers write a flow as "mxl:<id>" (pool-manager.ts idOf)
                "source" => Change::Source(text(value, "avana.source")?.trim_start_matches("rxs:").trim_start_matches("mxl:").to_string()),
                _ => return Err(format!("avana.{key} is not a control")),
            });
        }
    }
    if let Some(urls) = body.get("urls").and_then(|value| value.as_object()) {
        let mut list = Vec::new();
        for (key, value) in urls {
            let url = text(value, &format!("urls.{key}"))?;
            if !url.starts_with("http://") && !url.starts_with("https://") {
                return Err(format!("urls.{key} is an http:// address"));
            }
            list.push((key.clone(), url));
        }
        changes.push(Change::Urls(list));
    }
    if changes.is_empty() {
        return Err("the body names no control (tsg, player, avgen, avana, urls)".into());
    }
    Ok(changes)
}
