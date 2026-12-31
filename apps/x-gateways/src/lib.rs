// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! GATEWAYS: video in and out of the MXL (Media eXchange Layer) domain, as control (XTM (Ward-Beck XTM console) #199,
//! MXL VIDEO set #185). The XTM shows it as the MXL VIDEO ▸ GATEWAYS bucket, in the MXL look only.
//!
//! Each module is a set of IS-12 parameters of this plugin (`gateways`) and drives one MXL function in its own
//! container over its HTTP (HyperText Transfer Protocol) API (Application Programming Interface) and its
//! NMOS (Networked Media Open Specifications) IS-05. The Tap never links their code and never shows their picture.
//! The modules carry an SDP (Session Description Protocol), SRT (Secure Reliable Transport) and SDI (Serial Digital
//! Interface) video. Each module number n:
//!
//!   X760 ST 2110 IN/OUT  ×2   mxl-st2110-gateway group n: SOURCE (an SDP from DISCOVERY for IN, an MXL video flow
//!                             for OUT, both by IS-05), ENABLE, 2022-7 RED; LOSS lamps of legs P and R
//!   X761 SRT IN/OUT      ×2   mxl-srt-gateway channel wbs-srt-n: IN/OUT, CALLER/LISTENER, PORT, HOST, LATENCY,
//!                             PASSPHRASE, ENABLE, SOURCE (OUT); CONNECTED lamp, BITRATE
//!   X762 SDI IN/OUT      ×2   mxl-decklink channel n−1: IN/OUT, FORMAT, ENABLE, SOURCE (OUT); SIGNAL lamp
//!   X763 INTERCOM BRIDGE      mxl-talktome-bridge: TALKER ring, TALK, TALLY OUT (its TSL (Television Systems
//!                             Limited tally protocol) index: `tally.rs`); LISTEN lamp
//!
//! The flows: the gateways write their ingest video as MXL flows whose ids they work out themselves (UUIDs; only
//! mxl-decklink takes one, and the Tap gives it a stable one from `wbs-video-sdi-n`). The POOL MANAGER finds them as
//! video by their media type; the devices here are `wbs-video-st2110-n`, `wbs-video-srt-n`, `wbs-video-sdi-n`, so the
//! pool's V grouping (ids ^wbs-(video|…)-) holds them by id as well.
//!
//! API:
//! - GET  /api/gateways  the state (types: `State`); a poll reads the functions each second, not the GET
//! - POST /api/gateways  {"st2110": {"n": 1, "enable": true | "red": true | "source": "rxs:<sdp tag>" | "mxl:<flow>"}}
//!   {"srt": {"n": 1, "direction": "ingest" | "mode": "caller" | "port": 9001 | "host": "…" |
//!   "latency_ms": 120 | "passphrase": "…" | "enable": true | "source": "mxl:<flow>"}}
//!   {"sdi": {"n": 1, "direction": "input" | "format": "HD1080p50" | "enable": true |
//!   "source": "mxl:<flow>"}}
//!   {"intercom": {"talker": "<port id>" | "talk": true | "tally": true}}
//!   {"urls": {"st2110": …, "st2110_node": …, "srt": …, "sdi": …, "intercom": …}}

pub mod http;
mod lists;
mod plugin;
mod tally;
#[cfg(test)]
mod real;
#[cfg(test)]
mod tests;
pub use plugin::plug;

use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

/// What the Tap needs of the other plugins, given by the caller. Why: the tests give their own; the plugin gives the
/// MXL engine's domain scan and DISCOVERY's SDP files (`wbs_plugin::route_get`), never another crate.
pub struct Environment<'a> {
    /// the Tap's MXL domain scan (`services::mxl().scan_all_domains()`)
    pub scan: &'a dyn Fn() -> Value,
    /// the SDP text of a DISCOVERY session by its tag
    pub sdp: &'a dyn Fn(&str) -> Option<String>,
}

/// What the Tap keeps of its own: where the functions answer, the sources picked (with their names) and the talker.
#[derive(Clone, Debug, PartialEq)]
pub struct Configuration {
    pub st2110: String,
    /// the ST 2110 gateway's ST 2110 NMOS node (NMOS_PORT + 1), where SDPs are staged
    pub st2110_node: String,
    pub srt: String,
    pub sdi: String,
    pub intercom: String,
    /// per module: (the value picked, its name)
    pub st_source: Vec<(String, String)>,
    pub srt_source: Vec<(String, String)>,
    pub sdi_source: Vec<(String, String)>,
    /// the ST 2110 group (its unique id) of each X760, "" = none yet. Why: the gateway moves a group to the end of
    /// its list when it is changed, so a place in that list is not a module.
    pub st_groups: Vec<String>,
    /// essence unique id → the second leg's defaults, taken out while 2022-7 RED is off. Why: the gateway refuses a
    /// second leg on a group without redundancy, and the addresses must come back with RED.
    pub st_second_legs: Map<String, Value>,
    pub talker: String,
    /// talker's login name → the TSL index TALLY OUT gave it. Why: a talker keeps its index over OFF, ON and restarts.
    pub tally_indexes: BTreeMap<String, u64>,
}

impl Default for Configuration {
    /// The ports of the install's Compose file (INTEGRATION.md).
    fn default() -> Configuration {
        Configuration {
            st2110: "http://127.0.0.1:8220".into(),
            st2110_node: "http://127.0.0.1:8221".into(),
            srt: "http://127.0.0.1:8120".into(),
            sdi: "http://127.0.0.1:8230".into(),
            intercom: "http://127.0.0.1:8210".into(),
            st_source: vec![Default::default(); lists::ST2110],
            srt_source: vec![Default::default(); lists::SRT],
            sdi_source: vec![Default::default(); lists::SDI],
            st_groups: vec![String::new(); lists::ST2110],
            st_second_legs: Map::new(),
            talker: String::new(),
            tally_indexes: BTreeMap::new(),
        }
    }
}

impl Configuration {
    /// Reads the settings from JSON (JavaScript Object Notation) (missing keys: the defaults). Why: gateways.json after a restart.
    fn from_json(document: &Value) -> Configuration {
        let mut configuration = Configuration::default();
        let text = |key: &str, target: &mut String| {
            if let Some(found) = document[key].as_str() {
                *target = found.to_string();
            }
        };
        text("st2110", &mut configuration.st2110);
        text("st2110_node", &mut configuration.st2110_node);
        text("srt", &mut configuration.srt);
        text("sdi", &mut configuration.sdi);
        text("intercom", &mut configuration.intercom);
        text("talker", &mut configuration.talker);
        for (user, index) in document["tally_indexes"].as_object().into_iter().flatten() {
            if let Some(index) = index.as_u64() {
                configuration.tally_indexes.insert(user.clone(), index);
            }
        }
        configuration.st_second_legs = document["st_second_legs"].as_object().cloned().unwrap_or_default();
        let pairs = |key: &str, target: &mut Vec<(String, String)>| {
            for (index, pair) in document[key].as_array().into_iter().flatten().enumerate().take(target.len()) {
                target[index] = (pair[0].as_str().unwrap_or_default().into(), pair[1].as_str().unwrap_or_default().into());
            }
        };
        pairs("st_source", &mut configuration.st_source);
        pairs("srt_source", &mut configuration.srt_source);
        pairs("sdi_source", &mut configuration.sdi_source);
        for (place, unique_id) in document["st_groups"].as_array().into_iter().flatten().enumerate().take(lists::ST2110) {
            configuration.st_groups[place] = unique_id.as_str().unwrap_or_default().into();
        }
        configuration
    }
    /// Gives the settings as JSON. Why: gateways.json.
    fn json(&self) -> Value {
        json!({"st2110": self.st2110, "st2110_node": self.st2110_node, "srt": self.srt, "sdi": self.sdi, "intercom": self.intercom,
            "st_source": self.st_source, "srt_source": self.srt_source, "sdi_source": self.sdi_source, "st_groups": self.st_groups, "st_second_legs": self.st_second_legs, "talker": self.talker, "tally_indexes": self.tally_indexes})
    }
}

/// The last replies of the functions, and the loss counters of the last poll. Why: GET answers at once.
#[derive(Default, Clone)]
struct Seen {
    st_status: Option<Value>,
    /// the groups of the gateway's configuration (the status does not say whether a group has two legs)
    st_configured: Vec<Value>,
    srt_channels: Option<Vec<Value>>,
    srt_status: Vec<Value>,
    sdi_status: Option<Value>,
    sdi_values: Value,
    intercom_status: Option<Value>,
    intercom_settings: Value,
    /// group unique id → (lost on the primary leg P, lost on the redundant leg R, dropped frames) at the last poll
    counters: HashMap<String, (u64, u64, u64)>,
    /// group unique id → (loss on P, loss on R) since the poll before
    loss: HashMap<String, (bool, bool)>,
    errors: [String; 4],
}

impl Seen {
    /// Lights the loss lamps of the groups whose counters rose since the last poll. A group that `status` no longer has
    /// is forgotten.
    fn count_losses(&mut self, status: &Value) {
        let earlier = std::mem::take(&mut self.counters);
        self.loss.clear();
        for group in status["groups"].as_array().into_iter().flatten() {
            let unique_id = group["uid"].as_str().unwrap_or_default().to_string();
            let now = group_counters(group);
            let lit = earlier.get(&unique_id).map_or((false, false), |before| (now.0 > before.0 || now.2 > before.2, now.1 > before.1));
            self.counters.insert(unique_id.clone(), now);
            self.loss.insert(unique_id, lit);
        }
    }
}

/// One function: where it answers, whether it answered the last poll, and what went wrong.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Link {
    pub url: String,
    pub online: bool,
    pub error: String,
}

/// The four functions.
#[derive(Serialize, Clone, Debug)]
pub struct Links {
    pub st2110: Link,
    pub srt: Link,
    pub sdi: Link,
    pub intercom: Link,
}

/// One X760.
#[derive(Serialize, Clone, Debug)]
pub struct St2110 {
    #[serde(rename = "n")]
    pub number: usize,
    /// the gateway's group unique id ("" = the gateway has no group of this number)
    #[serde(rename = "uid")]
    pub unique_id: String,
    pub label: String,
    /// ingest (IN) / egress (OUT)
    pub direction: String,
    pub enable: bool,
    /// ST 2022-7: two legs
    pub red: bool,
    pub state: String,
    pub source: String,
    pub source_label: String,
    /// packets lost on the primary leg P (the redundant leg R) since the poll before: the LOSS lamps (IS-07 tallies)
    #[serde(rename = "loss_p")]
    pub loss_primary: bool,
    #[serde(rename = "loss_r")]
    pub loss_redundant: bool,
    #[serde(rename = "lost_p")]
    pub lost_primary: u64,
    #[serde(rename = "lost_r")]
    pub lost_redundant: u64,
    pub dropped: u64,
    pub flow_id: String,
}

/// One X761.
#[derive(Serialize, Clone, Debug)]
pub struct Srt {
    #[serde(rename = "n")]
    pub number: usize,
    pub id: String,
    /// the gateway has the channel
    pub exists: bool,
    pub direction: String,
    pub mode: String,
    pub port: u16,
    pub host: String,
    #[serde(rename = "latency_ms")]
    pub latency_milliseconds: u32,
    pub passphrase_set: bool,
    pub enable: bool,
    pub connected: bool,
    #[serde(rename = "bitrate_mbps")]
    pub bitrate_megabits_per_second: f64,
    pub state: String,
    pub source: String,
    pub source_label: String,
    pub flow_id: String,
}

/// One X762.
#[derive(Serialize, Clone, Debug)]
pub struct Sdi {
    #[serde(rename = "n")]
    pub number: usize,
    /// input / output ("" = the channel is not set up)
    pub direction: String,
    pub format: String,
    pub active_format: String,
    pub enable: bool,
    pub signal: bool,
    pub state: String,
    pub source: String,
    pub source_label: String,
    pub flow_id: String,
}

/// One talker (a user port of the bridge).
#[derive(Serialize, Clone, Debug)]
pub struct Talker {
    pub id: String,
    pub label: String,
}

/// The X763.
#[derive(Serialize, Clone, Debug)]
pub struct Intercom {
    pub talker: String,
    pub talker_label: String,
    pub talk: bool,
    pub listen: bool,
    /// the talker is mapped to a TSL (Television Systems Limited tally protocol) tally index
    pub tally: bool,
    /// that index, or the one kept for it while it is not mapped
    pub tally_index: Option<u64>,
    /// its tally is on programme now
    #[serde(rename = "tally_pgm")]
    pub tally_programme: bool,
    pub talkers: Vec<Talker>,
}

/// GET /api/gateways.
#[derive(Serialize, Clone, Debug)]
pub struct State {
    pub links: Links,
    pub st2110: Vec<St2110>,
    pub srt: Vec<Srt>,
    pub sdi: Vec<Sdi>,
    pub intercom: Intercom,
    pub sdi_formats: Vec<&'static str>,
    pub srt_ports: Vec<u16>,
    pub srt_latencies: Vec<u32>,
}

/// Locks a mutex; a poisoned lock still gives its value.
fn lock<Guarded>(mutex: &Mutex<Guarded>) -> MutexGuard<'_, Guarded> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Gives a string field of `value` ("" when missing).
fn text_of(value: &Value, key: &str) -> String {
    value[key].as_str().unwrap_or_default().to_string()
}

/// The nil id: what mxl-decklink reads as "no flow assigned" on an output.
const NIL_ID: &str = "00000000-0000-0000-0000-000000000000";

/// The SRT channel id of module `number`. Why: the Tap makes its own channels in the gateway and finds them by id.
pub fn srt_id(number: usize) -> String {
    format!("wbs-srt-{number}")
}

/// The GATEWAYS controller. Why a struct: each test makes its own against its own mock functions.
pub struct Gateways {
    configuration: Mutex<Configuration>,
    seen: Mutex<Seen>,
    agent: ureq::Agent,
    save: Option<PathBuf>,
    ticks: Mutex<u64>,
    tally_writing: Mutex<()>,
}

impl Gateways {
    /// Makes the controller with settings `configuration`; `save`: the file that keeps them.
    pub fn new(configuration: Configuration, save: Option<PathBuf>) -> Gateways {
        Gateways { configuration: Mutex::new(configuration), seen: Mutex::new(Seen::default()), agent: http::agent(), save, ticks: Mutex::new(0), tally_writing: Mutex::new(()) }
    }
    /// Makes the controller from gateways.json at `path`.
    pub fn load(path: PathBuf) -> Gateways {
        let document = std::fs::read_to_string(&path).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()).unwrap_or(Value::Null);
        Gateways::new(Configuration::from_json(&document), Some(path))
    }
    /// Gives a copy of the settings.
    pub fn configuration(&self) -> Configuration {
        lock(&self.configuration).clone()
    }
    fn keep(&self) {
        if let Some(path) = &self.save {
            let _ = std::fs::write(path, self.configuration().json().to_string());
        }
    }

    /// Reads every function once. The ST 2110 loss lamps light when a counter rose since the poll before.
    /// Why: the poll thread calls it each second, so that the lamps (IS-07) follow with no page open.
    pub fn refresh(&self) {
        let configuration = self.configuration();
        let agent = &self.agent;
        let tick = {
            let mut ticks = lock(&self.ticks);
            *ticks += 1;
            *ticks
        };
        let st2110_status = http::get(agent, &configuration.st2110, "/api/status");
        let st2110_configuration = st2110_status.as_ref().ok().and_then(|_| http::get(agent, &configuration.st2110, "/api/config").ok());
        if let Ok(status) = st2110_status.as_ref() {
            self.assign_groups(status);
        }
        let srt_channels = http::get(agent, &configuration.srt, "/api/v1/channels");
        let srt_status = srt_channels.as_ref().ok().and_then(|_| http::get(agent, &configuration.srt, "/api/v1/status").ok());
        let sdi_status = http::get(agent, &configuration.sdi, "/api/status");
        let sdi_configuration = if tick % 5 == 1 || lock(&self.seen).sdi_values.is_null() {
            sdi_status.as_ref().ok().and_then(|_| http::get(agent, &configuration.sdi, "/api/config").ok())
        } else {
            None
        };
        let intercom_status = http::get(agent, &configuration.intercom, "/api/v1/status");
        let intercom_settings = intercom_status.as_ref().ok().and_then(|_| http::get(agent, &configuration.intercom, "/api/v1/settings").ok());
        let mut seen = lock(&self.seen);
        seen.errors[0] = st2110_status.as_ref().err().cloned().unwrap_or_default();
        seen.st_status = st2110_status.ok();
        seen.st_configured = st2110_configuration.map(|document| configured_groups(&document)).unwrap_or_default();
        if let Some(status) = seen.st_status.clone() {
            seen.count_losses(&status);
        }
        seen.errors[1] = srt_channels.as_ref().err().cloned().unwrap_or_default();
        seen.srt_channels = srt_channels.ok().map(|reply| reply["channels"].as_array().cloned().or_else(|| reply.as_array().cloned()).unwrap_or_default());
        seen.srt_status = srt_status.map(|reply| reply["channels"].as_array().cloned().unwrap_or_default()).unwrap_or_default();
        seen.errors[2] = sdi_status.as_ref().err().cloned().unwrap_or_default();
        seen.sdi_status = sdi_status.ok();
        if let Some(reply) = sdi_configuration {
            seen.sdi_values = reply["values"].clone();
        }
        seen.errors[3] = intercom_status.as_ref().err().cloned().unwrap_or_default();
        seen.intercom_status = intercom_status.ok();
        seen.intercom_settings = intercom_settings.unwrap_or(Value::Null);
        let mappings = seen.intercom_status.as_ref().and_then(|status| status["tally"]["mappings"].as_array().cloned()).unwrap_or_default();
        drop(seen);
        self.settle_tally(&mappings);
    }

    /// Keeps each X760 on its group: a module whose group is gone is freed, and a free module takes the next group of
    /// the gateway's list that no module has. Why: see `Configuration::st_groups`.
    fn assign_groups(&self, status: &Value) {
        let listed: Vec<String> = status["groups"].as_array().into_iter().flatten().filter_map(|group| group["uid"].as_str().map(String::from)).collect();
        let changed = {
            let mut configuration = lock(&self.configuration);
            let before = configuration.st_groups.clone();
            for place in 0..configuration.st_groups.len() {
                if !listed.contains(&configuration.st_groups[place]) {
                    configuration.st_groups[place].clear();
                }
            }
            for place in 0..configuration.st_groups.len() {
                if configuration.st_groups[place].is_empty() {
                    if let Some(free) = listed.iter().find(|unique_id| !configuration.st_groups.contains(unique_id)) {
                        configuration.st_groups[place] = free.clone();
                    }
                }
            }
            before != configuration.st_groups
        };
        if changed {
            self.keep();
        }
    }

    /// Gives the state for GET /api/gateways.
    pub fn status(&self) -> State {
        let configuration = self.configuration();
        let seen = lock(&self.seen).clone();
        let groups = seen.st_status.as_ref().and_then(|status| status["groups"].as_array().cloned()).unwrap_or_default();
        let st2110 = (1..=lists::ST2110)
            .map(|number| {
                let pinned = configuration.st_groups[number - 1].as_str();
                let group = groups.iter().find(|group| group["uid"].as_str() == Some(pinned)).cloned().unwrap_or(Value::Null);
                let configured = seen.st_configured.iter().find(|group| group["uid"].as_str() == Some(pinned)).cloned().unwrap_or(Value::Null);
                let unique_id = text_of(&group, "uid");
                let (lost_primary, lost_redundant, dropped) = group_counters(&group);
                let (loss_primary, loss_redundant) = seen.loss.get(&unique_id).copied().unwrap_or_default();
                let essences = group["essences"].as_array().cloned().unwrap_or_default();
                let video = essences.iter().find(|essence| essence["type"] == "video").cloned().unwrap_or(Value::Null);
                St2110 {
                    number,
                    label: text_of(&group, "label"),
                    direction: text_of(&group, "direction"),
                    enable: group["enabled"].as_bool().unwrap_or(false),
                    red: configured["redundancy"].as_bool().or_else(|| group["redundancy"].as_bool()).unwrap_or_else(|| essences.iter().any(|essence| essence["legs"].as_array().is_some_and(|legs| legs.len() > 1))),
                    state: text_of(&video, "state"),
                    source: configuration.st_source[number - 1].0.clone(),
                    source_label: configuration.st_source[number - 1].1.clone(),
                    loss_primary,
                    loss_redundant,
                    lost_primary,
                    lost_redundant,
                    dropped,
                    flow_id: text_of(&video, "flow_id"),
                    unique_id,
                }
            })
            .collect();
        let channels = seen.srt_channels.clone().unwrap_or_default();
        let srt = (1..=lists::SRT)
            .map(|number| {
                let id = srt_id(number);
                let channel = channels.iter().find(|candidate| candidate["id"].as_str() == Some(&id)).cloned();
                let status = seen.srt_status.iter().find(|candidate| candidate["id"].as_str() == Some(&id)).cloned().unwrap_or(Value::Null);
                let channel_value = channel.clone().unwrap_or(Value::Null);
                let mode = channel_value["srt"]["mode"].as_str().unwrap_or("listener").to_string();
                let port = if mode == "listener" { channel_value["srt"]["local_port"].as_u64() } else { channel_value["srt"]["remote_port"].as_u64() };
                Srt {
                    number,
                    exists: channel.is_some(),
                    direction: channel_value["direction"].as_str().unwrap_or("ingest").to_string(),
                    port: port.unwrap_or(9000 + number as u64 - 1) as u16,
                    host: text_of(&channel_value["srt"], "remote_host"),
                    latency_milliseconds: channel_value["srt"]["latency_ms"].as_u64().unwrap_or(200) as u32,
                    passphrase_set: channel_value["srt"]["passphrase_set"].as_bool().unwrap_or(false),
                    enable: channel_value["enabled"].as_bool().unwrap_or(false),
                    connected: status["srt"]["connected"].as_bool().unwrap_or(false),
                    bitrate_megabits_per_second: (status["srt"]["bitrate_bps"].as_f64().unwrap_or(0.0) / 1e4).round() / 100.0,
                    state: text_of(&status, "state"),
                    source: configuration.srt_source[number - 1].0.clone(),
                    source_label: configuration.srt_source[number - 1].1.clone(),
                    flow_id: text_of(&status["flows"], "video"),
                    mode,
                    id,
                }
            })
            .collect();
        let sdi_channels = seen.sdi_status.as_ref().and_then(|status| status["channels"].as_array().cloned()).unwrap_or_default();
        let setting = |key: String| seen.sdi_values[&key]["value"].clone();
        let sdi = (1..=lists::SDI)
            .map(|number| {
                let channel_index = number - 1;
                let channel = sdi_channels.iter().find(|candidate| candidate["index"].as_u64() == Some(channel_index as u64)).cloned().unwrap_or(Value::Null);
                let direction = channel["direction"].as_str().map(String::from).or_else(|| setting(format!("CH{channel_index}_DIRECTION")).as_str().map(String::from)).unwrap_or_default();
                Sdi {
                    number,
                    format: channel["video_mode_setting"].as_str().map(String::from).or_else(|| setting(format!("CH{channel_index}_VIDEO_MODE")).as_str().map(String::from)).unwrap_or_default(),
                    active_format: text_of(&channel, "active_video_mode"),
                    enable: truthy(&setting(format!("CH{channel_index}_MXL_ACTIVE"))) || (channel.is_object() && setting(format!("CH{channel_index}_MXL_ACTIVE")).is_null()),
                    signal: channel["signal_locked"].as_bool().unwrap_or(false),
                    state: text_of(&channel, "state"),
                    source: configuration.sdi_source[channel_index].0.clone(),
                    source_label: configuration.sdi_source[channel_index].1.clone(),
                    flow_id: text_of(&channel, "active_video_flow_id"),
                    direction,
                }
            })
            .collect();
        let intercom_status = seen.intercom_status.clone().unwrap_or(Value::Null);
        let ports = intercom_status["ports"].as_array().cloned().unwrap_or_default();
        let talkers: Vec<Talker> = ports.iter().filter(|port| port["kind"].as_str().unwrap_or("user") == "user").map(|port| Talker { id: text_of(port, "id"), label: text_of(port, "label") }).collect();
        let me = ports.iter().find(|port| port["id"].as_str() == Some(&configuration.talker)).cloned().unwrap_or(Value::Null);
        let label = text_of(&me, "label");
        let maps = intercom_status["tally"]["mappings"].as_array().cloned().unwrap_or_default();
        let mine = maps.iter().find(|mapping| !label.is_empty() && mapping["user"].as_str() == Some(&label));
        let intercom = Intercom {
            talker: configuration.talker.clone(),
            talk: me["talking"].as_bool().unwrap_or(false),
            listen: me["consumers"].as_array().is_some_and(|consumers| consumers.iter().any(|consumer| consumer["active"].as_bool().unwrap_or(false))),
            tally: mine.is_some(),
            tally_index: tally::shown_index(&maps, &configuration.tally_indexes, &label),
            tally_programme: mine.is_some_and(|mapping| mapping["pgm"].as_bool().unwrap_or(false)),
            talker_label: label,
            talkers,
        };
        let link = |url: &str, on: bool, error: &str| Link { url: url.into(), online: on, error: error.into() };
        State {
            links: Links {
                st2110: link(&configuration.st2110, seen.st_status.is_some(), &seen.errors[0]),
                srt: link(&configuration.srt, seen.srt_channels.is_some(), &seen.errors[1]),
                sdi: link(&configuration.sdi, seen.sdi_status.is_some(), &seen.errors[2]),
                intercom: link(&configuration.intercom, seen.intercom_status.is_some(), &seen.errors[3]),
            },
            st2110,
            srt,
            sdi,
            intercom,
            sdi_formats: lists::SDI_FORMATS.to_vec(),
            srt_ports: lists::srt_ports(),
            srt_latencies: lists::SRT_LATENCIES.to_vec(),
        }
    }

    /// Gives the state as JSON. Why: GET /api/gateways and the parameters' pointers.
    pub fn status_json(&self) -> Value {
        serde_json::to_value(self.status()).unwrap_or(Value::Null)
    }

    /// Applies POST /api/gateways, then reads the functions again and gives the new state. Errors: what the function
    /// said, or the field that is wrong. The whole body is read before anything is sent.
    pub fn post(&self, body: &Map<String, Value>, environment: &Environment) -> Result<Value, String> {
        let changes = parse(body)?;
        if lock(&self.seen).st_status.is_none() && changes.iter().any(|change| matches!(change, Change::St(..))) {
            self.refresh();
        }
        for change in changes {
            self.apply(change, environment)?;
        }
        self.keep();
        self.refresh();
        Ok(self.status_json())
    }

    /// Sends one change to its function.
    fn apply(&self, change: Change, environment: &Environment) -> Result<(), String> {
        let configuration = self.configuration();
        let agent = &self.agent;
        match change {
            Change::St(number, St2110Change::Enable(on)) => self.st_group(number, |group| group["enabled"] = json!(on))?,
            Change::St(number, St2110Change::Red(on)) => self.st_group(number, |group| {
                group["redundancy"] = json!(on);
                second_legs(group, on, &mut lock(&self.configuration).st_second_legs);
            })?,
            Change::St(number, St2110Change::Source(value)) => {
                let group = self.status().st2110[number - 1].clone();
                if group.unique_id.is_empty() {
                    return Err(format!("st2110 {number}: the gateway has no group {number}"));
                }
                let label = if group.direction == "egress" {
                    let flow = value.trim_start_matches("rxs:").trim_start_matches("mxl:");
                    let (domain, label, _) = http::find_flow(&(environment.scan)(), flow).ok_or_else(|| format!("st2110 {number}: {flow} is in no MXL domain of this Tap"))?;
                    let receiver = http::receiver_id(agent, &configuration.st2110, &group.label, "video")?;
                    http::connect_mxl(agent, &configuration.st2110, &receiver, &domain, flow)?;
                    label
                } else {
                    let tag = value.strip_prefix("rxs:").ok_or_else(|| format!("st2110 {number}: an IN takes a stream (rxs:<tag>) from DISCOVERY"))?;
                    let sdp = (environment.sdp)(tag).ok_or_else(|| format!("st2110 {number}: DISCOVERY has no SDP {tag}"))?;
                    let receiver = http::receiver_id(agent, &configuration.st2110_node, &group.label, "video")?;
                    http::connect_sdp(agent, &configuration.st2110_node, &receiver, &sdp)?;
                    sdp.lines().find_map(|line| line.strip_prefix("s=")).unwrap_or(tag).trim().to_string()
                };
                lock(&self.configuration).st_source[number - 1] = (value, label);
            }
            Change::Srt(number, srt_change) => self.srt(number, srt_change, environment)?,
            Change::Sdi(number, sdi_change) => self.sdi(number, sdi_change, environment)?,
            Change::Talker(id) => lock(&self.configuration).talker = id,
            Change::Talk(on) => {
                let talker = self.talker()?;
                http::call(agent, "POST", &configuration.intercom, &format!("/api/v1/ports/{talker}/talk"), Some(&json!({"action": if on { "on" } else { "off" }})))?;
            }
            Change::Tally(on) => {
                self.talker()?;
                if lock(&self.seen).intercom_status.is_none() {
                    self.refresh();
                }
                let label = self.status().intercom.talker_label;
                if label.is_empty() {
                    return Err("intercom: the bridge has no such talker".into());
                }
                self.set_tally(&label, on)?;
            }
            Change::Urls(urls) => {
                let mut kept = lock(&self.configuration);
                for (key, url) in urls {
                    match key.as_str() {
                        "st2110" => kept.st2110 = url,
                        "st2110_node" => kept.st2110_node = url,
                        "srt" => kept.srt = url,
                        "sdi" => kept.sdi = url,
                        "intercom" => kept.intercom = url,
                        _ => {}
                    }
                }
            }
        }
        Ok(())
    }

    /// Gives the talker picked. Errors: none picked.
    fn talker(&self) -> Result<String, String> {
        let talker = self.configuration().talker;
        if talker.is_empty() { Err("intercom: pick a talker first".into()) } else { Ok(talker) }
    }

    /// Changes group `number` of the ST 2110 gateway with `change` and sends it whole (PUT /api/groups/{uid},
    /// If-Match its configuration's etag). Why: the gateway takes a group whole; the Tap changes only the one key.
    fn st_group(&self, number: usize, change: impl Fn(&mut Value)) -> Result<(), String> {
        let configuration = self.configuration();
        let agent = &self.agent;
        let unique_id = self.status().st2110[number - 1].unique_id.clone();
        if unique_id.is_empty() {
            return Err(format!("st2110 {number}: the gateway has no group {number}"));
        }
        let gateway_configuration = http::get(agent, &configuration.st2110, "/api/config")?;
        let groups = configured_groups(&gateway_configuration);
        let mut group = groups.into_iter().find(|candidate| candidate["uid"].as_str() == Some(&unique_id)).ok_or_else(|| format!("st2110 {number}: group {unique_id} is not in the config"))?;
        change(&mut group);
        let etag = gateway_configuration["etag"].as_str().unwrap_or_default().to_string();
        let headers: Vec<(&str, &str)> = if etag.is_empty() { vec![] } else { vec![("If-Match", etag.as_str())] };
        http::call_with(agent, "PUT", &configuration.st2110, &format!("/api/groups/{unique_id}"), Some(&group), &headers)?;
        Ok(())
    }

    /// Sends one change of SRT module `number`: makes its channel first when the gateway has none (a listener on its
    /// own port, off), then sends only the changed keys (the gateway keeps the rest of the channel).
    fn srt(&self, number: usize, change: SrtChange, environment: &Environment) -> Result<(), String> {
        let configuration = self.configuration();
        let agent = &self.agent;
        let id = srt_id(number);
        let state = self.status().srt[number - 1].clone();
        if !state.exists {
            let channel = json!({"id": id, "label": format!("WBS SRT {number}"), "direction": "ingest", "enabled": false,
                "srt": {"mode": "listener", "local_port": 9000 + number - 1, "latency_ms": 200}});
            http::call(agent, "POST", &configuration.srt, "/api/v1/channels", Some(&channel))?;
        }
        let body = match change {
            SrtChange::Direction(direction) => json!({"direction": direction}),
            SrtChange::Mode(mode) => {
                let port = state.port;
                if mode == "listener" { json!({"srt": {"mode": mode, "local_port": port}}) } else { json!({"srt": {"mode": mode, "remote_port": port}}) }
            }
            SrtChange::Port(port) => if state.mode == "listener" { json!({"srt": {"local_port": port}}) } else { json!({"srt": {"remote_port": port}}) },
            SrtChange::Host(host) => json!({"srt": {"remote_host": host}}),
            SrtChange::Latency(milliseconds) => json!({"srt": {"latency_ms": milliseconds}}),
            SrtChange::Passphrase(passphrase) => json!({"srt": {"passphrase": passphrase}}),
            SrtChange::Enable(on) => json!({"enabled": on}),
            SrtChange::Source(value) => {
                let flow = value.trim_start_matches("rxs:").trim_start_matches("mxl:").to_string();
                let (domain, label, audio) = http::find_flow(&(environment.scan)(), &flow).ok_or_else(|| format!("srt {number}: {flow} is in no MXL domain of this Tap"))?;
                let route = json!({"video_flow": flow, "video_domain": domain, "video_active": true,
                    "audio_flow": audio.clone().unwrap_or_default(), "audio_domain": domain, "audio_active": audio.is_some()});
                http::call(agent, "POST", &configuration.srt, &format!("/api/v1/channels/{id}/route"), Some(&route))?;
                lock(&self.configuration).srt_source[number - 1] = (value, label);
                return Ok(());
            }
        };
        http::call(agent, "PUT", &configuration.srt, &format!("/api/v1/channels/{id}"), Some(&body))?;
        Ok(())
    }

    /// Sends one change of SDI module `number` (DeckLink channel number−1) as flat configuration keys (PUT /api/config
    /// {"set": …}). IN/OUT also sets its sub-device, its flow label and, for an input, the Tap's stable flow id.
    fn sdi(&self, number: usize, change: SdiChange, environment: &Environment) -> Result<(), String> {
        let configuration = self.configuration();
        let channel_index = number - 1;
        let key = |name: &str| format!("CH{channel_index}_{name}");
        let mut set = Map::new();
        match change {
            SdiChange::Direction(direction) => {
                let output = direction == "output";
                // Read now, not from the last poll: what was set up in the function itself must not be overwritten.
                let values = http::get(&self.agent, &configuration.sdi, "/api/config")?["values"].clone();
                let now = |name: &str| values[key(name)]["value"].as_str().unwrap_or_default().to_string();
                set.insert(key("DIRECTION"), json!(direction));
                set.insert(key("SUBDEVICE_INDEX"), json!(channel_index));
                set.insert(key("MXL_VIDEO_FLOW_LABEL"), json!(format!("WBS SDI {number}")));
                // The function wants a video flow and an audio flow either way; an OUT with no SOURCE yet takes the
                // nil id (= unassigned). A flow that is not the Tap's own input flow is left alone.
                let video = lists::uuid_of(&format!("wbs-video-sdi-{number}"));
                if !output {
                    set.insert(key("MXL_VIDEO_FLOW_ID"), json!(video));
                    lock(&self.configuration).sdi_source[channel_index] = Default::default();
                } else if [String::new(), video].contains(&now("MXL_VIDEO_FLOW_ID")) {
                    set.insert(key("MXL_VIDEO_FLOW_ID"), json!(NIL_ID));
                }
                if output && matches!(now("VIDEO_MODE").as_str(), "" | "auto") {
                    set.insert(key("VIDEO_MODE"), json!("HD1080p50")); // an output cannot detect
                }
                // The first pair of the embedded audio: written by an IN, silent on an OUT.
                let audio = lists::uuid_of(&format!("wbs-audio-sdi-{number}"));
                if [String::new(), NIL_ID.to_string(), audio.clone()].contains(&now("AF0_FLOW_ID")) {
                    set.insert(key("AF0_FLOW_ID"), json!(if output { NIL_ID.to_string() } else { audio }));
                    set.insert(key("AF0_CHANNEL_COUNT"), json!(2));
                    set.insert(key("AF0_MAP"), json!("0,1"));
                }
            }
            SdiChange::Format(format) => {
                if format == "auto" && self.status().sdi[channel_index].direction == "output" {
                    return Err(format!("sdi {number}: an output needs a format (auto is for inputs)"));
                }
                set.insert(key("VIDEO_MODE"), json!(format));
            }
            SdiChange::Enable(on) => {
                set.insert(key("MXL_ACTIVE"), json!(on));
            }
            SdiChange::Source(value) => {
                if self.status().sdi[channel_index].direction != "output" {
                    return Err(format!("sdi {number}: only an OUT takes a source"));
                }
                let flow = value.trim_start_matches("rxs:").trim_start_matches("mxl:").to_string();
                let (_, label, _) = http::find_flow(&(environment.scan)(), &flow).ok_or_else(|| format!("sdi {number}: {flow} is in no MXL domain of this Tap"))?;
                set.insert(key("MXL_VIDEO_FLOW_ID"), json!(flow));
                lock(&self.configuration).sdi_source[channel_index] = (value, label);
            }
        }
        http::call(&self.agent, "PUT", &configuration.sdi, "/api/config", Some(&json!({"set": set})))?;
        lock(&self.seen).sdi_values = Value::Null; // read the configuration again on the next poll
        Ok(())
    }

    /// Gives the modules as devices, with the flows their functions write or read. Why: GET /api/plugins, NMOS.
    pub fn devices(&self) -> Vec<wbs_plugin::Device> {
        let state = self.status();
        let mut out = Vec::new();
        let device = |id: String, label: String, kind: &str, on: bool, flow: &str, outward: bool, endpoint: String, extra: Value| {
            let flows = if flow.is_empty() { vec![] } else { vec![flow.to_string()] };
            wbs_plugin::Device { id, label, kind: kind.into(), on, writes: if outward { vec![] } else { flows.clone() }, reads: if outward { flows } else { vec![] }, endpoints: vec![endpoint], extra }
        };
        for group in &state.st2110 {
            let outward = group.direction == "egress";
            let flow = if outward { group.source.trim_start_matches("mxl:").to_string() } else { group.flow_id.clone() };
            out.push(device(format!("wbs-video-st2110-{}", group.number), format!("X760 ST 2110 {}", group.number), "video-gateway", group.enable, &flow, outward, format!("/api/gateways#st2110-{}", group.number), json!({"function": "mxl-st2110-gateway", "group": group.unique_id, "direction": group.direction})));
        }
        for channel in &state.srt {
            let outward = channel.direction == "egress";
            let flow = if outward { channel.source.trim_start_matches("mxl:").to_string() } else { channel.flow_id.clone() };
            out.push(device(format!("wbs-video-srt-{}", channel.number), format!("X761 SRT {}", channel.number), "video-gateway", channel.enable, &flow, outward, format!("/api/gateways#srt-{}", channel.number), json!({"function": "mxl-srt-gateway", "channel": channel.id, "mode": channel.mode})));
        }
        for channel in &state.sdi {
            let outward = channel.direction == "output";
            let flow = if outward {
                channel.source.trim_start_matches("mxl:").to_string()
            } else if channel.direction == "input" {
                lists::uuid_of(&format!("wbs-video-sdi-{}", channel.number))
            } else {
                String::new()
            };
            out.push(device(format!("wbs-video-sdi-{}", channel.number), format!("X762 SDI {}", channel.number), "video-gateway", channel.enable, &flow, outward, format!("/api/gateways#sdi-{}", channel.number), json!({"function": "mxl-decklink", "direction": channel.direction})));
        }
        out.push(device("x763-intercom-bridge".into(), "X763 INTERCOM BRIDGE".into(), "intercom-bridge", state.links.intercom.online, "", false, "/api/gateways#intercom".into(), json!({"function": "mxl-talktome-bridge", "talker": state.intercom.talker})));
        out
    }
}

/// Takes the second leg's defaults of every essence of `group` into `kept` (RED off), or puts them back (RED on).
fn second_legs(group: &mut Value, on: bool, kept: &mut Map<String, Value>) {
    for kind in ["video", "audio", "anc"] {
        for essence in group[kind].as_array_mut().into_iter().flatten() {
            let unique_id = essence["uid"].as_str().unwrap_or_default().to_string();
            let Some(legs) = essence.pointer_mut("/defaults/legs").and_then(Value::as_array_mut) else { continue };
            if !on && legs.len() > 1 {
                kept.insert(unique_id, legs.remove(1));
            } else if on && legs.len() == 1 {
                if let Some(leg) = kept.remove(&unique_id) {
                    legs.push(leg);
                }
            }
        }
    }
}

/// Gives the groups of the ST 2110 gateway's `GET /api/config` answer.
fn configured_groups(document: &Value) -> Vec<Value> {
    document["file"]["groups"].as_array().or_else(|| document["effective"]["groups"].as_array()).cloned().unwrap_or_default()
}

/// Gives a group's loss counters: packets lost on leg P, on leg R, and frames dropped, summed over its essences.
fn group_counters(group: &Value) -> (u64, u64, u64) {
    let mut counters = (0, 0, 0);
    for essence in group["essences"].as_array().into_iter().flatten() {
        let legs = essence["legs"].as_array().cloned().unwrap_or_default();
        counters.0 += legs.first().and_then(|leg| leg["lost"].as_u64()).unwrap_or(0);
        counters.1 += legs.get(1).and_then(|leg| leg["lost"].as_u64()).unwrap_or(0);
        counters.2 += essence["frames"]["dropped"].as_u64().unwrap_or(0) + essence["late_frames"].as_u64().unwrap_or(0);
    }
    counters
}

/// Reads a true / false value as the Tap does.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().unwrap_or(0.0) != 0.0,
        Value::String(text) => matches!(text.to_lowercase().as_str(), "1" | "true" | "on" | "yes"),
        _ => false,
    }
}

/// Reads a number or a number in text.
fn number_of(value: &Value) -> Option<f64> {
    value.as_f64().or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))
}

#[derive(Debug)]
enum St2110Change {
    Enable(bool),
    Red(bool),
    Source(String),
}
#[derive(Debug)]
enum SrtChange {
    Direction(String),
    Mode(String),
    Port(u16),
    Host(String),
    Latency(u32),
    Passphrase(String),
    Enable(bool),
    Source(String),
}
#[derive(Debug)]
enum SdiChange {
    Direction(String),
    Format(String),
    Enable(bool),
    Source(String),
}

/// One change of a POST body.
#[derive(Debug)]
enum Change {
    St(usize, St2110Change),
    Srt(usize, SrtChange),
    Sdi(usize, SdiChange),
    Talker(String),
    Talk(bool),
    Tally(bool),
    Urls(Vec<(String, String)>),
}

/// Reads the whole POST body into its changes before anything is sent. Errors: the field that is wrong.
fn parse(body: &Map<String, Value>) -> Result<Vec<Change>, String> {
    let mut changes = Vec::new();
    let text = |value: &Value, key: &str| value.as_str().map(String::from).ok_or(format!("{key} wants text"));
    let one_of = |value: &Value, key: &str, list: &[&str]| -> Result<String, String> {
        let found = value.as_str().unwrap_or_default().to_string();
        if list.contains(&found.as_str()) { Ok(found) } else { Err(format!("{key} is one of {}", list.join(", "))) }
    };
    let module = |fields: &Map<String, Value>, key: &str, maximum: usize| -> Result<usize, String> {
        fields.get("n").and_then(number_of).map(|number| number as usize).filter(|number| (1..=maximum).contains(number)).ok_or(format!("{key}.n is 1 … {maximum}"))
    };
    if let Some(fields) = body.get("st2110").and_then(|value| value.as_object()) {
        let number = module(fields, "st2110", lists::ST2110)?;
        for (key, value) in fields.iter().filter(|(key, _)| *key != "n") {
            changes.push(Change::St(number, match key.as_str() {
                "enable" => St2110Change::Enable(truthy(value)),
                "red" => St2110Change::Red(truthy(value)),
                "source" => St2110Change::Source(text(value, "st2110.source")?),
                _ => return Err(format!("st2110.{key} is not a control")),
            }));
        }
    }
    if let Some(fields) = body.get("srt").and_then(|value| value.as_object()) {
        let number = module(fields, "srt", lists::SRT)?;
        for (key, value) in fields.iter().filter(|(key, _)| *key != "n") {
            changes.push(Change::Srt(number, match key.as_str() {
                "direction" => SrtChange::Direction(one_of(value, "srt.direction", &["ingest", "egress"])?),
                "mode" => SrtChange::Mode(one_of(value, "srt.mode", &["caller", "listener"])?),
                "port" => SrtChange::Port(number_of(value).filter(|port| (1.0..=65535.0).contains(port)).ok_or("srt.port is 1 … 65535")? as u16),
                "host" => SrtChange::Host(text(value, "srt.host")?.trim().to_string()),
                "latency_ms" => SrtChange::Latency(number_of(value).filter(|latency| (20.0..=8000.0).contains(latency)).ok_or("srt.latency_ms is 20 … 8000")? as u32),
                "passphrase" => {
                    let passphrase = text(value, "srt.passphrase")?;
                    if !passphrase.is_empty() && !(10..=79).contains(&passphrase.chars().count()) {
                        return Err("srt.passphrase is 10 … 79 characters (or empty: none)".into());
                    }
                    SrtChange::Passphrase(passphrase)
                }
                "enable" => SrtChange::Enable(truthy(value)),
                "source" => SrtChange::Source(text(value, "srt.source")?),
                _ => return Err(format!("srt.{key} is not a control")),
            }));
        }
    }
    if let Some(fields) = body.get("sdi").and_then(|value| value.as_object()) {
        let number = module(fields, "sdi", lists::SDI)?;
        for (key, value) in fields.iter().filter(|(key, _)| *key != "n") {
            changes.push(Change::Sdi(number, match key.as_str() {
                "direction" => SdiChange::Direction(one_of(value, "sdi.direction", &["input", "output"])?),
                "format" => SdiChange::Format(one_of(value, "sdi.format", &lists::SDI_FORMATS)?),
                "enable" => SdiChange::Enable(truthy(value)),
                "source" => SdiChange::Source(text(value, "sdi.source")?),
                _ => return Err(format!("sdi.{key} is not a control")),
            }));
        }
    }
    if let Some(fields) = body.get("intercom").and_then(|value| value.as_object()) {
        for (key, value) in fields {
            changes.push(match key.as_str() {
                "talker" => Change::Talker(text(value, "intercom.talker")?),
                "talk" => Change::Talk(truthy(value)),
                "tally" => Change::Tally(truthy(value)),
                _ => return Err(format!("intercom.{key} is not a control")),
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
        return Err("the body names no control (st2110, srt, sdi, intercom, urls)".into());
    }
    Ok(changes)
}
