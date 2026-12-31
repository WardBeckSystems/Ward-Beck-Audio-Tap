// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The HTTP (HyperText Transfer Protocol) API (Application Programming Interface) of the PTZ (Pan-Tilt-Zoom) engine: the replies of GET and the bodies of POST, read into engine calls.
//!
//! Why a separate file: reading bodies is one job, apart from the engine. The tests call these with an engine of
//! their own, the plugin with the Tap's.
//!
//! ```text
//! GET  /api/ptz[?watch=1]             the bucket: selected, FLY, PATH, every camera's state (watch=1: a face shows,
//!                                     keep the read-back going)
//! GET  /api/ptz/cameras               the camera list for the POOL MANAGER: id, name, protocol, address, flow_id
//! GET  /api/ptz/nmos                  the NMOS (Networked Media Open Specifications) IS-04 video senders, each with the camera that drives it (nmos.rs)
//! POST /api/ptz                       {select} {fly_s} `{path: bool}` {add: {name, protocol, address, …}} {remove: n}
//!                                     {camera: n, name | address | protocol | flow_id | freed_id | place | pelco_addr}
//!                                     `{tally: {camera, pgm, pvw}}` {scan: "a.b.c.0/24", port?} {freed: "0.0.0.0:40000"}
//!                                     `{dmx: {enabled, universe, address, destination}}` (dmx.rs)
//!                                     {add_sender: id, address?, protocol?} (an IS-04 sender as a camera; plugin.rs)
//! POST /api/ptz/<n>/move              speeds −1 … 1: `{pan_speed, tilt_speed, zoom_speed, focus_speed, ped, dolly}`;
//!                                     {stop: true}; positions: {pan, tilt} (degrees), {zoom}, {focus} (%), {iris}
//!                                     (f-number); {autoiris} {autofocus} {rate}
//! POST /api/ptz/<n>/preset/<k>        {} recall, {store: true}, {clear: true} (k 1 … 6)
//! POST /api/ptz/<n>/preset            {recall: k} {store: k} {clear: k} (the IS-12 form)
//! POST /api/ptz/<n>/look_at           {x, y, z}: aim at a placement position over the FLY time
//! ```

use crate::profile::Profile;
use crate::driver::Command;
use crate::engine::{self, configuration_of, Camera, Engine, Protocol, PRESETS};
use crate::MOST_CAMERAS;
use crate::visca;
use serde_json::{json, Map, Value};
use std::collections::HashSet;
use std::net::UdpSocket;
use std::time::{Duration, Instant};

/// Rounds to one decimal. Why: the face shows tenths; IS-12 must not see a new value for float noise.
fn rounded_to_tenth(value: Option<f64>) -> Value {
    value.map_or(Value::Null, |value| json!((value * 10.0).round() / 10.0))
}

/// One camera's state, as GET /api/ptz gives it.
fn camera_json(camera: &Camera) -> Value {
    let (configuration, live) = (camera.configuration(), camera.live());
    json!({
        "n": configuration.number, "id": format!("cam-{}", configuration.number), "name": configuration.name, "protocol": configuration.protocol.name(), "model": configuration.profile.name, "tsl_address": configuration.tsl_address, "address": configuration.address,
        "flow_id": configuration.flow_id, "freed_id": configuration.freed_id,
        "place": {"x": configuration.place.across, "y": configuration.place.along, "z": configuration.place.height, "heading": configuration.place.heading},
        "online": live.online, "error": live.error,
        "pan": rounded_to_tenth(live.readback.pan), "tilt": rounded_to_tenth(live.readback.tilt), "zoom": rounded_to_tenth(live.readback.zoom), "focus": rounded_to_tenth(live.readback.focus), "iris": rounded_to_tenth(live.readback.iris),
        "autofocus": live.readback.autofocus, "autoiris": live.readback.autoiris,
        // null: not known yet; false: the head refused the `PED` / `DOLLY` inquiry (the module says so, #192)
        "axes": live.readback.axes, "ped_mm": rounded_to_tenth(live.readback.pedestal_millimetres), "dolly_mm": rounded_to_tenth(live.readback.dolly_millimetres),
        "ped": (live.want.pedestal * 100.0).round() / 100.0, "dolly": (live.want.dolly * 100.0).round() / 100.0,
        "rate": (live.rate * 100.0).round() / 100.0, "pgm": live.programme, "pvw": live.preview,
        "presets": live.presets.iter().map(|preset| preset.is_some()).collect::<Vec<_>>(),
        "going_to": live.going_to.map(|preset| preset + 1), "flying": live.flying,
        "moving": !live.moving.is_still(),
    })
}

/// GET /api/ptz. `cameras` is keyed by number, so that an IS-12 parameter reads "/cameras/3/pan".
pub fn status(engine: &Engine) -> Value {
    let mut cameras = Map::new();
    for camera in engine.cameras() {
        let number = camera.configuration().number;
        cameras.insert(number.to_string(), camera_json(&camera));
    }
    let path = engine.path_state().map(|(number, at)| json!({"camera": number, "at": at.map(|preset| preset + 1)}));
    json!({
        "selected": engine.selected(), "fly_s": (engine.fly_seconds() * 10.0).round() / 10.0, "path": path,
        "path_on": path.is_some(), "freed_port": engine.freed_port(), "tsl_port": engine.tsl_port(),
        "dmx": engine.dmx().json(), "dmx_on": engine.dmx().enabled,
        "event": engine.events().first().map(|(_, message)| message.clone()),
        "cameras": cameras,
        // the camera models a VISCA (Video System Control Architecture) head can be given (profile.rs)
        "models": crate::profile::ALL.map(|profile| profile.name),
    })
}

/// GET /api/ptz/cameras: the list the console's POOL MANAGER puts in its "C" group.
pub fn cameras(engine: &Engine) -> Value {
    let list: Vec<Value> = engine
        .cameras()
        .iter()
        .map(|camera| {
            let (configuration, live) = (camera.configuration(), camera.live());
            json!({"id": format!("cam-{}", configuration.number), "n": configuration.number, "name": configuration.name, "protocol": configuration.protocol.name(),
                   "address": configuration.address, "flow_id": configuration.flow_id, "online": live.online, "pgm": live.programme, "pvw": live.preview})
        })
        .collect();
    json!({"cameras": list})
}

/// Reads a number from the body. Why: a key sent as "12" is as good as 12 (the IS-12 forms send text sometimes).
fn number_field(body: &Map<String, Value>, key: &str) -> Option<f64> {
    body.get(key).and_then(|value| value.as_f64().or_else(|| value.as_str().and_then(|text| text.trim().parse().ok()))).filter(|value| value.is_finite())
}

/// Reads a switch from the body (true, 1, "on").
fn flag(body: &Map<String, Value>, key: &str) -> Option<bool> {
    body.get(key).map(truthy)
}

/// Truthiness as the other Tap modules read it. Why: `{"stop": 1}` and `{"stop": true}` both stop.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Bool(switch) => *switch,
        Value::Number(number) => number.as_f64().is_some_and(|amount| amount != 0.0),
        Value::String(text) => !text.is_empty() && text != "0" && !text.eq_ignore_ascii_case("false") && !text.eq_ignore_ascii_case("off"),
        Value::Null => false,
        Value::Array(list) => !list.is_empty(),
        Value::Object(map) => !map.is_empty(),
    }
}

/// Reads a camera model's name. Why: an unknown one must be refused, not silently taken as `standard`.
fn model_of(name: &str) -> Result<&'static Profile, String> {
    Profile::parse(name).ok_or(format!("model is one of {}, not {name}", crate::profile::ALL.map(|profile| profile.name).join(", ")))
}

/// POST /api/ptz.
pub fn post_bucket(engine: &Engine, body: &Map<String, Value>) -> Result<Value, String> {
    if let Some(number) = number_field(body, "select") {
        engine.select(number as u32)?;
    }
    if let Some(seconds) = number_field(body, "fly_s") {
        engine.set_fly(seconds);
    }
    if let Some(on) = flag(body, "path") {
        if on {
            let number = number_field(body, "camera").map(|number| number as u32).unwrap_or_else(|| engine.selected());
            engine.path_start(number)?;
        } else {
            engine.path_stop();
        }
    }
    if let Some(asked) = body.get("dmx") {
        engine.set_dmx(asked)?;
    }
    let mut extra = Map::new();
    if let Some(added_body) = body.get("add") {
        let camera = configuration_of(added_body).ok_or("add needs an address")?;
        if added_body["protocol"].as_str().is_some_and(|protocol_name| Protocol::parse(protocol_name).is_none()) {
            return Err(format!("protocol is visca or pelco-d, not {}", added_body["protocol"]));
        }
        if let Some(model) = added_body["model"].as_str() {
            model_of(model)?;
        }
        if engine.cameras().len() >= MOST_CAMERAS || added_body["n"].as_u64().is_some_and(|number| number > MOST_CAMERAS as u64) {
            return Err(format!("there are {MOST_CAMERAS} cameras at the most"));
        }
        let number = engine.add(camera, [None; PRESETS], 1.0);
        engine.save();
        engine.event(format!("CAM {number} ADDED"));
        extra.insert("added".into(), json!(number));
    }
    if let Some(number) = number_field(body, "remove") {
        if !engine.remove(number as u32) {
            return Err(format!("no camera {number}"));
        }
    }
    if let (Some(number), None, None) = (number_field(body, "camera"), body.get("tally"), body.get("path")) {
        let number = number as u32;
        let protocol = match body.get("protocol").and_then(|value| value.as_str()) {
            Some(protocol_name) => Some(Protocol::parse(protocol_name).ok_or(format!("protocol is visca or pelco-d, not {protocol_name}"))?),
            None => None,
        };
        let profile = body.get("model").and_then(|value| value.as_str()).map(model_of).transpose()?;
        engine.configure(number, |camera| {
            if let Some(profile) = profile {
                camera.profile = profile;
            }
            if let Some(text) = body.get("name").and_then(|value| value.as_str()) {
                camera.name = text.trim().to_uppercase();
            }
            if let Some(text) = body.get("address").and_then(|value| value.as_str()).filter(|text| !text.trim().is_empty()) {
                camera.address = text.trim().to_string();
            }
            if let Some(protocol) = protocol {
                camera.protocol = protocol;
            }
            if let Some(pelco_address) = number_field(body, "pelco_addr") {
                camera.pelco_address = pelco_address.clamp(1.0, 255.0) as u8;
            }
            if let Some(value) = body.get("flow_id") {
                camera.flow_id = value.as_str().filter(|text| !text.is_empty()).map(String::from);
            }
            if let Some(value) = body.get("freed_id") {
                camera.freed_id = value.as_u64().map(|value| value.min(255) as u8);
            }
            if let Some(address) = body.get("tsl_address") {
                camera.tsl_address = address.as_u64().map(|address| address.min(65534) as u16);
            }
            if let Some(place) = body.get("place").filter(|place| place.is_object()) {
                camera.place.across = place["x"].as_f64().unwrap_or(camera.place.across);
                camera.place.along = place["y"].as_f64().unwrap_or(camera.place.along);
                camera.place.height = place["z"].as_f64().unwrap_or(camera.place.height);
                camera.place.heading = place["heading"].as_f64().unwrap_or(camera.place.heading);
            }
        })?;
    }
    if let Some(tally_body) = body.get("tally").and_then(|tally_body| tally_body.as_object()) {
        let number = number_field(tally_body, "camera").ok_or("tally needs a camera")? as u32;
        engine.tally(number, flag(tally_body, "pgm").unwrap_or(false), flag(tally_body, "pvw").unwrap_or(false))?;
    }
    if let Some(subnet_text) = body.get("scan").and_then(|value| value.as_str()) {
        let port = number_field(body, "port").map(|port| port as u16).unwrap_or(visca::PORT);
        let found = scan(subnet_text, port, Duration::from_millis(800))?;
        let known: HashSet<String> = engine.cameras().iter().map(|camera| camera.configuration().address).collect();
        let mut added = Vec::new();
        for found_address in &found {
            if !known.contains(found_address) {
                let camera = configuration_of(&json!({"address": found_address, "protocol": "visca"})).ok_or("bad address")?;
                added.push(engine.add(camera, [None; PRESETS], 1.0));
            }
        }
        if !added.is_empty() {
            engine.save();
        }
        engine.event(format!("SCAN {subnet_text}: {} FOUND, {} NEW", found.len(), added.len()));
        extra.insert("found".into(), json!(found));
        extra.insert("added".into(), json!(added));
    }
    if let Some(freed_address) = body.get("freed").and_then(|value| value.as_str()) {
        extra.insert("freed_port".into(), json!(engine.start_freed(freed_address)?));
    }
    if let Some(bind) = body.get("tsl").and_then(|value| value.as_str()) {
        extra.insert("tsl_port".into(), json!(engine.start_tsl(bind)?));
        engine.save();
    }
    let mut value = status(engine);
    if let Value::Object(object) = &mut value {
        object.extend(extra);
    }
    Ok(value)
}

/// POST /api/ptz/<n>/move.
pub fn post_move(engine: &Engine, number: u32, body: &Map<String, Value>) -> Result<Value, String> {
    if flag(body, "stop") == Some(true) {
        engine.stop(number)?;
        return Ok(json!({"ok": true, "camera": number, "stopped": true}));
    }
    let speeds = ["pan_speed", "tilt_speed", "zoom_speed", "focus_speed", "ped", "dolly"].map(|key| number_field(body, key));
    if speeds.iter().any(Option::is_some) {
        engine.drive(number, speeds)?;
    }
    if let Some(rate) = number_field(body, "rate") {
        engine.set_rate(number, rate)?;
    }
    let camera = engine.camera(number).ok_or(format!("no camera {number}"))?;
    let (pan, tilt) = (number_field(body, "pan"), number_field(body, "tilt"));
    if pan.is_some() || tilt.is_some() {
        // one axis alone keeps the other where it is
        let readback = camera.live().readback;
        let pan = pan.or(readback.pan).unwrap_or(0.0).clamp(-engine::PAN_RANGE, engine::PAN_RANGE);
        let tilt = tilt.or(readback.tilt).unwrap_or(0.0).clamp(-engine::TILT_RANGE, engine::TILT_RANGE);
        engine.command(number, Command::Absolute { pan, tilt, zoom: None, speed: 1.0 })?;
    }
    if let Some(zoom) = number_field(body, "zoom") {
        engine.command(number, Command::Zoom(zoom.clamp(0.0, 100.0)))?;
    }
    if let Some(amount) = number_field(body, "focus") {
        engine.command(number, Command::Focus(amount.clamp(0.0, 100.0)))?;
    }
    if let Some(amount) = number_field(body, "iris") {
        engine.command(number, Command::Iris(amount.clamp(visca::APERTURE_OPEN, visca::APERTURE_SHUT)))?;
    }
    if let Some(on) = flag(body, "autoiris") {
        engine.command(number, Command::AutoIris(on))?;
    }
    if let Some(on) = flag(body, "autofocus") {
        engine.command(number, Command::AutoFocus(on))?;
    }
    Ok(json!({"ok": true, "camera": number}))
}

/// POST /api/ptz/<n>/preset/<k> (k from the path) or /api/ptz/<n>/preset ({recall | store | clear: k}).
pub fn post_preset(engine: &Engine, number: u32, preset: Option<usize>, body: &Map<String, Value>) -> Result<Value, String> {
    let preset_number = |key: &str| number_field(body, key).map(|value| value as usize);
    let (preset, what) = match preset {
        Some(preset) if flag(body, "store") == Some(true) => (preset, "store"),
        Some(preset) if flag(body, "clear") == Some(true) => (preset, "clear"),
        Some(preset) => (preset, "recall"),
        None => match (preset_number("recall"), preset_number("store"), preset_number("clear")) {
            (Some(preset), _, _) => (preset, "recall"),
            (_, Some(preset), _) => (preset, "store"),
            (_, _, Some(preset)) => (preset, "clear"),
            _ => return Err("recall, store or clear a preset 1-6".into()),
        },
    };
    if !(1..=PRESETS).contains(&preset) {
        return Err(format!("preset {preset} is not 1-{PRESETS}"));
    }
    match what {
        "store" => engine.store(number, preset - 1)?,
        "clear" => engine.clear(number, preset - 1)?,
        _ => engine.recall(number, preset - 1)?,
    }
    Ok(json!({"ok": true, "camera": number, "preset": preset, "did": what}))
}

/// POST /api/ptz/<n>/look_at.
pub fn post_look_at(engine: &Engine, number: u32, body: &Map<String, Value>) -> Result<Value, String> {
    let (across, along) = (number_field(body, "x").ok_or("look_at needs x")?, number_field(body, "y").ok_or("look_at needs y")?);
    let (pan, tilt) = engine.look_at(number, across, along, number_field(body, "z").unwrap_or(0.0))?;
    Ok(json!({"ok": true, "camera": number, "pan": (pan * 10.0).round() / 10.0, "tilt": (tilt * 10.0).round() / 10.0}))
}

/// Sends a POST to the right handler by its path. None: not a PTZ path. Why: plugin.rs and the tests share it.
pub fn post(engine: &Engine, path: &str, body: &Map<String, Value>) -> Option<Result<Value, String>> {
    if path == "/api/ptz" {
        return Some(post_bucket(engine, body));
    }
    let rest = path.strip_prefix("/api/ptz/")?;
    let mut segments = rest.split('/');
    let number: u32 = match segments.next()?.parse() {
        Ok(number) => number,
        Err(_) => return Some(Err(format!("no such route {path}"))),
    };
    Some(match (segments.next(), segments.next(), segments.next()) {
        (Some("move"), None, _) => post_move(engine, number, body),
        (Some("preset"), None, _) => post_preset(engine, number, None, body),
        (Some("preset"), Some(preset), None) => preset.parse().map_err(|_| format!("preset {preset} is not a number")).and_then(|preset| post_preset(engine, number, Some(preset), body)),
        (Some("look_at"), None, _) => post_look_at(engine, number, body),
        _ => Err(format!("no such route {path}")),
    })
}

/// The sequence number of the inquiries of a scan. Why: a camera gives it back, so an answer to something else is known.
const SCAN_SEQUENCE: u32 = 0x5CA4;

/// Tells if a scan of the network `octets` on `port` asked `from`.
///
/// Why: the socket takes a datagram from any address, and each camera found is added and then sent commands.
fn was_asked(from: std::net::SocketAddr, octets: [u8; 3], port: u16) -> bool {
    matches!(from, std::net::SocketAddr::V4(address) if address.port() == port && address.ip().octets()[..3] == octets)
}

/// Tells if a datagram is the answer of a camera to the inquiry of a scan.
fn is_scan_answer(datagram: &[u8]) -> bool {
    visca::unwrap(datagram).is_some_and(|(payload, sequence, message)| payload == visca::PAYLOAD_REPLY && sequence == SCAN_SEQUENCE && matches!(visca::reply(message), Some(visca::Reply::Answer(_))))
}

/// Finds VISCA over IP (Internet Protocol) heads on a /24: sends CAM_VersionInq to .1 … .254 on `port` and keeps who answers within
/// `wait`. Gives "a.b.c.d" (or "a.b.c.d:port" off 52381). Why: discovery (#188); POST only, never on a GET.
pub fn scan(subnet_text: &str, port: u16, wait: Duration) -> Result<Vec<String>, String> {
    let base = subnet_text.split('/').next().unwrap_or("");
    let octets: Vec<u8> = base.split('.').filter_map(|octet| octet.parse().ok()).collect();
    if octets.len() < 3 || subnet_text.split('/').nth(1).is_some_and(|message| message != "24") {
        return Err(format!("scan takes a /24 such as 192.168.1.0/24, not {subnet_text}"));
    }
    if let Some(refusal) = wbs_net::refuse_send(std::net::Ipv4Addr::new(octets[0], octets[1], octets[2], 1).into()) {
        return Err(refusal);
    }
    let socket = UdpSocket::bind("0.0.0.0:0").map_err(|error| error.to_string())?;
    let message = visca::wrap(visca::PAYLOAD_INQUIRY, SCAN_SEQUENCE, &visca::INQUIRY_VERSION);
    for host in 1..=254u8 {
        let _ = socket.send_to(&message, (std::net::Ipv4Addr::new(octets[0], octets[1], octets[2], host), port));
    }
    let end = Instant::now() + wait;
    let mut found = Vec::new();
    let mut buffer = [0u8; 256];
    while let Some(remaining) = end.checked_duration_since(Instant::now()).filter(|duration| !duration.is_zero()) {
        let _ = socket.set_read_timeout(Some(remaining));
        let Ok((length, from)) = socket.recv_from(&mut buffer) else { break };
        let answered = was_asked(from, [octets[0], octets[1], octets[2]], port) && is_scan_answer(&buffer[..length]);
        let found_address = if port == visca::PORT { from.ip().to_string() } else { format!("{}:{}", from.ip(), from.port()) };
        if answered && !found.contains(&found_address) {
            found.push(found_address);
        }
    }
    found.sort();
    Ok(found)
}
