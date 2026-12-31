// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! X750 REPLAY CONTROL: the plugin `x-replay`, route /api/x-replay.
//!
//! The controls (from SPOG (Like.audio SPOG) iso-recorder: replay_angle, replay_speed, replay_position, mark_poi, replay_play, to_air):
//!
//!   CHANNEL   the LSM (`EVS` Live Slow Motion replay server) channel the keys drive (A … D)
//!   ANGLE     the camera the channel shows (an angle switch at the same TAI (International Atomic Time) time)
//!   SPEED     25 / 50 / 75 / 100 %
//!   POSITION  the lever: 100 % is the live edge, 0 % is WINDOW seconds back; a move scrubs the channel (paused)
//!   WINDOW    the lever's travel, 5 … 600 s (an orange time knob)
//!   MARK IN / MARK OUT, PLAY (latching: PLAY / PAUSE), LIVE
//!   TO AIR    goes to IN and plays at the SPEED lit. Cutting the replay channel to air is the VISION MIXER's (its
//!             bucket): TO AIR rolls the replay, the mixer takes it.

use crate::commands;
use crate::state::{self, lock, tai_now_nanoseconds};
use crate::types::{Link, ReplayChannel, ReplayPost, ReplayState};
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
        let state = status();
        vec![wbs_plugin::Device {
            id: "x750".into(),
            label: "X750 REPLAY CONTROL".into(),
            kind: "replay-control".into(),
            on: state.link.online,
            endpoints: vec!["/api/x-replay".into()],
            extra: serde_json::json!({"far": state.link.url, "channel": state.channel}),
            ..Default::default()
        }]
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        (path == "/api/x-replay").then(|| Ok(json_reply(&serde_json::to_value(status()).unwrap_or(Value::Null))))
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        (path == "/api/x-replay").then(|| {
            Ok(match loads(body).and_then(|value| post(&value)) {
                Ok(state) => json_reply(&serde_json::to_value(state).unwrap_or(Value::Null)),
                Err(error) => json_error(400, &error),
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
pub(crate) fn replay_channels(status_document: &Value) -> Vec<ReplayChannel> {
    crate::http::list(status_document, "channels")
        .iter()
        .enumerate()
        .map(|(place, channel)| {
            let text = |key: &str| channel[key].as_str().unwrap_or("").to_string();
            let name = CHANNELS.get(place).map_or_else(|| format!("{}", place + 1), |id| id.to_string());
            ReplayChannel {
                label: channel["label"].as_str().map_or_else(|| format!("LSM {name}"), String::from),
                id: name,
                state: channel_state(channel),
                speed: channel["speed"].as_f64().unwrap_or(0.0),
                camera: channel["camera"].as_u64().unwrap_or(0) as u32,
                position_timecode: text("position_tc"),
                in_timecode: text("in_tc"),
                out_timecode: text("out_tc"),
                clip_left_seconds: channel["clip_remaining_ns"].as_f64().map_or(-1.0, |nanoseconds| nanoseconds / 1e9),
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
pub(crate) fn camera_labels(document: &Value) -> Vec<String> {
    let labels: Vec<String> = crate::http::list(document, "cameras")
        .iter()
        .enumerate()
        .take(CAMERAS)
        .map(|(place, camera)| camera["label"].as_str().map_or_else(|| format!("CAM {}", place + 1), String::from))
        .collect();
    if labels.is_empty() {
        (1..=4).map(|number| format!("CAM {number}")).collect()
    } else {
        labels
    }
}

/// Gives the link part of a reply from a status read. Why: each of the three replies carries it.
pub(crate) fn link(answer: &Result<Value, String>) -> Link {
    Link { online: answer.is_ok(), error: answer.as_ref().err().cloned().unwrap_or_default(), url: lock().url.clone() }
}

/// Gives GET /api/x-replay: the settings, with the replay's channels and cameras when it answers.
pub fn status() -> ReplayState {
    let answer = state::status();
    let document = answer.as_ref().ok().cloned().unwrap_or(Value::Null);
    let channels = replay_channels(&document);
    let link = link(&answer);
    let state = lock();
    let me = channels.get(state.channel);
    let driven_state = me.map_or("", |channel| channel.state.as_str());
    // The lever follows the channel when the replay gives its TAI position; else it stays where it was put.
    let mut position = state.position;
    if let Some(nanoseconds) = crate::http::list(&document, "channels").get(state.channel).and_then(|channel| channel["position_ns"].as_f64()) {
        let back_seconds = (tai_now_nanoseconds() as f64 - nanoseconds) / 1e9;
        position = (100.0 - back_seconds / state.window_seconds * 100.0).clamp(0.0, 100.0);
    }
    ReplayState {
        link,
        channel: CHANNELS[state.channel].into(),
        cameras: camera_labels(&document),
        angle: me.map(|channel| channel.camera).filter(|channel| *channel > 0).unwrap_or(state.angle),
        speed: state.speed.clone(),
        position: (position * 10.0).round() / 10.0,
        window_seconds: state.window_seconds,
        playing: driven_state == "playing",
        live: driven_state == "live",
        channels,
    }
}

/// Applies POST /api/x-replay. Every key is read before anything is sent; a bad key changes nothing.
///
/// Why: the face sends one key per press, and the parameters (IS-12, LOGIC) one value each.
pub fn post(value: &Value) -> Result<ReplayState, String> {
    let body: ReplayPost = serde_json::from_value(value.clone()).map_err(|error| format!("body: {error}"))?;
    let place = match &body.channel {
        Some(channel) => Some(CHANNELS.iter().position(|name| name.eq_ignore_ascii_case(channel)).ok_or("channel: A, B, C or D")?),
        None => None,
    };
    if let Some(speed_key) = &body.speed {
        if !SPEEDS.contains(&speed_key.as_str()) {
            return Err("speed: 25, 50, 75 or 100".into());
        }
    }
    if let Some(angle) = body.angle {
        if angle == 0 || angle as usize > CAMERAS {
            return Err(format!("angle: 1 … {CAMERAS}"));
        }
    }
    const KEYS: [&str; 6] = ["mark_in", "mark_out", "goto_in", "live", "stop", "to_air"];
    if let Some(key_name) = &body.key {
        if !KEYS.contains(&key_name.as_str()) {
            return Err(format!("key: one of {}", KEYS.join(", ")));
        }
    }
    if let Some(address) = &body.url {
        state::set_url(address)?;
    }
    {
        let mut state = lock();
        if let Some(channel) = place {
            state.channel = channel;
        }
        if let Some(seconds) = body.window_seconds {
            state.window_seconds = seconds.clamp(5.0, 600.0);
        }
    }
    let number = state::channel_number();
    if let Some(speed_key) = &body.speed {
        lock().speed = speed_key.clone();
        commands::speed(number, speed_key.parse::<f64>().unwrap_or(100.0) / 100.0)?;
    }
    if let Some(angle) = body.angle {
        lock().angle = angle;
        commands::angle(number, angle)?;
    }
    if let Some(percent) = body.position {
        let percent = percent.clamp(0.0, 100.0);
        let window = {
            let mut state = lock();
            state.position = percent;
            state.window_seconds
        };
        // The replay keeps playing through a scrub (1.9): the lever pauses first, so the picture follows the hand.
        commands::transport(number, "pause")?;
        commands::position(number, lever_tai(percent, window, tai_now_nanoseconds()))?;
    }
    if let Some(play) = body.play {
        commands::transport(number, if play { "play" } else { "pause" })?;
    }
    if let Some(key_name) = body.key.as_deref() {
        match key_name {
            "mark_in" => commands::marks(number, "in").map(|_| ())?,
            "mark_out" => commands::marks(number, "out").map(|_| ())?,
            "goto_in" => commands::marks(number, "goto-in").map(|_| ())?,
            "live" => commands::transport(number, "live").map(|_| ())?,
            "stop" => commands::transport(number, "stop").map(|_| ())?,
            _ => {
                // TO AIR: from IN (when there is one: no IN is not an error), at the SPEED lit.
                let _ = commands::marks(number, "goto-in");
                let speed_factor = lock().speed.parse::<f64>().unwrap_or(100.0) / 100.0;
                commands::speed(number, speed_factor)?;
                commands::transport(number, "play")?;
                wbs_log::information("x-replay", &format!("TO AIR: LSM {} rolls at {} %", CHANNELS[number - 1], speed_factor * 100.0));
            }
        }
    }
    state::save();
    Ok(status())
}

/// Gives the TAI time (nanoseconds) of the lever at `p` % with a travel of `window_s` seconds, at TAI `now_ns`.
/// Why: 100 % is now (the live edge), 0 % is the whole window back.
pub fn lever_tai(percent: f64, window_seconds: f64, now_nanoseconds: i128) -> i64 {
    let back_nanoseconds = ((100.0 - percent.clamp(0.0, 100.0)) / 100.0 * window_seconds * 1e9) as i128;
    (now_nanoseconds - back_nanoseconds) as i64
}

/// Gives the parameters of the X750: IS-12 properties, IS-07 tallies (the booleans), the API (Application Programming Interface) card, LOGIC.
pub fn params() -> Vec<wbs_plugin::params::Parameter> {
    use wbs_plugin::params::Parameter;
    let module = "x-replay";
    let route = "/api/x-replay";
    vec![
        Parameter::boolean(module, "x-replay/online", "X750 REPLAY · LINK").read(route, "/link/online"),
        Parameter::options(module, "x-replay/channel", "X750 REPLAY · CHANNEL", &CHANNELS).read(route, "/channel").write(route, r#"{"channel": $v}"#),
        Parameter::number(module, "x-replay/angle", "X750 REPLAY · ANGLE", 1.0, CAMERAS as f64, "", 1.0).read(route, "/angle").write(route, r#"{"angle": $v}"#),
        Parameter::options(module, "x-replay/speed", "X750 REPLAY · SPEED", &SPEEDS).read(route, "/speed").write(route, r#"{"speed": $v}"#),
        Parameter::number(module, "x-replay/position", "X750 REPLAY · POSITION", 0.0, 100.0, "%", 0.1).read(route, "/position").write(route, r#"{"position": $v}"#),
        Parameter::number(module, "x-replay/window", "X750 REPLAY · WINDOW", 5.0, 600.0, "s", 1.0).read(route, "/window_s").write(route, r#"{"window_s": $v}"#),
        Parameter::boolean(module, "x-replay/play", "X750 REPLAY · PLAY").read(route, "/playing").write(route, r#"{"play": $v}"#).on_air(),
        Parameter::boolean(module, "x-replay/live", "X750 REPLAY · LIVE").read(route, "/live"),
        Parameter::action(module, "x-replay/mark_in", "X750 REPLAY · MARK IN").write(route, r#"{"key": "mark_in"}"#),
        Parameter::action(module, "x-replay/mark_out", "X750 REPLAY · MARK OUT").write(route, r#"{"key": "mark_out"}"#),
        Parameter::action(module, "x-replay/go_live", "X750 REPLAY · BACK TO LIVE").write(route, r#"{"key": "live"}"#),
        Parameter::action(module, "x-replay/to_air", "X750 REPLAY · TO AIR").write(route, r#"{"key": "to_air"}"#).on_air(),
    ]
}
