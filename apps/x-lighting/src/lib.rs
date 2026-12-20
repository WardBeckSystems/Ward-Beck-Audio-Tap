// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! LIGHTING: the studio rig by scene and cue (the MXL VIDEO set, XTM.WBSps.ca#206), sent as sACN (ANSI E1.31).
//!
//! Why: XTM#206: "The studio rig, by scene and cue". Two modules on the XTM's LIGHTING bucket drive this plugin:
//! - X780 LIGHT SCENES: the SCENE ring (the armed cue), CUE GO / BACK, the master fader.
//! - X781 LIGHT CHANNELS: KEY, FILL, BACK, SET faders for each floor.
//! - X782 sACN OUT: SACN on, universe, priority (the output of both).
//!
//! The patch (one universe for each floor):
//! - floor n (0, 1 …) is universe `universe + n`;
//! - channel k (KEY 0, FILL 1, BACK 2, SET 3) starts at `address + k × footprint`;
//! - footprint DIM: 1 slot (intensity); DIM+CCT: 2 slots (intensity, then colour temperature 3200 K = 0 … 5600 K = 255).
//!
//! OFF until someone turns it on; then 44 Hz with keep-alive (wbs-sacn).
//!
//! API:
//! - GET  /api/lighting  {enabled, universe, address, footprint, priority, dest, name, cid, running, sent, error,
//!   patch: [{floor, universe, channels: [{name, address}]}], floors, scenes, live, armed, armed_name, live_name,
//!   fade_s, master, fading}
//! - POST /api/lighting  settings {enabled?, universe?, address?, footprint?, priority?, dest?, name?, fade_s?,
//!   master?, floors?: [names]} | {floor, ch, level} | {floor, ch, cct} | {go: true} | {back: true} | {armed: i |
//!   name} | {goto: i | name} | {store: i, scene_name?, floor?}

mod desk;
mod plugin;

pub use desk::{Desk, Scene, CHANNELS};
pub use plugin::plug;

use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// The slots of one channel.
pub const FOOTPRINTS: [&str; 2] = ["DIM", "DIM+CCT"];

/// The output settings.
#[derive(Clone, Debug, PartialEq)]
pub struct Out {
    pub enabled: bool,
    pub universe: u16,
    pub address: usize,
    /// 1 (DIM) or 2 (DIM+CCT)
    pub footprint: usize,
    pub priority: u8,
    pub dest: String,
    pub name: String,
    pub cid: String,
}

impl Default for Out {
    fn default() -> Self {
        Out { enabled: false, universe: 101, address: 1, footprint: 2, priority: wbs_sacn::PRIORITY_DEFAULT, dest: String::new(), name: "WBS LIGHTING".into(), cid: String::new() }
    }
}

/// The plugin's state: the desk and the output.
struct State {
    desk: Desk,
    out: Out,
}

/// The seconds since the start of the plugin: the desk's clock.
fn now_s() -> f64 {
    static T0: OnceLock<Instant> = OnceLock::new();
    T0.get_or_init(Instant::now).elapsed().as_secs_f64()
}

fn state() -> MutexGuard<'static, State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(if cfg!(test) { State { desk: Desk::default(), out: Out::default() } } else { load() }))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

static SENT: AtomicU64 = AtomicU64::new(0);
/// The packets a second over the last second.
static RATE: AtomicU64 = AtomicU64::new(0);
/// What it does, in one line: the catalogue (/api/plugins), the start-up check and GET say it.
pub const DOES: &str = "LIGHTING: the studio rig by scene and cue (KEY, FILL, BACK, SET a floor), sent as ANSI E1.31 sACN (UDP 5568)";
static RUNNING: AtomicBool = AtomicBool::new(false);
static STARTED: AtomicBool = AtomicBool::new(false);
fn last_error() -> MutexGuard<'static, String> {
    static E: OnceLock<Mutex<String>> = OnceLock::new();
    E.get_or_init(Default::default).lock().unwrap_or_else(|e| e.into_inner())
}

/// Gives the patch rows.
fn patch_json(desk: &Desk, o: &Out) -> Value {
    json!(desk.floors.iter().enumerate().map(|(n, f)| json!({
        "floor": f.name, "universe": o.universe as usize + n,
        "channels": CHANNELS.iter().enumerate().map(|(k, c)| json!({"name": c, "address": o.address + k * o.footprint})).collect::<Vec<_>>(),
    })).collect::<Vec<_>>())
}

/// Gives GET /api/lighting.
pub fn get() -> Value {
    let mut s = state();
    let t = now_s();
    let o = s.out.clone();
    let mut v = s.desk.json(t);
    let patch = patch_json(&s.desk, &o);
    if let Some(m) = v.as_object_mut() {
        for (k, x) in [
            ("enabled", json!(o.enabled)), ("universe", json!(o.universe)), ("address", json!(o.address)),
            ("footprint", json!(FOOTPRINTS[o.footprint - 1])), ("priority", json!(o.priority)), ("dest", json!(o.dest)),
            ("name", json!(o.name)), ("cid", json!(o.cid)), ("running", json!(RUNNING.load(Ordering::Relaxed))),
            ("sent", json!(SENT.load(Ordering::Relaxed))), ("packets_per_s", json!(RATE.load(Ordering::Relaxed))), ("does", json!(DOES)), ("refused", json!(wbs_common::profile::refuse_transmit())), ("error", json!(*last_error())), ("patch", patch),
            ("footprints", json!(FOOTPRINTS)),
        ] {
            m.insert(k.into(), x);
        }
    }
    v
}

/// Finds a scene by index or name.
fn scene_of(desk: &Desk, v: &Value) -> Result<usize, String> {
    if let Some(i) = v.as_u64() {
        return ((i as usize) < desk.scenes.len()).then_some(i as usize).ok_or_else(|| format!("no scene {i}"));
    }
    let n = v.as_str().ok_or("a scene: its number or its name")?;
    desk.scenes.iter().position(|s| s.name.eq_ignore_ascii_case(n)).ok_or_else(|| format!("no scene {n}"))
}

/// Applies POST /api/lighting. A body is checked whole before anything changes; then it is saved.
pub fn post(d: &Map<String, Value>) -> Result<Value, String> {
    let t = now_s();
    {
        let mut s = state();
        let mut desk = s.desk.clone();
        let mut o = s.out.clone();
        let num = |k: &str, lo: f64, hi: f64| -> Result<Option<f64>, String> {
            match d.get(k) {
                None => Ok(None),
                Some(v) => v.as_f64().filter(|x| (lo..=hi).contains(x)).map(Some).ok_or_else(|| format!("{k}: a number {lo} … {hi}")),
            }
        };
        if let Some(v) = d.get("enabled") {
            o.enabled = v.as_bool().ok_or("enabled: true or false")?;
        }
        if let Some(x) = num("universe", 1.0, wbs_sacn::UNIVERSE_MAXIMUM as f64)? {
            o.universe = x as u16;
        }
        if let Some(x) = num("address", 1.0, 512.0)? {
            o.address = x as usize;
        }
        if let Some(v) = d.get("footprint") {
            let f = v.as_str().and_then(|f| FOOTPRINTS.iter().position(|x| x.eq_ignore_ascii_case(f))).ok_or("footprint: DIM or DIM+CCT")?;
            o.footprint = f + 1;
        }
        if let Some(x) = num("priority", 0.0, wbs_sacn::PRIORITY_MAXIMUM as f64)? {
            o.priority = x as u8;
        }
        if let Some(v) = d.get("dest") {
            let s = v.as_str().ok_or("dest: text")?;
            wbs_sacn::Destination::parse(s)?;
            o.dest = if s.trim().eq_ignore_ascii_case("multicast") { String::new() } else { s.trim().into() };
        }
        if let Some(v) = d.get("name") {
            o.name = v.as_str().ok_or("name: text")?.chars().take(63).collect();
        }
        if let Some(x) = num("fade_s", 0.0, 60.0)? {
            desk.fade_s = x;
        }
        if let Some(x) = num("master", 0.0, 1.0)? {
            desk.master = x;
        }
        if let Some(v) = d.get("floors") {
            let names: Vec<&str> = v.as_array().ok_or("floors: a list of names")?.iter().filter_map(|n| n.as_str()).collect();
            if names.is_empty() || names.len() > desk::MAX_FLOORS {
                return Err(format!("floors: 1 … {} names", desk::MAX_FLOORS));
            }
            let mut fresh = Desk::new(&names);
            for (i, f) in fresh.floors.iter_mut().enumerate() {
                if let Some(old) = desk.floors.get(i) {
                    f.ch = old.ch.clone();
                }
            }
            desk.floors = fresh.floors;
        }
        if d.contains_key("ch") {
            let f = d.get("floor").and_then(|v| v.as_u64()).ok_or("floor: its number, from 0")? as usize;
            let c = d.get("ch").and_then(|v| v.as_u64()).ok_or("ch: 0 KEY, 1 FILL, 2 BACK, 3 SET")? as usize;
            if let Some(x) = num("level", 0.0, 1.0)? {
                desk.set(f, c, x)?;
            }
            if let Some(x) = num("cct", 0.0, 1.0)? {
                let ch = desk.floors.get_mut(f).and_then(|fl| fl.ch.get_mut(c)).ok_or("no such floor or channel")?;
                ch.cct = x;
            }
        }
        if let Some(v) = d.get("armed") {
            desk.armed = scene_of(&desk, v)?;
        }
        if let Some(v) = d.get("goto") {
            let i = scene_of(&desk, v)?;
            desk.goto(i, t);
        }
        if d.get("go") == Some(&Value::Bool(true)) {
            desk.go(t);
        }
        if d.get("back") == Some(&Value::Bool(true)) {
            desk.back(t);
        }
        if let Some(v) = d.get("store") {
            let i = v.as_u64().ok_or("store: a scene number (past the end: a new scene)")? as usize;
            let f = d.get("floor").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
            let name = d.get("scene_name").and_then(|v| v.as_str());
            desk.store(f, i, name, t)?;
        }
        s.desk = desk;
        s.out = o;
        if !cfg!(test) {
            save(&mut s, t);
        }
    }
    Ok(get())
}

/// The path of lighting.json, beside the Tap log.
fn path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("lighting.json")
}

/// Loads the desk and the output; makes the CID the first time.
fn load() -> State {
    let v: Value = std::fs::read_to_string(path()).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or(Value::Null);
    let names: Vec<String> = v["floors"].as_array().into_iter().flatten().filter_map(|f| f["name"].as_str().map(String::from)).collect();
    let refs: Vec<&str> = names.iter().map(|s| s.as_str()).collect();
    let mut desk = if refs.is_empty() { Desk::default() } else { Desk::new(&refs) };
    for (f, fv) in desk.floors.iter_mut().zip(v["floors"].as_array().into_iter().flatten()) {
        for (c, cv) in f.ch.iter_mut().zip(fv["channels"].as_array().into_iter().flatten()) {
            c.level = cv["level"].as_f64().unwrap_or(c.level).clamp(0.0, 1.0);
            c.cct = cv["cct"].as_f64().unwrap_or(c.cct).clamp(0.0, 1.0);
        }
    }
    let scenes: Vec<Scene> = v["scenes"].as_array().into_iter().flatten().filter_map(|s| {
        let l: Vec<f64> = s["levels"].as_array()?.iter().filter_map(|x| x.as_f64()).collect();
        (l.len() == 4).then(|| Scene { name: s["name"].as_str().unwrap_or("SCENE").into(), levels: [l[0], l[1], l[2], l[3]] })
    }).collect();
    if !scenes.is_empty() {
        desk.scenes = scenes;
    }
    desk.armed = (v["armed"].as_u64().unwrap_or(1) as usize).min(desk.scenes.len() - 1);
    desk.live = v["live"].as_u64().map(|l| l as usize).filter(|l| *l < desk.scenes.len());
    desk.fade_s = v["fade_s"].as_f64().unwrap_or(3.0).clamp(0.0, 60.0);
    desk.master = v["master"].as_f64().unwrap_or(1.0).clamp(0.0, 1.0);
    let o = &v["out"];
    let mut out = Out {
        enabled: o["enabled"].as_bool().unwrap_or(false),
        universe: o["universe"].as_u64().filter(|u| wbs_sacn::valid_universe(*u as u16) && *u <= 63999).unwrap_or(101) as u16,
        address: o["address"].as_u64().unwrap_or(1).clamp(1, 512) as usize,
        footprint: o["footprint"].as_u64().unwrap_or(2).clamp(1, 2) as usize,
        priority: o["priority"].as_u64().unwrap_or(100).min(200) as u8,
        dest: o["dest"].as_str().filter(|d| wbs_sacn::Destination::parse(d).is_ok()).unwrap_or("").into(),
        name: o["name"].as_str().unwrap_or("WBS LIGHTING").into(),
        cid: o["cid"].as_str().filter(|c| wbs_sacn::Cid::parse(c).is_some()).unwrap_or("").into(),
    };
    let mut s = State { desk, out: Out::default() };
    if out.cid.is_empty() {
        out.cid = wbs_sacn::Cid::random().to_string();
        s.out = out;
        save(&mut s, 0.0);
    } else {
        s.out = out;
    }
    s
}

/// Saves the desk and the output (a write error is ignored).
fn save(s: &mut State, t: f64) {
    let mut v = s.desk.json(t);
    let o = &s.out;
    v["out"] = json!({"enabled": o.enabled, "universe": o.universe, "address": o.address, "footprint": o.footprint, "priority": o.priority, "dest": o.dest, "name": o.name, "cid": o.cid});
    let _ = std::fs::write(path(), v.to_string());
}

/// Gives the DMX of each floor's universe at time `t`.
pub fn frames(desk: &mut Desk, o: &Out, t: f64) -> Vec<(u16, [u8; 512])> {
    let outs = desk.outputs(t);
    outs.iter()
        .enumerate()
        .filter_map(|(n, lv)| {
            let u = o.universe as usize + n;
            if u > wbs_sacn::UNIVERSE_MAXIMUM as usize {
                return None;
            }
            let mut dmx = [0u8; 512];
            for (k, l) in lv.iter().enumerate() {
                let at = o.address - 1 + k * o.footprint;
                if at + o.footprint > 512 {
                    break;
                }
                dmx[at] = desk::dmx(*l);
                if o.footprint == 2 {
                    dmx[at + 1] = desk::dmx(desk.floors[n].ch[k].cct);
                }
            }
            Some((u as u16, dmx))
        })
        .collect()
}

/// Starts the send thread (idle while SACN is off). A second call does nothing.
pub fn start() {
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    wbs_plugin::spawn_named("lighting-sacn", || {
        let mut tx: Option<wbs_sacn::Sender> = None;
        let mut prev: Vec<u16> = Vec::new();
        let (mut rate_at, mut rate_from) = (Instant::now(), 0u64);
        loop {
            let t = now_s();
            let (o, fr) = {
                let mut s = state();
                let o = s.out.clone();
                let fr = if o.enabled { frames(&mut s.desk, &o, t) } else { Vec::new() };
                (o, fr)
            };
            let refused = wbs_common::profile::refuse_transmit();
            match (&refused, o.enabled) {
                (Some(r), true) => *last_error() = format!("refused: {r}"),
                (_, false) => last_error().clear(),
                _ => {}
            }
            if !o.enabled || refused.is_some() {
                if let Some(mut x) = tx.take() {
                    x.terminate_all();
                    wbs_log::info("lighting", "SACN off: the streams are terminated");
                }
                RUNNING.store(false, Ordering::Relaxed);
                RATE.store(0, Ordering::Relaxed);
                prev.clear();
                std::thread::sleep(Duration::from_millis(250));
                continue;
            }
            let dest = wbs_sacn::Destination::parse(&o.dest).unwrap_or(wbs_sacn::Destination::Multicast);
            if tx.is_none() {
                let cid = wbs_sacn::Cid::parse(&o.cid).unwrap_or_else(wbs_sacn::Cid::random);
                match wbs_sacn::Sender::new(cid, &o.name, dest) {
                    Ok(x) => tx = Some(x),
                    Err(e) => {
                        *last_error() = format!("socket: {e}");
                        std::thread::sleep(Duration::from_secs(1));
                        continue;
                    }
                }
            }
            let x = tx.as_mut().expect("made");
            x.set_destination(dest);
            x.set_priority(o.priority);
            x.set_name(&o.name);
            let unis: Vec<u16> = fr.iter().map(|(u, _)| *u).collect();
            for u in prev.iter().filter(|u| !unis.contains(u)) {
                let _ = x.terminate(*u);
            }
            prev = unis;
            let now = Instant::now();
            let mut err = String::new();
            for (u, d) in &fr {
                if let Err(e) = x.offer(*u, d, now) {
                    err = format!("universe {u}: {e}");
                }
            }
            SENT.store(x.sent, Ordering::Relaxed);
            if now.duration_since(rate_at) >= Duration::from_secs(1) {
                let secs = now.duration_since(rate_at).as_secs_f64();
                RATE.store((x.sent.saturating_sub(rate_from) as f64 / secs).round() as u64, Ordering::Relaxed);
                (rate_at, rate_from) = (now, x.sent);
            }
            RUNNING.store(true, Ordering::Relaxed);
            *last_error() = err;
            std::thread::sleep(wbs_sacn::MINIMUM_INTERVAL);
        }
    });
}

/// Gives the plugin's devices: the desk (its floors' universes).
pub fn devices() -> Vec<wbs_plugin::Device> {
    let s = state();
    vec![wbs_plugin::Device {
        id: "lighting".into(),
        label: "LIGHTING · sACN".into(),
        kind: "sacn-source".into(),
        on: s.out.enabled && RUNNING.load(Ordering::Relaxed),
        endpoints: vec!["/api/lighting".into()],
        extra: json!({"does": DOES, "enabled": s.out.enabled, "packets_per_s": RATE.load(Ordering::Relaxed), "universes": (0..s.desk.floors.len()).map(|n| s.out.universe as usize + n).collect::<Vec<_>>(), "floors": s.desk.floors.iter().map(|f| f.name.clone()).collect::<Vec<_>>()}),
        ..Default::default()
    }]
}

/// Gives the start-up check line: what it does and its state.
pub fn check_line() -> String {
    let s = state();
    if s.out.enabled {
        format!("\u{2714} {DOES}: ON, universes {} \u{2026} {}.", s.out.universe, s.out.universe as usize + s.desk.floors.len().max(1) - 1)
    } else {
        format!("\u{2714} {DOES}: OFF (LIGHTING bucket \u{25b8} X782 sACN OUT).")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// OFF by default; a bad field changes nothing; GO arms the next; a fader moves; the patch has a universe a floor.
    #[test]
    fn get_post_and_patch() {
        let v = get();
        assert_eq!(v["enabled"], false);
        assert_eq!(v["patch"][1]["universe"], 102);
        assert_eq!(v["patch"][0]["channels"][3]["address"], 7);
        assert!(post(json!({"master": 0.5, "priority": 999}).as_object().unwrap()).is_err());
        assert_eq!(get()["master"], 1.0);
        let r = post(json!({"armed": "WIDE"}).as_object().unwrap()).unwrap();
        assert_eq!(r["armed_name"], "WIDE");
        let r = post(json!({"go": true}).as_object().unwrap()).unwrap();
        assert_eq!((r["live_name"].as_str(), r["armed_name"].as_str()), (Some("WIDE"), Some("DRAMATIC")));
        let r = post(json!({"floor": 1, "ch": 2, "level": 0.25}).as_object().unwrap()).unwrap();
        assert_eq!(r["floors"][1]["channels"][2]["level"], 0.25);
    }

    /// The DMX of a floor: intensity then colour temperature at each channel's address; a floor a universe.
    #[test]
    fn frames_of_the_floors() {
        let mut d = Desk::default();
        let o = Out { universe: 7, address: 10, ..Out::default() };
        let f = frames(&mut d, &o, 0.0);
        assert_eq!(f.iter().map(|(u, _)| *u).collect::<Vec<_>>(), [7, 8]);
        assert_eq!(&f[0].1[9..17], &[217, 128, 115, 128, 179, 128, 153, 128]);
        let f = frames(&mut d, &Out { footprint: 1, ..o }, 0.0);
        assert_eq!(&f[0].1[9..13], &[217, 115, 179, 153]);
    }

    /// The whole path on the wire: the floors' universes arrive at a receiver on 127.0.0.1 (never the multicast group).
    #[test]
    fn frames_arrive_over_sacn() {
        let rx = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        rx.set_read_timeout(Some(Duration::from_millis(500))).unwrap();
        let port = rx.local_addr().unwrap().port();
        let mut tx = wbs_sacn::Sender::new(wbs_sacn::Cid::random(), "WBS LIGHTING", wbs_sacn::Destination::Unicast("127.0.0.1".parse().unwrap())).unwrap().with_port(port);
        let mut d = Desk::default();
        for (u, dmx) in frames(&mut d, &Out::default(), 0.0) {
            tx.offer(u, &dmx, Instant::now()).unwrap();
        }
        let mut b = [0u8; 700];
        let n = rx.recv(&mut b).unwrap();
        let p = wbs_sacn::parse(&b[..n]).unwrap();
        assert_eq!((p.universe, p.slots[0], p.source_name.as_str()), (101, 217, "WBS LIGHTING"));
    }
}
