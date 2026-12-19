// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! TEST SIGNALS: known video for lining up, as control (XTM #201, MXL VIDEO set #185). The XTM shows it as the
//! MXL VIDEO ▸ TEST SIGNALS bucket, in the MXL look only.
//!
//! Four modules, each a set of IS-12 parameters of this plugin (`tsig`), each driving an MXL function in its own
//! container over HTTP. The Tap never links their code and never draws their picture.
//!
//!   X765 TSG                 mxl-test-player output 1: pattern ring (SPOG's catalogue names), IDENT burn-in, ON AIR
//!   X766 TEST PLAYER         mxl-test-player output 1 / 2: FORMAT, AUDIO CH, CLIP (its library), PLAY, LOOP
//!   X767 AV SYNC GENERATOR   mxl-avsync (role generator): GENERATE, FORMAT, OFFSET (orange, ms), MUTE
//!   X768 AV SYNC ANALYZER    mxl-avsync (role analyzer): ANALYZE source (an MXL video flow, by NMOS IS-05), OFFSET
//!                            and LATENCY in ms, PASS / WARN / FAIL
//!
//! The video they make is the functions' own MXL flows (UUIDs the functions work out from their NMOS seed; they
//! cannot be named). The POOL MANAGER finds them as video by their media type. The Tap names the outputs it drives
//! (the flow label `WBS TSG 1`, `WBS PLAYER 2`) and lists them as devices `wbs-tsg-1`, `wbs-vgen-player-2`,
//! `wbs-vgen-avsync`, so that the pool's V grouping (ids ^wbs-(video|vid|tsg|vgen|…)-) holds them by id as well.
//!
//! The Tap's audio test signals (the Ward-Beck Test Signals domain, apps/mxl, Generators) stay as they are: this
//! crate makes no signal of its own and duplicates none of them.
//!
//! API:
//! - GET  /api/tsig  the state (types: `State`); the functions are read by a poll each second, not by the GET
//! - POST /api/tsig  {"tsg": {"pattern": "ebubars" | "ident": "CAM 1" | "on_air": true | "output": 1}}
//!   {"player": {"output": 2 | "format": "1080p50" | "audio_channels": 16 | "clip": "<id>" |
//!   "play": true | "loop": true}}
//!   {"avgen": {"generate": true | "format": "1080p50" | "offset_ms": 0 | "muted": false}}
//!   {"avana": {"source": "<MXL video flow id>"}}
//!   {"urls": {"player": "http://…", "avgen": …, "avana": …, "avana_nmos": …}}

mod catalog;
pub mod http;
mod plugin;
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
pub struct Cfg {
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

impl Default for Cfg {
    /// The ports of the install's Compose file (INTEGRATION.md): each function its own WEB_PORT.
    fn default() -> Cfg {
        Cfg {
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

impl Cfg {
    /// Reads the settings from JSON (missing keys: the defaults). Why: tsig.json after a restart.
    fn from_json(v: &Value) -> Cfg {
        let d = Cfg::default();
        let s = |k: &str, def: &str| v[k].as_str().unwrap_or(def).to_string();
        let out = |k: &str, def: u8| v[k].as_u64().filter(|n| (1..=2).contains(n)).map_or(def, |n| n as u8);
        Cfg {
            player: s("player", &d.player),
            avgen: s("avgen", &d.avgen),
            avana: s("avana", &d.avana),
            avana_nmos: s("avana_nmos", &d.avana_nmos),
            tsg_output: out("tsg_output", d.tsg_output),
            pattern: v["pattern"].as_str().filter(|p| catalog::pattern(p).is_some()).unwrap_or(&d.pattern).to_string(),
            ident: s("ident", ""),
            player_output: out("player_output", d.player_output),
            av_source: s("av_source", ""),
            av_source_label: s("av_source_label", ""),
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
    gen_status: Option<Value>,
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
    /// the player draws this very pattern (false: its nearest SDR picture)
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
    pub remaining_s: f64,
    pub flow_id: String,
    pub clips: Vec<Clip>,
}

/// X767 AV SYNC GENERATOR.
#[derive(Serialize, Clone, Debug)]
pub struct AvGen {
    pub generate: bool,
    pub format: String,
    /// the trim of the audio against the video, ms (−500 … +500): the orange OFFSET knob
    pub offset_ms: f64,
    pub muted: bool,
    pub flow_id: String,
}

/// X768 AV SYNC ANALYZER.
#[derive(Serialize, Clone, Debug)]
pub struct AvAna {
    /// the MXL video flow it analyzes ("" = none)
    pub source: String,
    pub source_label: String,
    /// audio − video in ms (positive: the audio is late); null: no measurement
    pub offset_ms: Option<f64>,
    /// the video's latency in ms (null: no locked clock)
    pub latency_ms: Option<f64>,
    /// pass / warn / fail / invalid / off
    pub grade: String,
    /// the PASS lamp (an IS-07 tally)
    pub pass: bool,
    pub sentence: String,
    pub input_state: String,
}

/// One pattern of the ring, for the face.
#[derive(Serialize, Clone, Debug)]
pub struct PatternRef {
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
    pub avgen: AvGen,
    pub avana: AvAna,
    pub patterns: Vec<PatternRef>,
    pub formats: Vec<&'static str>,
    pub audio_channels: Vec<&'static str>,
    pub av_formats: Vec<&'static str>,
}

/// The TEST SIGNALS controller: its settings, the last replies and the HTTP agent.
///
/// Why a struct, not globals: each test makes its own, against its own mock functions. The plugin keeps one.
pub struct Tsig {
    cfg: Mutex<Cfg>,
    seen: Mutex<Seen>,
    agent: ureq::Agent,
    save: Option<PathBuf>,
    ticks: Mutex<u64>,
}

/// Locks a mutex; a poisoned lock still gives its value. Why: a panic in one thread must not stop the bucket.
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Gives a string field of `v` ("" when missing).
fn s(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or_default().to_string()
}

impl Tsig {
    /// Makes the controller with settings `cfg`; `save`: the file that keeps them (None: not kept).
    pub fn new(cfg: Cfg, save: Option<PathBuf>) -> Tsig {
        Tsig { cfg: Mutex::new(cfg), seen: Mutex::new(Seen::default()), agent: http::agent(), save, ticks: Mutex::new(0) }
    }
    /// Makes the controller from tsig.json at `path` (missing: the defaults). Why: the plugin, at start.
    pub fn load(path: PathBuf) -> Tsig {
        let v = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or(Value::Null);
        Tsig::new(Cfg::from_json(&v), Some(path))
    }
    /// Gives a copy of the settings.
    pub fn cfg(&self) -> Cfg {
        lock(&self.cfg).clone()
    }
    fn keep(&self) {
        if let Some(p) = &self.save {
            let _ = std::fs::write(p, self.cfg().json().to_string());
        }
    }

    /// Reads every function once: the player's outputs (and its library each 10th time), the generator and the
    /// analyzer's measurement. Why: the poll thread calls it each second; the tests call it directly.
    pub fn refresh(&self) {
        let c = self.cfg();
        let n = {
            let mut t = lock(&self.ticks);
            *t += 1;
            *t
        };
        let a = &self.agent;
        let outputs = http::get(a, &c.player, "/api/v1/outputs");
        let library = if n % 10 == 1 { Some(http::get(a, &c.player, "/api/v1/library")) } else { None };
        let generator = http::get(a, &c.avgen, "/api/v1/generator");
        let gen_status = generator.as_ref().ok().and_then(|_| http::get(a, &c.avgen, "/api/v1/status").ok());
        let measurement = http::get(a, &c.avana, "/api/v1/measurement");
        let mut s = lock(&self.seen);
        s.errors[0] = outputs.as_ref().err().cloned().unwrap_or_default();
        s.outputs = outputs.ok().and_then(|v| v.as_array().cloned());
        if let Some(Ok(l)) = library {
            s.library = l.as_array().cloned().or_else(|| l["items"].as_array().cloned()).unwrap_or_default();
        }
        s.errors[1] = generator.as_ref().err().cloned().unwrap_or_default();
        s.generator = generator.ok();
        s.gen_status = gen_status;
        s.errors[2] = measurement.as_ref().err().cloned().unwrap_or_default();
        s.measurement = measurement.ok();
    }

    /// Gives the state for GET /api/tsig. Why: the face, IS-12 and IS-07 read it.
    pub fn status(&self) -> State {
        let c = self.cfg();
        let seen = lock(&self.seen).clone();
        let outs = seen.outputs.clone().unwrap_or_default();
        let out = |n: u8| outs.get(n as usize - 1).cloned().unwrap_or(Value::Null);
        let p = catalog::pattern(&c.pattern).unwrap_or(&catalog::PATTERNS[1]);
        let t = out(c.tsg_output);
        let playing = |o: &Value| o["transport"] == "play";
        let tsg = Tsg {
            output: c.tsg_output,
            pattern: p.id.into(),
            label: p.label.into(),
            exact: p.exact,
            ident: c.ident.clone(),
            on_air: playing(&t) && o_true(&t, "master_video"),
            format: s(&t, "format"),
            flow_id: s(&t, "video_flow_id"),
            flow_label: s(&t, "label"),
        };
        let o = out(c.player_output);
        let clip = o["source"]["item_id"].as_str().or_else(|| o["source"]["item"].as_str()).unwrap_or_default().to_string();
        let player = Player {
            output: c.player_output,
            outputs: outs.len().max(2) as u8,
            format: s(&o, "format"),
            audio_channels: o["audio_channels"].as_u64().unwrap_or(0) as u32,
            clip,
            playing: playing(&o),
            looping: o["loop"].as_bool().unwrap_or(false),
            transport: s(&o, "transport"),
            remaining_s: o["remaining_s"].as_f64().unwrap_or(0.0),
            flow_id: s(&o, "video_flow_id"),
            clips: seen.library.iter().map(|i| Clip { id: s(i, "id"), name: s(i, "name"), kind: s(i, "type") }).collect(),
        };
        let g = seen.generator.clone().unwrap_or(Value::Null);
        let avgen = AvGen {
            generate: seen.generator.is_some() && !g["stopped"].as_bool().unwrap_or(true),
            format: s(&g, "format"),
            offset_ms: g["offset_ms"].as_f64().unwrap_or(0.0),
            muted: g["muted"].as_bool().unwrap_or(false),
            flow_id: seen.gen_status.as_ref().map(|v| s(v, "video_flow")).unwrap_or_default(),
        };
        let m = seen.measurement.clone().unwrap_or(Value::Null);
        let grade = if seen.measurement.is_none() { "off".to_string() } else { m["grade"].as_str().unwrap_or("invalid").to_string() };
        let avana = AvAna {
            source: c.av_source.clone(),
            source_label: c.av_source_label.clone(),
            offset_ms: m["offset_ms"].as_f64().or_else(|| m["av_sync_ms"].as_f64()),
            latency_ms: m["video_latency_ms"].as_f64(),
            pass: grade == "pass",
            grade,
            sentence: s(&m, "sentence"),
            input_state: s(&m, "input_state"),
        };
        let link = |url: &str, online: bool, e: &str| Link { url: url.into(), online, error: e.into() };
        State {
            links: Links {
                player: link(&c.player, seen.outputs.is_some(), &seen.errors[0]),
                avgen: link(&c.avgen, seen.generator.is_some(), &seen.errors[1]),
                avana: link(&c.avana, seen.measurement.is_some(), &seen.errors[2]),
            },
            tsg,
            player,
            avgen,
            avana,
            patterns: catalog::PATTERNS.iter().map(|p| PatternRef { id: p.id, label: p.label, group: p.group, screen: p.screen, exact: p.exact }).collect(),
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
    pub fn post(&self, d: &Map<String, Value>, scan: &dyn Fn() -> Value) -> Result<Value, String> {
        let ops = parse(d)?;
        for op in ops {
            self.apply(op, scan)?;
        }
        self.keep();
        self.refresh();
        Ok(self.status_json())
    }

    /// Sends one change to its function. Why: `post` calls it for each change of the body.
    fn apply(&self, op: Op, scan: &dyn Fn() -> Value) -> Result<(), String> {
        let c = self.cfg();
        let a = &self.agent;
        let outp = |n: u8| format!("/api/v1/outputs/{}", n - 1);
        match op {
            Op::TsgOutput(n) => lock(&self.cfg).tsg_output = n,
            Op::PlayerOutput(n) => lock(&self.cfg).player_output = n,
            Op::Pattern(id) => {
                let p = catalog::pattern(&id).ok_or_else(|| format!("tsg.pattern is one of {}", catalog::pattern_ids().join(", ")))?;
                self.name_output(c.tsg_output, &format!("WBS TSG {}", c.tsg_output))?;
                let body = json!({"type": "pattern", "pattern": p.player, "pluge": false, "audio": "sine", "frequency": 1000, "level_dbfs": -18});
                http::call(a, "PUT", &c.player, &format!("{}/source", outp(c.tsg_output)), Some(&body))?;
                lock(&self.cfg).pattern = id;
            }
            Op::Ident(text) => {
                let texts = if text.is_empty() { json!([]) } else { json!([{"text": text, "anchor": "bc", "box": true}]) };
                http::call(a, "PATCH", &c.player, &format!("{}/burnin", outp(c.tsg_output)), Some(&json!({"texts": texts})))?;
                lock(&self.cfg).ident = text;
            }
            Op::OnAir(on) => self.transport(c.tsg_output, on)?,
            Op::Format(f) => {
                http::call(a, "PATCH", &c.player, &outp(c.player_output), Some(&json!({"format": f})))?;
            }
            Op::AudioChannels(n) => {
                http::call(a, "PATCH", &c.player, &outp(c.player_output), Some(&json!({"audio_channels": n})))?;
            }
            Op::Clip(id) => {
                let kind = lock(&self.seen).library.iter().find(|i| i["id"].as_str() == Some(&id)).map(|i| s(i, "type")).unwrap_or_default();
                let ty = if kind == "still" { "still" } else { "video" };
                self.name_output(c.player_output, &format!("WBS PLAYER {}", c.player_output))?;
                http::call(a, "PUT", &c.player, &format!("{}/source", outp(c.player_output)), Some(&json!({"type": ty, "item_id": id})))?;
            }
            Op::Play(on) => self.transport(c.player_output, on)?,
            Op::Loop(on) => {
                http::call(a, "PATCH", &c.player, &outp(c.player_output), Some(&json!({"loop": on})))?;
            }
            Op::Generate(on) => {
                http::call(a, "POST", &c.avgen, if on { "/api/v1/generator/start" } else { "/api/v1/generator/stop" }, None)?;
            }
            Op::AvOffset(ms) => {
                http::call(a, "PATCH", &c.avgen, "/api/v1/generator", Some(&json!({"offset_ms": ms})))?;
            }
            Op::Mute(on) => {
                http::call(a, "PATCH", &c.avgen, "/api/v1/generator", Some(&json!({"muted": on})))?;
            }
            Op::AvFormat(f) => {
                http::call(a, "PUT", &c.avgen, "/api/v1/config", Some(&json!({"AVSYNC_VIDEO_FORMAT": f})))?;
            }
            Op::Source(flow) => {
                if flow.is_empty() {
                    let mut k = lock(&self.cfg);
                    k.av_source.clear();
                    k.av_source_label.clear();
                    return Ok(());
                }
                let (domain, label, audio) = http::find_flow(&scan(), &flow).ok_or_else(|| format!("avana.source: {flow} is in no MXL domain of this Tap"))?;
                let rx = http::receiver_id(a, &c.avana_nmos, "AVSync In Video", "video")?;
                http::connect_mxl(a, &c.avana_nmos, &rx, &domain, &flow)?;
                if let Some(au) = audio {
                    let rx = http::receiver_id(a, &c.avana_nmos, "AVSync In Audio", "audio")?;
                    http::connect_mxl(a, &c.avana_nmos, &rx, &domain, &au)?;
                }
                let mut k = lock(&self.cfg);
                k.av_source = flow;
                k.av_source_label = label;
            }
            Op::Urls(u) => {
                let mut k = lock(&self.cfg);
                for (key, v) in u {
                    match key.as_str() {
                        "player" => k.player = v,
                        "avgen" => k.avgen = v,
                        "avana" => k.avana = v,
                        "avana_nmos" => k.avana_nmos = v,
                        _ => {}
                    }
                }
            }
        }
        Ok(())
    }

    /// Plays or stops player output `n`. Why: ON AIR of the TSG, PLAY of the TEST PLAYER.
    fn transport(&self, n: u8, on: bool) -> Result<(), String> {
        let c = self.cfg();
        http::call(&self.agent, "POST", &c.player, &format!("/api/v1/outputs/{}/transport", n - 1), Some(&json!({"action": if on { "play" } else { "stop" }})))?;
        Ok(())
    }

    /// Names player output `n` `label` (its MXL flow label), when it has another name. A label keeps the flow id.
    /// Why: the POOL MANAGER and the MXL EXPLORER show the flow by this name.
    fn name_output(&self, n: u8, label: &str) -> Result<(), String> {
        let have = lock(&self.seen).outputs.as_ref().and_then(|o| o.get(n as usize - 1).map(|x| s(x, "label")));
        if have.as_deref() == Some(label) {
            return Ok(());
        }
        let c = self.cfg();
        http::call(&self.agent, "PATCH", &c.player, &format!("/api/v1/outputs/{}", n - 1), Some(&json!({"label": label})))?;
        Ok(())
    }

    /// Gives the four modules as devices, with the flows their functions write. Why: GET /api/plugins, NMOS, the
    /// signal path.
    pub fn devices(&self) -> Vec<wbs_plugin::Device> {
        let st = self.status();
        let dev = |id: String, label: &str, kind: &str, on: bool, flow: &str, reads: Vec<String>, ep: &str, extra: Value| wbs_plugin::Device {
            id,
            label: label.into(),
            kind: kind.into(),
            on,
            writes: if flow.is_empty() { vec![] } else { vec![flow.to_string()] },
            reads,
            endpoints: vec![format!("/api/tsig#{ep}")],
            extra,
        };
        vec![
            dev(format!("wbs-tsg-{}", st.tsg.output), "X765 TSG", "video-generator", st.tsg.on_air, &st.tsg.flow_id, vec![], "tsg", json!({"pattern": st.tsg.pattern, "function": "mxl-test-player"})),
            dev(format!("wbs-vgen-player-{}", st.player.output), "X766 TEST PLAYER", "video-player", st.player.playing, &st.player.flow_id, vec![], "player", json!({"clip": st.player.clip, "function": "mxl-test-player"})),
            dev("wbs-vgen-avsync".into(), "X767 AV SYNC GENERATOR", "video-generator", st.avgen.generate, &st.avgen.flow_id, vec![], "avgen", json!({"function": "mxl-avsync"})),
            dev("x768-avsync-analyzer".into(), "X768 AV SYNC ANALYZER", "analyzer", !st.avana.source.is_empty(), "", if st.avana.source.is_empty() { vec![] } else { vec![st.avana.source.clone()] }, "avana", json!({"grade": st.avana.grade, "function": "mxl-avsync"})),
        ]
    }
}

/// Tells if `o[k]` is true (missing: true, as the functions default their senders on).
fn o_true(o: &Value, k: &str) -> bool {
    o[k].as_bool().unwrap_or(true)
}

/// One change of a POST body.
#[derive(Debug, PartialEq)]
enum Op {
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
    AvFormat(String),
    Source(String),
    Urls(Vec<(String, String)>),
}

/// Reads a bool as the Tap does (true, 1, "on", "true"). Why: IS-12 and LOGIC send any of them.
fn truthy(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().unwrap_or(0.0) != 0.0,
        Value::String(t) => matches!(t.to_lowercase().as_str(), "1" | "true" | "on" | "yes"),
        _ => false,
    }
}

/// Reads a number or a number in text. Why: the IS-12 enums send text ("16").
fn num(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|t| t.trim().parse().ok()))
}

/// Reads the whole POST body into its changes, in order, before anything is sent. Errors: the field that is wrong.
fn parse(d: &Map<String, Value>) -> Result<Vec<Op>, String> {
    let mut ops = Vec::new();
    let output = |v: &Value, k: &str| num(v).filter(|n| *n == 1.0 || *n == 2.0).map(|n| n as u8).ok_or(format!("{k}.output is 1 or 2"));
    let text = |v: &Value, k: &str| v.as_str().map(String::from).ok_or(format!("{k} wants text"));
    let pick = |v: &Value, k: &str, list: &[&str]| -> Result<String, String> {
        let t = v.as_str().map(String::from).unwrap_or_else(|| v.to_string());
        if list.contains(&t.as_str()) { Ok(t) } else { Err(format!("{k} is one of {}", list.join(", "))) }
    };
    if let Some(t) = d.get("tsg").and_then(|v| v.as_object()) {
        for (k, v) in t {
            ops.push(match k.as_str() {
                "output" => Op::TsgOutput(output(v, "tsg")?),
                "pattern" => Op::Pattern(pick(v, "tsg.pattern", &catalog::pattern_ids())?),
                "ident" => Op::Ident(text(v, "tsg.ident")?.to_uppercase().chars().take(32).collect()),
                "on_air" => Op::OnAir(truthy(v)),
                _ => return Err(format!("tsg.{k} is not a control")),
            });
        }
    }
    if let Some(t) = d.get("player").and_then(|v| v.as_object()) {
        for (k, v) in t {
            ops.push(match k.as_str() {
                "output" => Op::PlayerOutput(output(v, "player")?),
                "format" => Op::Format(pick(v, "player.format", &catalog::FORMATS)?),
                "audio_channels" => Op::AudioChannels(pick(v, "player.audio_channels", &catalog::AUDIO_CHANNELS)?.parse().unwrap_or(2)),
                "clip" => Op::Clip(text(v, "player.clip")?),
                "play" => Op::Play(truthy(v)),
                "loop" => Op::Loop(truthy(v)),
                _ => return Err(format!("player.{k} is not a control")),
            });
        }
    }
    if let Some(t) = d.get("avgen").and_then(|v| v.as_object()) {
        for (k, v) in t {
            ops.push(match k.as_str() {
                "generate" => Op::Generate(truthy(v)),
                "offset_ms" => Op::AvOffset(num(v).filter(|n| (-500.0..=500.0).contains(n)).ok_or("avgen.offset_ms is −500 … 500")?),
                "muted" => Op::Mute(truthy(v)),
                "format" => Op::AvFormat(pick(v, "avgen.format", &catalog::AV_FORMATS)?),
                _ => return Err(format!("avgen.{k} is not a control")),
            });
        }
    }
    if let Some(t) = d.get("avana").and_then(|v| v.as_object()) {
        for (k, v) in t {
            ops.push(match k.as_str() {
                // the pickers write a flow as "mxl:<id>" (pool-manager.ts idOf)
                "source" => Op::Source(text(v, "avana.source")?.trim_start_matches("rxs:").trim_start_matches("mxl:").to_string()),
                _ => return Err(format!("avana.{k} is not a control")),
            });
        }
    }
    if let Some(u) = d.get("urls").and_then(|v| v.as_object()) {
        let mut list = Vec::new();
        for (k, v) in u {
            let url = text(v, &format!("urls.{k}"))?;
            if !url.starts_with("http://") && !url.starts_with("https://") {
                return Err(format!("urls.{k} is an http:// address"));
            }
            list.push((k.clone(), url));
        }
        ops.push(Op::Urls(list));
    }
    if ops.is_empty() {
        return Err("the body names no control (tsg, player, avgen, avana, urls)".into());
    }
    Ok(ops)
}
