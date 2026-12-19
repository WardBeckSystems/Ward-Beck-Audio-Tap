// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! GATEWAYS: video in and out of the MXL domain, as control (XTM #199, MXL VIDEO set #185). The XTM shows it as the
//! MXL VIDEO ▸ GATEWAYS bucket, in the MXL look only.
//!
//! Each module is a set of IS-12 parameters of this plugin (`gateways`) and drives one MXL function in its own
//! container over its HTTP API and NMOS IS-05. The Tap never links their code and never shows their picture.
//!
//!   X760 ST 2110 IN/OUT  ×2   mxl-st2110-gateway group n: SOURCE (an SDP from DISCOVERY for IN, an MXL video flow
//!                             for OUT, both by IS-05), ENABLE, 2022-7 RED; LOSS lamps of legs P and R
//!   X761 SRT IN/OUT      ×2   mxl-srt-gateway channel wbs-srt-n: IN/OUT, CALLER/LISTENER, PORT, HOST, LATENCY,
//!                             PASSPHRASE, ENABLE, SOURCE (OUT); CONNECTED lamp, BITRATE
//!   X762 SDI IN/OUT      ×2   mxl-decklink channel n−1: IN/OUT, FORMAT, ENABLE, SOURCE (OUT); SIGNAL lamp
//!   X763 INTERCOM BRIDGE      mxl-talktome-bridge: TALKER ring, TALK, TALLY OUT; LISTEN lamp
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
#[cfg(test)]
mod tests;
pub use plugin::plug;

use serde::Serialize;
use serde_json::{json, Map, Value};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

/// What the Tap needs of the other plugins, given by the caller. Why: the tests give their own; the plugin gives the
/// MXL engine's domain scan and DISCOVERY's SDP files (`wbs_plugin::route_get`), never another crate.
pub struct Env<'a> {
    /// the Tap's MXL domain scan (`services::mxl().scan_all_domains()`)
    pub scan: &'a dyn Fn() -> Value,
    /// the SDP text of a DISCOVERY session by its tag
    pub sdp: &'a dyn Fn(&str) -> Option<String>,
}

/// What the Tap keeps of its own: where the functions answer, the sources picked (with their names) and the talker.
#[derive(Clone, Debug, PartialEq)]
pub struct Cfg {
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
    pub talker: String,
}

impl Default for Cfg {
    /// The ports of the install's Compose file (INTEGRATION.md).
    fn default() -> Cfg {
        Cfg {
            st2110: "http://127.0.0.1:8140".into(),
            st2110_node: "http://127.0.0.1:8141".into(),
            srt: "http://127.0.0.1:8120".into(),
            sdi: "http://127.0.0.1:8150".into(),
            intercom: "http://127.0.0.1:8210".into(),
            st_source: vec![Default::default(); lists::ST2110],
            srt_source: vec![Default::default(); lists::SRT],
            sdi_source: vec![Default::default(); lists::SDI],
            talker: String::new(),
        }
    }
}

impl Cfg {
    /// Reads the settings from JSON (missing keys: the defaults). Why: gateways.json after a restart.
    fn from_json(v: &Value) -> Cfg {
        let mut c = Cfg::default();
        let s = |k: &str, d: &mut String| {
            if let Some(x) = v[k].as_str() {
                *d = x.to_string();
            }
        };
        s("st2110", &mut c.st2110);
        s("st2110_node", &mut c.st2110_node);
        s("srt", &mut c.srt);
        s("sdi", &mut c.sdi);
        s("intercom", &mut c.intercom);
        s("talker", &mut c.talker);
        let pairs = |k: &str, d: &mut Vec<(String, String)>| {
            for (i, p) in v[k].as_array().into_iter().flatten().enumerate().take(d.len()) {
                d[i] = (p[0].as_str().unwrap_or_default().into(), p[1].as_str().unwrap_or_default().into());
            }
        };
        pairs("st_source", &mut c.st_source);
        pairs("srt_source", &mut c.srt_source);
        pairs("sdi_source", &mut c.sdi_source);
        c
    }
    /// Gives the settings as JSON. Why: gateways.json.
    fn json(&self) -> Value {
        json!({"st2110": self.st2110, "st2110_node": self.st2110_node, "srt": self.srt, "sdi": self.sdi, "intercom": self.intercom,
            "st_source": self.st_source, "srt_source": self.srt_source, "sdi_source": self.sdi_source, "talker": self.talker})
    }
}

/// The last replies of the functions, and the loss counters of the last poll. Why: GET answers at once.
#[derive(Default, Clone)]
struct Seen {
    st_status: Option<Value>,
    srt_channels: Option<Vec<Value>>,
    srt_status: Vec<Value>,
    sdi_status: Option<Value>,
    sdi_values: Value,
    ic_status: Option<Value>,
    ic_settings: Value,
    /// group uid → (lost on P, lost on R, dropped frames) at the last poll
    counters: HashMap<String, (u64, u64, u64)>,
    /// group uid → (loss on P, loss on R) since the poll before
    loss: HashMap<String, (bool, bool)>,
    errors: [String; 4],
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
    pub n: usize,
    /// the gateway's group ("" = the gateway has no group n)
    pub uid: String,
    pub label: String,
    /// ingest (IN) / egress (OUT)
    pub direction: String,
    pub enable: bool,
    /// ST 2022-7: two legs
    pub red: bool,
    pub state: String,
    pub source: String,
    pub source_label: String,
    /// packets lost on leg P (R) since the poll before: the LOSS lamps (IS-07 tallies)
    pub loss_p: bool,
    pub loss_r: bool,
    pub lost_p: u64,
    pub lost_r: u64,
    pub dropped: u64,
    pub flow_id: String,
}

/// One X761.
#[derive(Serialize, Clone, Debug)]
pub struct Srt {
    pub n: usize,
    pub id: String,
    /// the gateway has the channel
    pub exists: bool,
    pub direction: String,
    pub mode: String,
    pub port: u16,
    pub host: String,
    pub latency_ms: u32,
    pub passphrase_set: bool,
    pub enable: bool,
    pub connected: bool,
    pub bitrate_mbps: f64,
    pub state: String,
    pub source: String,
    pub source_label: String,
    pub flow_id: String,
}

/// One X762.
#[derive(Serialize, Clone, Debug)]
pub struct Sdi {
    pub n: usize,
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
    /// the talker is mapped to a TSL tally index
    pub tally: bool,
    /// its tally is on programme now
    pub tally_pgm: bool,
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
fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Gives a string field of `v` ("" when missing).
fn s(v: &Value, k: &str) -> String {
    v[k].as_str().unwrap_or_default().to_string()
}

/// The SRT channel id of module `n`. Why: the Tap makes its own channels in the gateway and finds them by id.
pub fn srt_id(n: usize) -> String {
    format!("wbs-srt-{n}")
}

/// The GATEWAYS controller. Why a struct: each test makes its own against its own mock functions.
pub struct Gateways {
    cfg: Mutex<Cfg>,
    seen: Mutex<Seen>,
    agent: ureq::Agent,
    save: Option<PathBuf>,
    ticks: Mutex<u64>,
}

impl Gateways {
    /// Makes the controller with settings `cfg`; `save`: the file that keeps them.
    pub fn new(cfg: Cfg, save: Option<PathBuf>) -> Gateways {
        Gateways { cfg: Mutex::new(cfg), seen: Mutex::new(Seen::default()), agent: http::agent(), save, ticks: Mutex::new(0) }
    }
    /// Makes the controller from gateways.json at `path`.
    pub fn load(path: PathBuf) -> Gateways {
        let v = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str::<Value>(&t).ok()).unwrap_or(Value::Null);
        Gateways::new(Cfg::from_json(&v), Some(path))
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

    /// Reads every function once. The ST 2110 loss lamps light when a counter rose since the poll before.
    /// Why: the poll thread calls it each second, so that the lamps (IS-07) follow with no page open.
    pub fn refresh(&self) {
        let c = self.cfg();
        let a = &self.agent;
        let n = {
            let mut t = lock(&self.ticks);
            *t += 1;
            *t
        };
        let st = http::get(a, &c.st2110, "/api/status");
        let srt_ch = http::get(a, &c.srt, "/api/v1/channels");
        let srt_st = srt_ch.as_ref().ok().and_then(|_| http::get(a, &c.srt, "/api/v1/status").ok());
        let sdi = http::get(a, &c.sdi, "/api/status");
        let sdi_cfg = if n % 5 == 1 || lock(&self.seen).sdi_values.is_null() { sdi.as_ref().ok().and_then(|_| http::get(a, &c.sdi, "/api/config").ok()) } else { None };
        let ic = http::get(a, &c.intercom, "/api/v1/status");
        let ic_set = ic.as_ref().ok().and_then(|_| http::get(a, &c.intercom, "/api/v1/settings").ok());
        let mut s = lock(&self.seen);
        s.errors[0] = st.as_ref().err().cloned().unwrap_or_default();
        s.st_status = st.ok();
        if let Some(stv) = s.st_status.clone() {
            for g in stv["groups"].as_array().into_iter().flatten() {
                let uid = g["uid"].as_str().unwrap_or_default().to_string();
                let now = group_counters(g);
                let before = s.counters.insert(uid.clone(), now);
                let lit = before.map_or((false, false), |b| (now.0 > b.0 || now.2 > b.2, now.1 > b.1));
                s.loss.insert(uid, lit);
            }
        }
        s.errors[1] = srt_ch.as_ref().err().cloned().unwrap_or_default();
        s.srt_channels = srt_ch.ok().map(|v| v["channels"].as_array().cloned().or_else(|| v.as_array().cloned()).unwrap_or_default());
        s.srt_status = srt_st.map(|v| v["channels"].as_array().cloned().unwrap_or_default()).unwrap_or_default();
        s.errors[2] = sdi.as_ref().err().cloned().unwrap_or_default();
        s.sdi_status = sdi.ok();
        if let Some(v) = sdi_cfg {
            s.sdi_values = v["values"].clone();
        }
        s.errors[3] = ic.as_ref().err().cloned().unwrap_or_default();
        s.ic_status = ic.ok();
        s.ic_settings = ic_set.unwrap_or(Value::Null);
    }

    /// Gives the state for GET /api/gateways.
    pub fn status(&self) -> State {
        let c = self.cfg();
        let seen = lock(&self.seen).clone();
        let groups = seen.st_status.as_ref().and_then(|v| v["groups"].as_array().cloned()).unwrap_or_default();
        let st2110 = (1..=lists::ST2110)
            .map(|n| {
                let g = groups.get(n - 1).cloned().unwrap_or(Value::Null);
                let uid = s(&g, "uid");
                let (lp, lr, dr) = group_counters(&g);
                let (loss_p, loss_r) = seen.loss.get(&uid).copied().unwrap_or_default();
                let ess = g["essences"].as_array().cloned().unwrap_or_default();
                let video = ess.iter().find(|e| e["type"] == "video").cloned().unwrap_or(Value::Null);
                St2110 {
                    n,
                    label: s(&g, "label"),
                    direction: s(&g, "direction"),
                    enable: g["enabled"].as_bool().unwrap_or(false),
                    red: g["redundancy"].as_bool().unwrap_or_else(|| ess.iter().any(|e| e["legs"].as_array().is_some_and(|l| l.len() > 1))),
                    state: s(&video, "state"),
                    source: c.st_source[n - 1].0.clone(),
                    source_label: c.st_source[n - 1].1.clone(),
                    loss_p,
                    loss_r,
                    lost_p: lp,
                    lost_r: lr,
                    dropped: dr,
                    flow_id: s(&video, "flow_id"),
                    uid,
                }
            })
            .collect();
        let chans = seen.srt_channels.clone().unwrap_or_default();
        let srt = (1..=lists::SRT)
            .map(|n| {
                let id = srt_id(n);
                let ch = chans.iter().find(|x| x["id"].as_str() == Some(&id)).cloned();
                let stv = seen.srt_status.iter().find(|x| x["id"].as_str() == Some(&id)).cloned().unwrap_or(Value::Null);
                let cv = ch.clone().unwrap_or(Value::Null);
                let mode = cv["srt"]["mode"].as_str().unwrap_or("listener").to_string();
                let port = if mode == "listener" { cv["srt"]["local_port"].as_u64() } else { cv["srt"]["remote_port"].as_u64() };
                Srt {
                    n,
                    exists: ch.is_some(),
                    direction: cv["direction"].as_str().unwrap_or("ingest").to_string(),
                    port: port.unwrap_or(9000 + n as u64 - 1) as u16,
                    host: s(&cv["srt"], "remote_host"),
                    latency_ms: cv["srt"]["latency_ms"].as_u64().unwrap_or(200) as u32,
                    passphrase_set: cv["srt"]["passphrase_set"].as_bool().unwrap_or(false),
                    enable: cv["enabled"].as_bool().unwrap_or(false),
                    connected: stv["srt"]["connected"].as_bool().unwrap_or(false),
                    bitrate_mbps: (stv["srt"]["bitrate_bps"].as_f64().unwrap_or(0.0) / 1e4).round() / 100.0,
                    state: s(&stv, "state"),
                    source: c.srt_source[n - 1].0.clone(),
                    source_label: c.srt_source[n - 1].1.clone(),
                    flow_id: s(&stv["flows"], "video"),
                    mode,
                    id,
                }
            })
            .collect();
        let sdi_ch = seen.sdi_status.as_ref().and_then(|v| v["channels"].as_array().cloned()).unwrap_or_default();
        let val = |k: String| seen.sdi_values[&k]["value"].clone();
        let sdi = (1..=lists::SDI)
            .map(|n| {
                let x = n - 1;
                let ch = sdi_ch.iter().find(|c| c["index"].as_u64() == Some(x as u64)).cloned().unwrap_or(Value::Null);
                let dir = ch["direction"].as_str().map(String::from).or_else(|| val(format!("CH{x}_DIRECTION")).as_str().map(String::from)).unwrap_or_default();
                Sdi {
                    n,
                    format: ch["video_mode_setting"].as_str().map(String::from).or_else(|| val(format!("CH{x}_VIDEO_MODE")).as_str().map(String::from)).unwrap_or_default(),
                    active_format: s(&ch, "active_video_mode"),
                    enable: truthy(&val(format!("CH{x}_MXL_ACTIVE"))) || (ch.is_object() && val(format!("CH{x}_MXL_ACTIVE")).is_null()),
                    signal: ch["signal_locked"].as_bool().unwrap_or(false),
                    state: s(&ch, "state"),
                    source: c.sdi_source[x].0.clone(),
                    source_label: c.sdi_source[x].1.clone(),
                    flow_id: s(&ch, "active_video_flow_id"),
                    direction: dir,
                }
            })
            .collect();
        let ic = seen.ic_status.clone().unwrap_or(Value::Null);
        let ports = ic["ports"].as_array().cloned().unwrap_or_default();
        let talkers: Vec<Talker> = ports.iter().filter(|p| p["kind"].as_str().unwrap_or("user") == "user").map(|p| Talker { id: s(p, "id"), label: s(p, "label") }).collect();
        let me = ports.iter().find(|p| p["id"].as_str() == Some(&c.talker)).cloned().unwrap_or(Value::Null);
        let label = s(&me, "label");
        let maps = ic["tally"]["mappings"].as_array().cloned().unwrap_or_default();
        let mine = maps.iter().find(|m| !label.is_empty() && m["user"].as_str() == Some(&label));
        let intercom = Intercom {
            talker: c.talker.clone(),
            talk: me["talking"].as_bool().unwrap_or(false),
            listen: me["consumers"].as_array().is_some_and(|l| l.iter().any(|x| x["active"].as_bool().unwrap_or(false))),
            tally: mine.is_some(),
            tally_pgm: mine.is_some_and(|m| m["pgm"].as_bool().unwrap_or(false)),
            talker_label: label,
            talkers,
        };
        let link = |url: &str, on: bool, e: &str| Link { url: url.into(), online: on, error: e.into() };
        State {
            links: Links {
                st2110: link(&c.st2110, seen.st_status.is_some(), &seen.errors[0]),
                srt: link(&c.srt, seen.srt_channels.is_some(), &seen.errors[1]),
                sdi: link(&c.sdi, seen.sdi_status.is_some(), &seen.errors[2]),
                intercom: link(&c.intercom, seen.ic_status.is_some(), &seen.errors[3]),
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
    pub fn post(&self, d: &Map<String, Value>, env: &Env) -> Result<Value, String> {
        let ops = parse(d)?;
        if lock(&self.seen).st_status.is_none() && ops.iter().any(|o| matches!(o, Op::St(..))) {
            self.refresh();
        }
        for op in ops {
            self.apply(op, env)?;
        }
        self.keep();
        self.refresh();
        Ok(self.status_json())
    }

    /// Sends one change to its function.
    fn apply(&self, op: Op, env: &Env) -> Result<(), String> {
        let c = self.cfg();
        let a = &self.agent;
        match op {
            Op::St(n, StOp::Enable(on)) => self.st_group(n, |g| g["enabled"] = json!(on))?,
            Op::St(n, StOp::Red(on)) => self.st_group(n, |g| g["redundancy"] = json!(on))?,
            Op::St(n, StOp::Source(v)) => {
                let g = self.status().st2110[n - 1].clone();
                if g.uid.is_empty() {
                    return Err(format!("st2110 {n}: the gateway has no group {n}"));
                }
                let label = if g.direction == "egress" {
                    let flow = v.trim_start_matches("rxs:").trim_start_matches("mxl:");
                    let (dom, label, _) = http::find_flow(&(env.scan)(), flow).ok_or_else(|| format!("st2110 {n}: {flow} is in no MXL domain of this Tap"))?;
                    let rx = http::receiver_id(a, &c.st2110, &g.label, "video")?;
                    http::connect_mxl(a, &c.st2110, &rx, &dom, flow)?;
                    label
                } else {
                    let tag = v.strip_prefix("rxs:").ok_or_else(|| format!("st2110 {n}: an IN takes a stream (rxs:<tag>) from DISCOVERY"))?;
                    let sdp = (env.sdp)(tag).ok_or_else(|| format!("st2110 {n}: DISCOVERY has no SDP {tag}"))?;
                    let rx = http::receiver_id(a, &c.st2110_node, &g.label, "video")?;
                    http::connect_sdp(a, &c.st2110_node, &rx, &sdp)?;
                    sdp.lines().find_map(|l| l.strip_prefix("s=")).unwrap_or(tag).trim().to_string()
                };
                lock(&self.cfg).st_source[n - 1] = (v, label);
            }
            Op::Srt(n, op) => self.srt(n, op, env)?,
            Op::Sdi(n, op) => self.sdi(n, op, env)?,
            Op::Talker(id) => lock(&self.cfg).talker = id,
            Op::Talk(on) => {
                let t = self.talker()?;
                http::call(a, "POST", &c.intercom, &format!("/api/v1/ports/{t}/talk"), Some(&json!({"action": if on { "on" } else { "off" }})))?;
            }
            Op::Tally(on) => {
                let st = self.status();
                let t = self.talker()?;
                let label = st.intercom.talker_label.clone();
                let index = st.intercom.talkers.iter().position(|x| x.id == t).unwrap_or(0);
                let set = http::get(a, &c.intercom, "/api/v1/settings")?;
                let mut tally = set["tally"].clone();
                if !tally.is_object() {
                    tally = json!({"production_id": 0, "mappings": []});
                }
                let mut maps: Vec<Value> = tally["mappings"].as_array().cloned().unwrap_or_default();
                maps.retain(|m| m["user"].as_str() != Some(&label));
                if on {
                    maps.push(json!({"index": index, "user": label}));
                }
                tally["mappings"] = json!(maps);
                http::call(a, "PUT", &c.intercom, "/api/v1/settings", Some(&json!({"tally": tally})))?;
            }
            Op::Urls(u) => {
                let mut k = lock(&self.cfg);
                for (key, v) in u {
                    match key.as_str() {
                        "st2110" => k.st2110 = v,
                        "st2110_node" => k.st2110_node = v,
                        "srt" => k.srt = v,
                        "sdi" => k.sdi = v,
                        "intercom" => k.intercom = v,
                        _ => {}
                    }
                }
            }
        }
        Ok(())
    }

    /// Gives the talker picked. Errors: none picked.
    fn talker(&self) -> Result<String, String> {
        let t = self.cfg().talker;
        if t.is_empty() { Err("intercom: pick a talker first".into()) } else { Ok(t) }
    }

    /// Changes group `n` of the ST 2110 gateway with `f` and sends it whole (PUT /api/groups/{uid}, If-Match its
    /// config's etag). Why: the gateway takes a group whole; the Tap changes only the one key.
    fn st_group(&self, n: usize, f: impl Fn(&mut Value)) -> Result<(), String> {
        let c = self.cfg();
        let a = &self.agent;
        let uid = self.status().st2110[n - 1].uid.clone();
        if uid.is_empty() {
            return Err(format!("st2110 {n}: the gateway has no group {n}"));
        }
        let conf = http::get(a, &c.st2110, "/api/config")?;
        let groups = conf["file"]["groups"].as_array().or_else(|| conf["effective"]["groups"].as_array()).cloned().unwrap_or_default();
        let mut g = groups.into_iter().find(|g| g["uid"].as_str() == Some(&uid)).ok_or_else(|| format!("st2110 {n}: group {uid} is not in the config"))?;
        f(&mut g);
        let etag = conf["etag"].as_str().unwrap_or_default().to_string();
        let h: Vec<(&str, &str)> = if etag.is_empty() { vec![] } else { vec![("If-Match", etag.as_str())] };
        http::call_with(a, "PUT", &c.st2110, &format!("/api/groups/{uid}"), Some(&g), &h)?;
        Ok(())
    }

    /// Sends one change of SRT module `n`: makes its channel first when the gateway has none (a listener on its own
    /// port, off), then sends only the changed keys (the gateway keeps the rest of the channel).
    fn srt(&self, n: usize, op: SrtOp, env: &Env) -> Result<(), String> {
        let c = self.cfg();
        let a = &self.agent;
        let id = srt_id(n);
        let st = self.status().srt[n - 1].clone();
        if !st.exists {
            let ch = json!({"id": id, "label": format!("WBS SRT {n}"), "direction": "ingest", "enabled": false,
                "srt": {"mode": "listener", "local_port": 9000 + n - 1, "latency_ms": 200}});
            http::call(a, "POST", &c.srt, "/api/v1/channels", Some(&ch))?;
        }
        let body = match op {
            SrtOp::Direction(d) => json!({"direction": d}),
            SrtOp::Mode(m) => {
                let port = st.port;
                if m == "listener" { json!({"srt": {"mode": m, "local_port": port}}) } else { json!({"srt": {"mode": m, "remote_port": port}}) }
            }
            SrtOp::Port(p) => if st.mode == "listener" { json!({"srt": {"local_port": p}}) } else { json!({"srt": {"remote_port": p}}) },
            SrtOp::Host(h) => json!({"srt": {"remote_host": h}}),
            SrtOp::Latency(ms) => json!({"srt": {"latency_ms": ms}}),
            SrtOp::Passphrase(p) => json!({"srt": {"passphrase": p}}),
            SrtOp::Enable(on) => json!({"enabled": on}),
            SrtOp::Source(v) => {
                let flow = v.trim_start_matches("rxs:").trim_start_matches("mxl:").to_string();
                let (dom, label, audio) = http::find_flow(&(env.scan)(), &flow).ok_or_else(|| format!("srt {n}: {flow} is in no MXL domain of this Tap"))?;
                let route = json!({"video_flow": flow, "video_domain": dom, "video_active": true,
                    "audio_flow": audio.clone().unwrap_or_default(), "audio_domain": dom, "audio_active": audio.is_some()});
                http::call(a, "POST", &c.srt, &format!("/api/v1/channels/{id}/route"), Some(&route))?;
                lock(&self.cfg).srt_source[n - 1] = (v, label);
                return Ok(());
            }
        };
        http::call(a, "PUT", &c.srt, &format!("/api/v1/channels/{id}"), Some(&body))?;
        Ok(())
    }

    /// Sends one change of SDI module `n` (DeckLink channel n−1) as flat config keys (PUT /api/config {"set": …}).
    /// IN/OUT also sets its sub-device, its flow label and, for an input, the Tap's stable flow id.
    fn sdi(&self, n: usize, op: SdiOp, env: &Env) -> Result<(), String> {
        let c = self.cfg();
        let x = n - 1;
        let k = |name: &str| format!("CH{x}_{name}");
        let mut set = Map::new();
        match op {
            SdiOp::Direction(d) => {
                set.insert(k("DIRECTION"), json!(d));
                set.insert(k("SUBDEVICE_INDEX"), json!(x));
                set.insert(k("MXL_VIDEO_FLOW_LABEL"), json!(format!("WBS SDI {n}")));
                if d == "input" {
                    set.insert(k("MXL_VIDEO_FLOW_ID"), json!(lists::uuid_of(&format!("wbs-video-sdi-{n}"))));
                } else if self.status().sdi[x].format == "auto" {
                    set.insert(k("VIDEO_MODE"), json!("HD1080p50")); // an output cannot detect
                }
            }
            SdiOp::Format(f) => {
                if f == "auto" && self.status().sdi[x].direction == "output" {
                    return Err(format!("sdi {n}: an output needs a format (auto is for inputs)"));
                }
                set.insert(k("VIDEO_MODE"), json!(f));
            }
            SdiOp::Enable(on) => {
                set.insert(k("MXL_ACTIVE"), json!(on));
            }
            SdiOp::Source(v) => {
                if self.status().sdi[x].direction != "output" {
                    return Err(format!("sdi {n}: only an OUT takes a source"));
                }
                let flow = v.trim_start_matches("rxs:").trim_start_matches("mxl:").to_string();
                let (_, label, _) = http::find_flow(&(env.scan)(), &flow).ok_or_else(|| format!("sdi {n}: {flow} is in no MXL domain of this Tap"))?;
                set.insert(k("MXL_VIDEO_FLOW_ID"), json!(flow));
                lock(&self.cfg).sdi_source[x] = (v, label);
            }
        }
        http::call(&self.agent, "PUT", &c.sdi, "/api/config", Some(&json!({"set": set})))?;
        lock(&self.seen).sdi_values = Value::Null; // read the config again on the next poll
        Ok(())
    }

    /// Gives the modules as devices, with the flows their functions write or read. Why: GET /api/plugins, NMOS.
    pub fn devices(&self) -> Vec<wbs_plugin::Device> {
        let st = self.status();
        let mut out = Vec::new();
        let dev = |id: String, label: String, kind: &str, on: bool, flow: &str, out_dir: bool, ep: String, extra: Value| {
            let f = if flow.is_empty() { vec![] } else { vec![flow.to_string()] };
            wbs_plugin::Device { id, label, kind: kind.into(), on, writes: if out_dir { vec![] } else { f.clone() }, reads: if out_dir { f } else { vec![] }, endpoints: vec![ep], extra }
        };
        for g in &st.st2110 {
            let outd = g.direction == "egress";
            let flow = if outd { g.source.trim_start_matches("mxl:").to_string() } else { g.flow_id.clone() };
            out.push(dev(format!("wbs-video-st2110-{}", g.n), format!("X760 ST 2110 {}", g.n), "video-gateway", g.enable, &flow, outd, format!("/api/gateways#st2110-{}", g.n), json!({"function": "mxl-st2110-gateway", "group": g.uid, "direction": g.direction})));
        }
        for c in &st.srt {
            let outd = c.direction == "egress";
            let flow = if outd { c.source.trim_start_matches("mxl:").to_string() } else { c.flow_id.clone() };
            out.push(dev(format!("wbs-video-srt-{}", c.n), format!("X761 SRT {}", c.n), "video-gateway", c.enable, &flow, outd, format!("/api/gateways#srt-{}", c.n), json!({"function": "mxl-srt-gateway", "channel": c.id, "mode": c.mode})));
        }
        for d in &st.sdi {
            let outd = d.direction == "output";
            let flow = if outd { d.source.trim_start_matches("mxl:").to_string() } else if d.direction == "input" { lists::uuid_of(&format!("wbs-video-sdi-{}", d.n)) } else { String::new() };
            out.push(dev(format!("wbs-video-sdi-{}", d.n), format!("X762 SDI {}", d.n), "video-gateway", d.enable, &flow, outd, format!("/api/gateways#sdi-{}", d.n), json!({"function": "mxl-decklink", "direction": d.direction})));
        }
        out.push(dev("x763-intercom-bridge".into(), "X763 INTERCOM BRIDGE".into(), "intercom-bridge", st.links.intercom.online, "", false, "/api/gateways#intercom".into(), json!({"function": "mxl-talktome-bridge", "talker": st.intercom.talker})));
        out
    }
}

/// Gives a group's loss counters: packets lost on leg P, on leg R, and frames dropped, summed over its essences.
fn group_counters(g: &Value) -> (u64, u64, u64) {
    let mut c = (0, 0, 0);
    for e in g["essences"].as_array().into_iter().flatten() {
        let legs = e["legs"].as_array().cloned().unwrap_or_default();
        c.0 += legs.first().and_then(|l| l["lost"].as_u64()).unwrap_or(0);
        c.1 += legs.get(1).and_then(|l| l["lost"].as_u64()).unwrap_or(0);
        c.2 += e["frames"]["dropped"].as_u64().unwrap_or(0) + e["late_frames"].as_u64().unwrap_or(0);
    }
    c
}

/// Reads a bool as the Tap does.
fn truthy(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().unwrap_or(0.0) != 0.0,
        Value::String(t) => matches!(t.to_lowercase().as_str(), "1" | "true" | "on" | "yes"),
        _ => false,
    }
}

/// Reads a number or a number in text.
fn num(v: &Value) -> Option<f64> {
    v.as_f64().or_else(|| v.as_str().and_then(|t| t.trim().parse().ok()))
}

#[derive(Debug)]
enum StOp {
    Enable(bool),
    Red(bool),
    Source(String),
}
#[derive(Debug)]
enum SrtOp {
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
enum SdiOp {
    Direction(String),
    Format(String),
    Enable(bool),
    Source(String),
}

/// One change of a POST body.
#[derive(Debug)]
enum Op {
    St(usize, StOp),
    Srt(usize, SrtOp),
    Sdi(usize, SdiOp),
    Talker(String),
    Talk(bool),
    Tally(bool),
    Urls(Vec<(String, String)>),
}

/// Reads the whole POST body into its changes before anything is sent. Errors: the field that is wrong.
fn parse(d: &Map<String, Value>) -> Result<Vec<Op>, String> {
    let mut ops = Vec::new();
    let text = |v: &Value, k: &str| v.as_str().map(String::from).ok_or(format!("{k} wants text"));
    let one_of = |v: &Value, k: &str, list: &[&str]| -> Result<String, String> {
        let t = v.as_str().unwrap_or_default().to_string();
        if list.contains(&t.as_str()) { Ok(t) } else { Err(format!("{k} is one of {}", list.join(", "))) }
    };
    let module = |m: &Map<String, Value>, k: &str, max: usize| -> Result<usize, String> {
        m.get("n").and_then(num).map(|n| n as usize).filter(|n| (1..=max).contains(n)).ok_or(format!("{k}.n is 1 … {max}"))
    };
    if let Some(m) = d.get("st2110").and_then(|v| v.as_object()) {
        let n = module(m, "st2110", lists::ST2110)?;
        for (k, v) in m.iter().filter(|(k, _)| *k != "n") {
            ops.push(Op::St(n, match k.as_str() {
                "enable" => StOp::Enable(truthy(v)),
                "red" => StOp::Red(truthy(v)),
                "source" => StOp::Source(text(v, "st2110.source")?),
                _ => return Err(format!("st2110.{k} is not a control")),
            }));
        }
    }
    if let Some(m) = d.get("srt").and_then(|v| v.as_object()) {
        let n = module(m, "srt", lists::SRT)?;
        for (k, v) in m.iter().filter(|(k, _)| *k != "n") {
            ops.push(Op::Srt(n, match k.as_str() {
                "direction" => SrtOp::Direction(one_of(v, "srt.direction", &["ingest", "egress"])?),
                "mode" => SrtOp::Mode(one_of(v, "srt.mode", &["caller", "listener"])?),
                "port" => SrtOp::Port(num(v).filter(|p| (1.0..=65535.0).contains(p)).ok_or("srt.port is 1 … 65535")? as u16),
                "host" => SrtOp::Host(text(v, "srt.host")?.trim().to_string()),
                "latency_ms" => SrtOp::Latency(num(v).filter(|p| (20.0..=8000.0).contains(p)).ok_or("srt.latency_ms is 20 … 8000")? as u32),
                "passphrase" => {
                    let p = text(v, "srt.passphrase")?;
                    if !p.is_empty() && !(10..=79).contains(&p.chars().count()) {
                        return Err("srt.passphrase is 10 … 79 characters (or empty: none)".into());
                    }
                    SrtOp::Passphrase(p)
                }
                "enable" => SrtOp::Enable(truthy(v)),
                "source" => SrtOp::Source(text(v, "srt.source")?),
                _ => return Err(format!("srt.{k} is not a control")),
            }));
        }
    }
    if let Some(m) = d.get("sdi").and_then(|v| v.as_object()) {
        let n = module(m, "sdi", lists::SDI)?;
        for (k, v) in m.iter().filter(|(k, _)| *k != "n") {
            ops.push(Op::Sdi(n, match k.as_str() {
                "direction" => SdiOp::Direction(one_of(v, "sdi.direction", &["input", "output"])?),
                "format" => SdiOp::Format(one_of(v, "sdi.format", &lists::SDI_FORMATS)?),
                "enable" => SdiOp::Enable(truthy(v)),
                "source" => SdiOp::Source(text(v, "sdi.source")?),
                _ => return Err(format!("sdi.{k} is not a control")),
            }));
        }
    }
    if let Some(m) = d.get("intercom").and_then(|v| v.as_object()) {
        for (k, v) in m {
            ops.push(match k.as_str() {
                "talker" => Op::Talker(text(v, "intercom.talker")?),
                "talk" => Op::Talk(truthy(v)),
                "tally" => Op::Tally(truthy(v)),
                _ => return Err(format!("intercom.{k} is not a control")),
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
        return Err("the body names no control (st2110, srt, sdi, intercom, urls)".into());
    }
    Ok(ops)
}
