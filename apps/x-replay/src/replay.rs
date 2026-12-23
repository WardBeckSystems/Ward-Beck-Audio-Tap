// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! X750 REPLAY CONTROL: the plugin `x-replay`, route /api/x-replay.
//!
//! The controls (from SPOG iso-recorder: replay_angle, replay_speed, replay_position, mark_poi, replay_play, to_air):
//!
//!   CHANNEL   the LSM channel the keys drive (A … D)
//!   ANGLE     the camera the channel shows (an angle switch at the same TAI time)
//!   SPEED     25 / 50 / 75 / 100 %
//!   POSITION  the lever: 100 % is the live edge, 0 % is WINDOW seconds back; a move scrubs the channel (paused)
//!   WINDOW    the lever's travel, 5 … 600 s (an orange time knob)
//!   MARK IN / MARK OUT, PLAY (latching: PLAY / PAUSE), LIVE
//!   TO AIR    goes to IN and plays at the SPEED lit. Cutting the replay channel to air is the VISION MIXER's (its
//!             bucket): TO AIR rolls the replay, the mixer takes it.

use crate::cmd;
use crate::state::{self, lock, tai_now_ns};
use crate::types::{Link, ReplayChan, ReplayPost, ReplayState};
use crate::{CAMERAS, CHANNELS, SPEEDS};
use serde_json::Value;
use wbs_plugin::reply::{json_error, loads};
use wbs_plugin::{json_reply, Plugin, RouteResult};

/// The plugin of the X750.
struct ReplayPlugin;

impl Plugin for ReplayPlugin {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "x-replay"
    }
    fn devices(&self) -> Vec<wbs_plugin::Device> {
        let s = status();
        vec![wbs_plugin::Device {
            id: "x750".into(),
            label: "X750 REPLAY CONTROL".into(),
            kind: "replay-control".into(),
            on: s.link.online,
            endpoints: vec!["/api/x-replay".into()],
            extra: serde_json::json!({"far": s.link.url, "channel": s.channel}),
            ..Default::default()
        }]
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/x-replay").then(|| Ok(json_reply(&serde_json::to_value(status()).unwrap_or(Value::Null))))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/x-replay").then(|| {
            Ok(match loads(body).and_then(|v| post(&v)) {
                Ok(s) => json_reply(&serde_json::to_value(s).unwrap_or(Value::Null)),
                Err(e) => json_error(400, &e),
            })
        })
    }
}

/// Registers the plugin and its parameters. Why: lib.rs `plug` calls it.
pub fn plug() {
    wbs_plugin::register(&ReplayPlugin);
    wbs_plugin::params::declare(params());
}

/// Gives the channels of the replay's status (mxl-replay 1.9: `live` and `playing` are booleans, `shot` is the
/// clip's state). A key missing reads as unknown.
pub(crate) fn chans(status_document: &Value) -> Vec<ReplayChan> {
    crate::http::list(status_document, "channels")
        .iter()
        .enumerate()
        .map(|(place, channel)| {
            let text = |key: &str| channel[key].as_str().unwrap_or("").to_string();
            let name = CHANNELS.get(place).map_or_else(|| format!("{}", place + 1), |id| id.to_string());
            ReplayChan {
                label: channel["label"].as_str().map_or_else(|| format!("LSM {name}"), String::from),
                id: name,
                state: channel_state(channel),
                speed: channel["speed"].as_f64().unwrap_or(0.0),
                camera: channel["camera"].as_u64().unwrap_or(0) as u32,
                position_tc: text("position_tc"),
                in_tc: text("in_tc"),
                out_tc: text("out_tc"),
                clip_left_s: channel["clip_remaining_ns"].as_f64().map_or(-1.0, |nanoseconds| nanoseconds / 1e9),
            }
        })
        .collect()
}

/// Gives one word for a channel of the status: "live", "playing", or its shot's state ("cued", "paused", "ended").
pub(crate) fn channel_state(channel: &Value) -> String {
    if channel["live"].as_bool() == Some(true) {
        "live".into()
    } else if channel["playing"].as_bool() == Some(true) {
        "playing".into()
    } else {
        match channel["shot"].as_str() {
            Some("cued") => "cued".into(),
            Some("ended") => "ended".into(),
            Some(_) => "paused".into(),
            None => String::new(),
        }
    }
}

/// Gives the camera labels of the replay's status (CAM 1 … CAM 4 when it lists none: its default REPLAY_INPUTS).
pub(crate) fn camera_labels(st: &Value) -> Vec<String> {
    let cams: Vec<String> = crate::http::list(st, "cameras")
        .iter()
        .enumerate()
        .take(CAMERAS)
        .map(|(place, camera)| camera["label"].as_str().map_or_else(|| format!("CAM {}", place + 1), String::from))
        .collect();
    if cams.is_empty() {
        (1..=4).map(|i| format!("CAM {i}")).collect()
    } else {
        cams
    }
}

/// Gives the link part of a reply from a status read. Why: each of the three replies carries it.
pub(crate) fn link(r: &Result<Value, String>) -> Link {
    Link { online: r.is_ok(), error: r.as_ref().err().cloned().unwrap_or_default(), url: lock().url.clone() }
}

/// Gives GET /api/x-replay: the settings, with the replay's channels and cameras when it answers.
pub fn status() -> ReplayState {
    let r = state::status();
    let st = r.as_ref().ok().cloned().unwrap_or(Value::Null);
    let chans = chans(&st);
    let link = link(&r);
    let s = lock();
    let me = chans.get(s.channel);
    let st_of = me.map_or("", |c| c.state.as_str());
    // The lever follows the channel when the replay gives its TAI position; else it stays where it was put.
    let mut position = s.position;
    if let Some(ns) = crate::http::list(&st, "channels").get(s.channel).and_then(|c| c["position_ns"].as_f64()) {
        let back_s = (tai_now_ns() as f64 - ns) / 1e9;
        position = (100.0 - back_s / s.window_s * 100.0).clamp(0.0, 100.0);
    }
    ReplayState {
        link,
        channel: CHANNELS[s.channel].into(),
        cameras: camera_labels(&st),
        angle: me.map(|c| c.camera).filter(|c| *c > 0).unwrap_or(s.angle),
        speed: s.speed.clone(),
        position: (position * 10.0).round() / 10.0,
        window_s: s.window_s,
        playing: st_of == "playing",
        live: st_of == "live",
        channels: chans,
    }
}

/// Applies POST /api/x-replay. Every key is read before anything is sent; a bad key changes nothing.
///
/// Why: the face sends one key per press, and the parameters (IS-12, LOGIC) one value each.
pub fn post(v: &Value) -> Result<ReplayState, String> {
    let b: ReplayPost = serde_json::from_value(v.clone()).map_err(|e| format!("body: {e}"))?;
    let ch = match &b.channel {
        Some(c) => Some(CHANNELS.iter().position(|x| x.eq_ignore_ascii_case(c)).ok_or("channel: A, B, C or D")?),
        None => None,
    };
    if let Some(sp) = &b.speed {
        if !SPEEDS.contains(&sp.as_str()) {
            return Err("speed: 25, 50, 75 or 100".into());
        }
    }
    if let Some(a) = b.angle {
        if a == 0 || a as usize > CAMERAS {
            return Err(format!("angle: 1 … {CAMERAS}"));
        }
    }
    const KEYS: [&str; 6] = ["mark_in", "mark_out", "goto_in", "live", "stop", "to_air"];
    if let Some(k) = &b.key {
        if !KEYS.contains(&k.as_str()) {
            return Err(format!("key: one of {}", KEYS.join(", ")));
        }
    }
    if let Some(u) = &b.url {
        state::set_url(u)?;
    }
    {
        let mut s = lock();
        if let Some(c) = ch {
            s.channel = c;
        }
        if let Some(w) = b.window_s {
            s.window_s = w.clamp(5.0, 600.0);
        }
    }
    let n = state::channel_no();
    if let Some(sp) = &b.speed {
        lock().speed = sp.clone();
        cmd::speed(n, sp.parse::<f64>().unwrap_or(100.0) / 100.0)?;
    }
    if let Some(a) = b.angle {
        lock().angle = a;
        cmd::angle(n, a)?;
    }
    if let Some(p) = b.position {
        let p = p.clamp(0.0, 100.0);
        let window = {
            let mut s = lock();
            s.position = p;
            s.window_s
        };
        // The replay keeps playing through a scrub (1.9): the lever pauses first, so the picture follows the hand.
        cmd::transport(n, "pause")?;
        cmd::position(n, lever_tai(p, window, tai_now_ns()))?;
    }
    if let Some(play) = b.play {
        cmd::transport(n, if play { "play" } else { "pause" })?;
    }
    if let Some(k) = b.key.as_deref() {
        match k {
            "mark_in" => cmd::marks(n, "in").map(|_| ())?,
            "mark_out" => cmd::marks(n, "out").map(|_| ())?,
            "goto_in" => cmd::marks(n, "goto-in").map(|_| ())?,
            "live" => cmd::transport(n, "live").map(|_| ())?,
            "stop" => cmd::transport(n, "stop").map(|_| ())?,
            _ => {
                // TO AIR: from IN (when there is one: no IN is not an error), at the SPEED lit.
                let _ = cmd::marks(n, "goto-in");
                let sp = lock().speed.parse::<f64>().unwrap_or(100.0) / 100.0;
                cmd::speed(n, sp)?;
                cmd::transport(n, "play")?;
                wbs_log::info("x-replay", &format!("TO AIR: LSM {} rolls at {} %", CHANNELS[n - 1], sp * 100.0));
            }
        }
    }
    state::save();
    Ok(status())
}

/// Gives the TAI time (ns) of the lever at `p` % with a travel of `window_s` seconds, at TAI `now_ns`.
/// Why: 100 % is now (the live edge), 0 % is the whole window back.
pub fn lever_tai(p: f64, window_s: f64, now_ns: i128) -> i64 {
    let back_ns = ((100.0 - p.clamp(0.0, 100.0)) / 100.0 * window_s * 1e9) as i128;
    (now_ns - back_ns) as i64
}

/// Gives the parameters of the X750: IS-12 properties, IS-07 tallies (the bools), the API card, LOGIC.
pub fn params() -> Vec<wbs_plugin::params::Param> {
    use wbs_plugin::params::Param;
    let m = "x-replay";
    let r = "/api/x-replay";
    vec![
        Param::boolean(m, "x-replay/online", "X750 REPLAY · LINK").read(r, "/link/online"),
        Param::options(m, "x-replay/channel", "X750 REPLAY · CHANNEL", &CHANNELS).read(r, "/channel").write(r, r#"{"channel": $v}"#),
        Param::number(m, "x-replay/angle", "X750 REPLAY · ANGLE", 1.0, CAMERAS as f64, "", 1.0).read(r, "/angle").write(r, r#"{"angle": $v}"#),
        Param::options(m, "x-replay/speed", "X750 REPLAY · SPEED", &SPEEDS).read(r, "/speed").write(r, r#"{"speed": $v}"#),
        Param::number(m, "x-replay/position", "X750 REPLAY · POSITION", 0.0, 100.0, "%", 0.1).read(r, "/position").write(r, r#"{"position": $v}"#),
        Param::number(m, "x-replay/window", "X750 REPLAY · WINDOW", 5.0, 600.0, "s", 1.0).read(r, "/window_s").write(r, r#"{"window_s": $v}"#),
        Param::boolean(m, "x-replay/play", "X750 REPLAY · PLAY").read(r, "/playing").write(r, r#"{"play": $v}"#).on_air(),
        Param::boolean(m, "x-replay/live", "X750 REPLAY · LIVE").read(r, "/live"),
        Param::action(m, "x-replay/mark_in", "X750 REPLAY · MARK IN").write(r, r#"{"key": "mark_in"}"#),
        Param::action(m, "x-replay/mark_out", "X750 REPLAY · MARK OUT").write(r, r#"{"key": "mark_out"}"#),
        Param::action(m, "x-replay/go_live", "X750 REPLAY · BACK TO LIVE").write(r, r#"{"key": "live"}"#),
        Param::action(m, "x-replay/to_air", "X750 REPLAY · TO AIR").write(r, r#"{"key": "to_air"}"#).on_air(),
    ]
}
