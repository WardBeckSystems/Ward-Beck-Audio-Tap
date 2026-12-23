// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The HTTP API of the PTZ engine: the replies of GET and the bodies of POST, read into engine calls.
//!
//! Why a separate file: reading bodies is one job, apart from the engine. The tests call these with an engine of
//! their own, the plugin with the Tap's.
//!
//! ```text
//! GET  /api/ptz[?watch=1]             the bucket: selected, FLY, PATH, every camera's state (watch=1: a face shows,
//!                                     keep the read-back going)
//! GET  /api/ptz/cameras               the camera list for the POOL MANAGER: id, name, protocol, address, flow_id
//! GET  /api/ptz/nmos                  the NMOS IS-04 video senders, each with the camera that drives it (nmos.rs)
//! POST /api/ptz                       {select} {fly_s} {path: bool} {add: {name, protocol, address, …}} {remove: n}
//!                                     {camera: n, name | address | protocol | flow_id | freed_id | place | pelco_addr}
//!                                     {tally: {camera, pgm, pvw}} {scan: "a.b.c.0/24", port?} {freed: "0.0.0.0:40000"}
//!                                     {add_sender: id, address?, protocol?} (an IS-04 sender as a camera; plugin.rs)
//! POST /api/ptz/<n>/move              speeds −1 … 1: {pan_speed, tilt_speed, zoom_speed, focus_speed, ped, dolly};
//!                                     {stop: true}; positions: {pan, tilt} (degrees), {zoom}, {focus} (%), {iris}
//!                                     (f-number); {autoiris} {autofocus} {rate}
//! POST /api/ptz/<n>/preset/<k>        {} recall, {store: true}, {clear: true} (k 1 … 6)
//! POST /api/ptz/<n>/preset            {recall: k} {store: k} {clear: k} (the IS-12 form)
//! POST /api/ptz/<n>/look_at           {x, y, z}: aim at a placement position over the FLY time
//! ```

use crate::profile::Profile;
use crate::driver::Cmd;
use crate::engine::{self, conf_of, Camera, Engine, Proto, PRESETS};
use crate::visca;
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::net::UdpSocket;
use std::time::{Duration, Instant};

/// Rounds to one decimal. Why: the face shows tenths; IS-12 must not see a new value for float noise.
fn r1(v: Option<f64>) -> Value {
    v.map_or(Value::Null, |v| json!((v * 10.0).round() / 10.0))
}

/// One camera's state, as GET /api/ptz gives it.
fn camera_json(c: &Camera) -> Value {
    let (cf, l) = (c.conf(), c.live());
    json!({
        "n": cf.number, "id": format!("cam-{}", cf.number), "name": cf.name, "protocol": cf.proto.name(), "model": cf.profile.name, "tsl_address": cf.tsl_address, "address": cf.address,
        "flow_id": cf.flow_id, "freed_id": cf.freed_id,
        "place": {"x": cf.place.across, "y": cf.place.along, "z": cf.place.height, "heading": cf.place.heading},
        "online": l.online, "error": l.error,
        "pan": r1(l.readback.pan), "tilt": r1(l.readback.tilt), "zoom": r1(l.readback.zoom), "focus": r1(l.readback.focus), "iris": r1(l.readback.iris),
        "autofocus": l.readback.autofocus, "autoiris": l.readback.autoiris,
        // null: not known yet; false: the head refused the PED / DOLLY inquiry (the module says so, #192)
        "axes": l.readback.axes, "ped_mm": r1(l.readback.ped_mm), "dolly_mm": r1(l.readback.dolly_mm),
        "ped": (l.want.ped * 100.0).round() / 100.0, "dolly": (l.want.dolly * 100.0).round() / 100.0,
        "rate": (l.rate * 100.0).round() / 100.0, "pgm": l.programme, "pvw": l.preview,
        "presets": l.presets.iter().map(|p| p.is_some()).collect::<Vec<_>>(),
        "going_to": l.going_to.map(|k| k + 1), "flying": l.flying,
        "moving": !l.moving.is_still(),
    })
}

/// GET /api/ptz. `cameras` is keyed by number, so that an IS-12 parameter reads "/cameras/3/pan".
pub fn status(e: &Engine) -> Value {
    let mut cams = Map::new();
    for c in e.cameras() {
        let n = c.conf().number;
        cams.insert(n.to_string(), camera_json(&c));
    }
    let path = e.path_state().map(|(n, at)| json!({"camera": n, "at": at.map(|k| k + 1)}));
    json!({
        "selected": e.selected(), "fly_s": (e.fly_seconds() * 10.0).round() / 10.0, "path": path,
        "path_on": path.is_some(), "freed_port": e.freed_port(), "tsl_port": e.tsl_port(),
        "event": e.events().first().map(|(_, m)| m.clone()),
        "cameras": cams,
        // the camera models a VISCA (Video System Control Architecture) head can be given (profile.rs)
        "models": crate::profile::ALL.map(|profile| profile.name),
    })
}

/// GET /api/ptz/cameras: the list the console's POOL MANAGER puts in its "C" group.
pub fn cameras(e: &Engine) -> Value {
    let list: Vec<Value> = e
        .cameras()
        .iter()
        .map(|c| {
            let (cf, l) = (c.conf(), c.live());
            json!({"id": format!("cam-{}", cf.number), "n": cf.number, "name": cf.name, "protocol": cf.proto.name(),
                   "address": cf.address, "flow_id": cf.flow_id, "online": l.online, "pgm": l.programme, "pvw": l.preview})
        })
        .collect();
    json!({"cameras": list})
}

/// Reads a number from the body. Why: a key sent as "12" is as good as 12 (the IS-12 forms send text sometimes).
fn num(d: &Map<String, Value>, k: &str) -> Option<f64> {
    d.get(k).and_then(|v| v.as_f64().or_else(|| v.as_str().and_then(|s| s.trim().parse().ok()))).filter(|v| v.is_finite())
}

/// Reads a switch from the body (true, 1, "on").
fn flag(d: &Map<String, Value>, k: &str) -> Option<bool> {
    d.get(k).map(truthy)
}

/// Truthiness as the other Tap modules read it. Why: `{"stop": 1}` and `{"stop": true}` both stop.
fn truthy(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|f| f != 0.0),
        Value::String(s) => !s.is_empty() && s != "0" && !s.eq_ignore_ascii_case("false") && !s.eq_ignore_ascii_case("off"),
        Value::Null => false,
        Value::Array(a) => !a.is_empty(),
        Value::Object(o) => !o.is_empty(),
    }
}

/// Reads a camera model's name. Why: an unknown one must be refused, not silently taken as `standard`.
fn model_of(name: &str) -> Result<&'static Profile, String> {
    Profile::parse(name).ok_or(format!("model is one of {}, not {name}", crate::profile::ALL.map(|profile| profile.name).join(", ")))
}

/// POST /api/ptz.
pub fn post_bucket(e: &Engine, d: &Map<String, Value>) -> Result<Value, String> {
    if let Some(n) = num(d, "select") {
        e.select(n as u32)?;
    }
    if let Some(s) = num(d, "fly_s") {
        e.set_fly(s);
    }
    if let Some(on) = flag(d, "path") {
        if on {
            let n = num(d, "camera").map(|n| n as u32).unwrap_or_else(|| e.selected());
            e.path_start(n)?;
        } else {
            e.path_stop();
        }
    }
    let mut extra = Map::new();
    if let Some(a) = d.get("add") {
        let c = conf_of(a).ok_or("add needs an address")?;
        if a["protocol"].as_str().is_some_and(|p| Proto::parse(p).is_none()) {
            return Err(format!("protocol is visca or pelco-d, not {}", a["protocol"]));
        }
        if let Some(model) = a["model"].as_str() {
            model_of(model)?;
        }
        let n = e.add(c, [None; PRESETS], 1.0);
        e.save();
        e.event(format!("CAM {n} ADDED"));
        extra.insert("added".into(), json!(n));
    }
    if let Some(n) = num(d, "remove") {
        if !e.remove(n as u32) {
            return Err(format!("no camera {n}"));
        }
    }
    if let (Some(n), None, None) = (num(d, "camera"), d.get("tally"), d.get("path")) {
        let n = n as u32;
        let proto = match d.get("protocol").and_then(|v| v.as_str()) {
            Some(p) => Some(Proto::parse(p).ok_or(format!("protocol is visca or pelco-d, not {p}"))?),
            None => None,
        };
        let profile = d.get("model").and_then(|v| v.as_str()).map(model_of).transpose()?;
        e.configure(n, |c| {
            if let Some(profile) = profile {
                c.profile = profile;
            }
            if let Some(s) = d.get("name").and_then(|v| v.as_str()) {
                c.name = s.trim().to_uppercase();
            }
            if let Some(s) = d.get("address").and_then(|v| v.as_str()).filter(|s| !s.trim().is_empty()) {
                c.address = s.trim().to_string();
            }
            if let Some(p) = proto {
                c.proto = p;
            }
            if let Some(a) = num(d, "pelco_addr") {
                c.pelco_address = a.clamp(1.0, 255.0) as u8;
            }
            if let Some(v) = d.get("flow_id") {
                c.flow_id = v.as_str().filter(|s| !s.is_empty()).map(String::from);
            }
            if let Some(v) = d.get("freed_id") {
                c.freed_id = v.as_u64().map(|v| v.min(255) as u8);
            }
            if let Some(address) = d.get("tsl_address") {
                c.tsl_address = address.as_u64().map(|address| address.min(65534) as u16);
            }
            if let Some(p) = d.get("place").filter(|p| p.is_object()) {
                c.place.across = p["x"].as_f64().unwrap_or(c.place.across);
                c.place.along = p["y"].as_f64().unwrap_or(c.place.along);
                c.place.height = p["z"].as_f64().unwrap_or(c.place.height);
                c.place.heading = p["heading"].as_f64().unwrap_or(c.place.heading);
            }
        })?;
    }
    if let Some(t) = d.get("tally").and_then(|t| t.as_object()) {
        let n = num(t, "camera").ok_or("tally needs a camera")? as u32;
        e.tally(n, flag(t, "pgm").unwrap_or(false), flag(t, "pvw").unwrap_or(false))?;
    }
    if let Some(s) = d.get("scan").and_then(|v| v.as_str()) {
        let port = num(d, "port").map(|p| p as u16).unwrap_or(visca::PORT);
        let found = scan(s, port, Duration::from_millis(800))?;
        let known: HashSet<String> = e.cameras().iter().map(|c| c.conf().address).collect();
        let mut added = Vec::new();
        for a in &found {
            if !known.contains(a) {
                let c = conf_of(&json!({"address": a, "protocol": "visca"})).ok_or("bad address")?;
                added.push(e.add(c, [None; PRESETS], 1.0));
            }
        }
        if !added.is_empty() {
            e.save();
        }
        e.event(format!("SCAN {s}: {} FOUND, {} NEW", found.len(), added.len()));
        extra.insert("found".into(), json!(found));
        extra.insert("added".into(), json!(added));
    }
    if let Some(b) = d.get("freed").and_then(|v| v.as_str()) {
        extra.insert("freed_port".into(), json!(e.start_freed(b)?));
    }
    if let Some(bind) = d.get("tsl").and_then(|v| v.as_str()) {
        extra.insert("tsl_port".into(), json!(e.start_tsl(bind)?));
        e.save();
    }
    let mut v = status(e);
    if let Value::Object(o) = &mut v {
        o.extend(extra);
    }
    Ok(v)
}

/// POST /api/ptz/<n>/move.
pub fn post_move(e: &Engine, n: u32, d: &Map<String, Value>) -> Result<Value, String> {
    if flag(d, "stop") == Some(true) {
        e.stop(n)?;
        return Ok(json!({"ok": true, "camera": n, "stopped": true}));
    }
    let speeds = ["pan_speed", "tilt_speed", "zoom_speed", "focus_speed", "ped", "dolly"].map(|k| num(d, k));
    if speeds.iter().any(Option::is_some) {
        e.drive(n, speeds)?;
    }
    if let Some(r) = num(d, "rate") {
        e.set_rate(n, r)?;
    }
    let cam = e.camera(n).ok_or(format!("no camera {n}"))?;
    let (pan, tilt) = (num(d, "pan"), num(d, "tilt"));
    if pan.is_some() || tilt.is_some() {
        // one axis alone keeps the other where it is
        let rb = cam.live().readback;
        let pan = pan.or(rb.pan).unwrap_or(0.0).clamp(-engine::PAN_RANGE, engine::PAN_RANGE);
        let tilt = tilt.or(rb.tilt).unwrap_or(0.0).clamp(-engine::TILT_RANGE, engine::TILT_RANGE);
        e.command(n, Cmd::Absolute { pan, tilt, zoom: None, speed: 1.0 })?;
    }
    if let Some(z) = num(d, "zoom") {
        e.command(n, Cmd::Zoom(z.clamp(0.0, 100.0)))?;
    }
    if let Some(f) = num(d, "focus") {
        e.command(n, Cmd::Focus(f.clamp(0.0, 100.0)))?;
    }
    if let Some(f) = num(d, "iris") {
        e.command(n, Cmd::Iris(f.clamp(visca::F_OPEN, visca::F_SHUT)))?;
    }
    if let Some(on) = flag(d, "autoiris") {
        e.command(n, Cmd::AutoIris(on))?;
    }
    if let Some(on) = flag(d, "autofocus") {
        e.command(n, Cmd::AutoFocus(on))?;
    }
    Ok(json!({"ok": true, "camera": n}))
}

/// POST /api/ptz/<n>/preset/<k> (k from the path) or /api/ptz/<n>/preset ({recall | store | clear: k}).
pub fn post_preset(e: &Engine, n: u32, k: Option<usize>, d: &Map<String, Value>) -> Result<Value, String> {
    let k1 = |key: &str| num(d, key).map(|v| v as usize);
    let (k, what) = match k {
        Some(k) if flag(d, "store") == Some(true) => (k, "store"),
        Some(k) if flag(d, "clear") == Some(true) => (k, "clear"),
        Some(k) => (k, "recall"),
        None => match (k1("recall"), k1("store"), k1("clear")) {
            (Some(k), _, _) => (k, "recall"),
            (_, Some(k), _) => (k, "store"),
            (_, _, Some(k)) => (k, "clear"),
            _ => return Err("recall, store or clear a preset 1-6".into()),
        },
    };
    if !(1..=PRESETS).contains(&k) {
        return Err(format!("preset {k} is not 1-{PRESETS}"));
    }
    match what {
        "store" => e.store(n, k - 1)?,
        "clear" => e.clear(n, k - 1)?,
        _ => e.recall(n, k - 1)?,
    }
    Ok(json!({"ok": true, "camera": n, "preset": k, "did": what}))
}

/// POST /api/ptz/<n>/look_at.
pub fn post_look_at(e: &Engine, n: u32, d: &Map<String, Value>) -> Result<Value, String> {
    let (x, y) = (num(d, "x").ok_or("look_at needs x")?, num(d, "y").ok_or("look_at needs y")?);
    let (pan, tilt) = e.look_at(n, x, y, num(d, "z").unwrap_or(0.0))?;
    Ok(json!({"ok": true, "camera": n, "pan": (pan * 10.0).round() / 10.0, "tilt": (tilt * 10.0).round() / 10.0}))
}

/// Sends a POST to the right handler by its path. None: not a PTZ path. Why: plugin.rs and the tests share it.
pub fn post(e: &Engine, path: &str, d: &Map<String, Value>) -> Option<Result<Value, String>> {
    if path == "/api/ptz" {
        return Some(post_bucket(e, d));
    }
    let rest = path.strip_prefix("/api/ptz/")?;
    let mut it = rest.split('/');
    let n: u32 = match it.next()?.parse() {
        Ok(n) => n,
        Err(_) => return Some(Err(format!("no such route {path}"))),
    };
    Some(match (it.next(), it.next(), it.next()) {
        (Some("move"), None, _) => post_move(e, n, d),
        (Some("preset"), None, _) => post_preset(e, n, None, d),
        (Some("preset"), Some(k), None) => k.parse().map_err(|_| format!("preset {k} is not a number")).and_then(|k| post_preset(e, n, Some(k), d)),
        (Some("look_at"), None, _) => post_look_at(e, n, d),
        _ => Err(format!("no such route {path}")),
    })
}

/// Finds VISCA over IP heads on a /24: sends CAM_VersionInq to .1 … .254 on `port` and keeps who answers within
/// `wait`. Gives "a.b.c.d" (or "a.b.c.d:port" off 52381). Why: discovery (#188); POST only, never on a GET.
pub fn scan(net: &str, port: u16, wait: Duration) -> Result<Vec<String>, String> {
    let base = net.split('/').next().unwrap_or("");
    let octets: Vec<u8> = base.split('.').filter_map(|o| o.parse().ok()).collect();
    if octets.len() < 3 || net.split('/').nth(1).is_some_and(|m| m != "24") {
        return Err(format!("scan takes a /24 such as 192.168.1.0/24, not {net}"));
    }
    let sock = UdpSocket::bind("0.0.0.0:0").map_err(|e| e.to_string())?;
    let msg = visca::wrap(visca::PT_INQUIRY, 0x5CA4, &visca::INQ_VERSION);
    for h in 1..=254u8 {
        let _ = sock.send_to(&msg, (std::net::Ipv4Addr::new(octets[0], octets[1], octets[2], h), port));
    }
    let end = Instant::now() + wait;
    let mut found = Vec::new();
    let mut buf = [0u8; 256];
    while let Some(left) = end.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()) {
        let _ = sock.set_read_timeout(Some(left));
        let Ok((n, from)) = sock.recv_from(&mut buf) else { break };
        let ok = visca::unwrap(&buf[..n]).is_some_and(|(pt, _, m)| pt == visca::PT_REPLY && matches!(visca::reply(m), Some(visca::Reply::Answer(_))));
        let a = if port == visca::PORT { from.ip().to_string() } else { format!("{}:{}", from.ip(), from.port()) };
        if ok && !found.contains(&a) {
            found.push(a);
        }
    }
    found.sort();
    Ok(found)
}
