// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! CAMERA FOLLOW (X754): an automatic camera director (WardBeckSystems/WBSps.ca-Site-building-tools#197). With AUTO on,
//! the switcher follows the person who talks. The idea is that of InsanityRadio/automix; no code of it is used.
//!
//! - director.rs: the rules, a pure state machine.
//! - microphones.rs: the A566 speech gates and the faders. switcher.rs: the switcher, behind an interface, and the ATEM.
//! - vision_mixer.rs: the MXL (Media eXchange Layer) VISION MIXER as the switcher (`mixer: "vision-mixer"`).
//! - log.rs: the shot and talker log with timecode.
//! - This file: the settings (camera-follow.json beside the log), the API (Application Programming Interface) and the
//!   round that joins them.
//!
//! AUTO is never saved: it is off at each start. When a page switched it on (`controller`), that page must say within
//! `CONTROLLER_LIMIT` that it is still there; else AUTO goes off and the shot stays. AUTO from a control protocol has no
//! page to lose.
//!
//! ```text
//! GET  /api/camera-follow {auto, phase, stopped, error, mixer ("atem" | "vision-mixer"), device, mix_effect, connected, switcher, program, preview,
//!                          target, shot_seconds, inputs: [{source, name, short}], wide, slate, minimum_shot_seconds,
//!                          hold_seconds, wide_every_seconds, two_talkers_wide, microphones: [{microphone, name,
//!                          signal_connected, signal_on, level_decibels, talking, open, input, fader}] ×8}
//!                         (null: not known now)
//! GET  /api/camera-follow/log {entries: [{timecode, unix_seconds, event, …}], file}
//! POST /api/camera-follow {auto, controller?} | {controller} (still there) | {controller, gone: true} |
//!                         {microphone, input?, fader?} | {mixer?, device?, mix_effect?, wide?, slate?, minimum_shot_seconds?,
//!                         hold_seconds?, wide_every_seconds?, two_talkers_wide?}
//! ```

pub mod director;
mod log;
mod microphones;
mod plugin;
mod settings;
pub mod switcher;
mod vision_mixer;

pub use plugin::plug;

use director::{Director, Event, Microphone, Order, Stop, View, MICROPHONES};
use microphones::Reading;
use serde_json::{json, Map, Value};
use settings::{Mixer, Settings};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};
use switcher::{Atem, Seen, Switcher};

pub(crate) const ROUTE: &str = "/api/camera-follow";
/// A page that says nothing for this long is lost. Why so long: a browser runs the timers of a hidden tab only once a
/// minute. A page that closes says so at once.
const CONTROLLER_LIMIT: Duration = Duration::from_secs(75);
/// The faders are asked at most this often. Why: their reply is large (128 channels).
const FADERS_EVERY: Duration = Duration::from_millis(200);

/// The page that switched AUTO on.
struct Controller {
    name: String,
    heard: Instant,
}

#[derive(Default)]
struct State {
    settings: Settings,
    director: Director,
    controller: Option<Controller>,
    stopped: Option<Stop>,
    readings: Option<[Reading; MICROPHONES]>,
    seen: Option<Seen>,
    /// why the switcher or the microphones do not answer
    error: String,
    log: log::Log,
}

fn lock() -> MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| {
        let settings = std::fs::read_to_string(settings_path()).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()).map(|saved| Settings::restored(&saved)).unwrap_or_default();
        let mut state = State { settings, ..Default::default() };
        state.log.file = Some(wbs_log::log_path().with_file_name("camera-follow-log.jsonl"));
        Mutex::new(state)
    }).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn settings_path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("camera-follow.json")
}

/// The time of the director: since the first call.
fn now() -> Duration {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed()
}

/// GET of another plugin of the Tap. None: no answer, or not JSON (JavaScript Object Notation).
pub(crate) fn ask(route: &str) -> Option<Value> {
    match wbs_plugin::route_get(route, "")? {
        Ok(wbs_plugin::Reply::Json(200, body)) => serde_json::from_slice(&body).ok(),
        _ => None,
    }
}

fn switcher_of(settings: &Settings) -> Box<dyn Switcher> {
    match settings.mixer {
        Mixer::Atem => Box::new(Atem { device: settings.device, mix_effect: settings.mix_effect }),
        Mixer::VisionMixer => Box::new(vision_mixer::VisionMixer { mix_effect: settings.mix_effect }),
    }
}

impl State {
    fn input_name(&self, source: u16) -> String {
        self.seen.as_ref().and_then(|seen| seen.inputs.iter().find(|input| input.source == source)).map(|input| input.name.clone()).unwrap_or_default()
    }

    /// Puts what happened in the log.
    fn note(&mut self, events: Vec<Event>) {
        let unix_seconds = wbs_common::now_seconds();
        for event in events {
            let person = |place: usize| json!({"microphone": place + 1, "name": self.readings.as_ref().map(|readings| readings[place].name.clone()), "input": self.settings.microphones[place].input});
            let on_air = self.seen.as_ref().map(|seen| seen.buses.program);
            let (word, facts) = match event {
                Event::AutoOn => ("auto_on", json!({"input": on_air})),
                Event::AutoOff(reason) => {
                    self.stopped = Some(reason);
                    self.controller = None;
                    wbs_log::information("camera-follow", &format!("AUTO is off: {}", reason.words()));
                    ("auto_off", json!({"reason": reason.words(), "input": on_air}))
                }
                Event::Shot { input, by_director } => ("shot", json!({"input": input, "name": self.input_name(input), "by": if by_director { "director" } else { "operator" }})),
                Event::TalkStart(place) => ("talk_start", person(place)),
                Event::TalkEnd(place) => ("talk_end", person(place)),
                Event::FaderStart(place) => ("fader_start", person(place)),
            };
            self.log.add(unix_seconds, word, facts);
        }
    }

    fn switch_auto(&mut self, on: bool, controller: Option<&str>) -> Result<(), String> {
        let event = if on {
            if !self.settings.microphones.iter().any(|microphone| microphone.input != 0) {
                return Err("give a microphone its input first".into());
            }
            if self.seen.is_none() || self.readings.is_none() {
                return Err(format!("AUTO stays off: {}", self.error));
            }
            let event = self.director.switch_on(now());
            if event.is_some() {
                self.stopped = None;
                self.controller = controller.map(|name| Controller { name: name.to_string(), heard: Instant::now() });
            }
            event
        } else {
            self.director.switch_off(Stop::Operator)
        };
        self.note(event.into_iter().collect());
        Ok(())
    }

    /// A page says that it is still there, or that it goes. Only the page that switched AUTO on counts.
    fn hear_controller(&mut self, name: &str, gone: bool) {
        let Some(controller) = self.controller.as_mut().filter(|controller| controller.name == name) else { return };
        controller.heard = Instant::now();
        if gone {
            let event = self.director.switch_off(Stop::ControllerLost);
            self.note(event.into_iter().collect());
        }
    }

    fn json(&self) -> Value {
        let settings = &self.settings;
        let buses = self.seen.as_ref().map(|seen| seen.buses);
        let people: Vec<Value> = settings.microphones.iter().enumerate().map(|(place, microphone)| {
            let reading = self.readings.as_ref().map(|readings| &readings[place]);
            json!({"microphone": place + 1, "name": reading.map(|reading| &reading.name), "signal_connected": reading.map(|reading| reading.connected), "signal_on": reading.map(Reading::signal_on),
                "level_decibels": reading.map(|reading| reading.level), "talking": reading.map(|reading| reading.talking), "open": reading.map(|reading| reading.open), "input": microphone.input, "fader": microphone.fader})
        }).collect();
        let mut reply = settings.json();
        let facts = json!({
            "auto": self.director.is_on(), "phase": self.director.phase().words(), "stopped": self.stopped.map(Stop::words), "error": self.error,
            "connected": self.seen.is_some(), "switcher": self.seen.as_ref().map(|seen| &seen.name),
            "program": buses.map(|buses| buses.program), "preview": buses.map(|buses| buses.preview),
            "target": buses.and(self.director.is_on().then(|| self.director.target(now(), &settings.rules())).flatten()),
            "shot_seconds": buses.and(self.director.shot_age(now())).map(|age| (age.as_secs_f64() * 10.0).round() / 10.0),
            "inputs": self.seen.iter().flat_map(|seen| &seen.inputs).map(|input| json!({"source": input.source, "name": input.name, "short": input.short})).collect::<Vec<_>>(),
            "microphones": people,
        });
        if let (Some(reply), Value::Object(facts)) = (reply.as_object_mut(), facts) {
            reply.extend(facts);
        }
        reply
    }
}

pub fn status() -> Value {
    lock().json()
}

pub(crate) fn log_json() -> Value {
    lock().log.json()
}

/// POST /api/camera-follow.
pub fn post(body: &Map<String, Value>) -> Result<Value, String> {
    let mut state = lock();
    let controller = body.get("controller").map(|name| name.as_str().filter(|name| !name.is_empty() && name.len() <= 64).ok_or("controller is a short text")).transpose()?;
    if let Some(on) = body.get("auto") {
        state.switch_auto(on.as_bool().ok_or("auto is true or false")?, controller)?;
    } else if let Some(name) = controller {
        state.hear_controller(name, body.get("gone") == Some(&json!(true)));
    } else {
        let settings = state.settings.changed(body)?;
        if (settings.mixer, settings.device, settings.mix_effect) != (state.settings.mixer, state.settings.device, state.settings.mix_effect) {
            let event = state.director.forget_switcher();
            state.note(event.into_iter().collect());
            state.seen = None;
        }
        if settings != state.settings {
            state.settings = settings;
            if let Err(error) = std::fs::write(settings_path(), state.settings.json().to_string()) {
                wbs_log::warn("camera-follow", &format!("the settings are not saved: {error}"));
            }
        }
    }
    Ok(state.json())
}

/// What the round keeps of the faders between two questions.
#[derive(Default)]
struct Faders {
    asked: Option<Instant>,
    reply: Option<Value>,
}

impl Faders {
    /// The newest reply; None when no microphone has a fader or there is no answer.
    fn read(&mut self, settings: &Settings) -> Option<&Value> {
        if settings.microphones.iter().all(|microphone| microphone.fader == 0) {
            *self = Faders::default();
        } else if self.asked.is_none_or(|asked| asked.elapsed() >= FADERS_EVERY) {
            *self = Faders { asked: Some(Instant::now()), reply: ask("/api/faders") };
        }
        self.reply.as_ref()
    }
}

/// One round: look, decide, order. Gives the wait until the next.
fn round(faders: &mut Faders) -> Duration {
    let settings = lock().settings.clone();
    // the questions go out without the lock; the switcher last, so that its state is the newest
    let readings = ask("/api/a566").and_then(|automixer| microphones::read(&automixer, faders.read(&settings), &settings.microphones.map(|microphone| microphone.fader)));
    let switcher = switcher_of(&settings);
    let seen = switcher.seen();
    // The lock stays until the orders are out. Why: after the reply to "AUTO off", no order may follow.
    let mut state = lock();
    if state.settings != settings {
        return Duration::ZERO;
    }
    state.error = match (&seen, &readings) {
        (Err(error), _) => error.clone(),
        (_, None) => "NO MICROPHONES: THE A566 OR THE FADERS DO NOT ANSWER".into(),
        _ => String::new(),
    };
    state.seen = seen.ok();
    state.readings = readings;
    let view = View {
        microphones: state.readings.as_ref().map(|readings| std::array::from_fn(|place| Microphone { input: settings.microphones[place].input, talking: readings[place].talking, open: readings[place].open })),
        switcher: state.seen.as_ref().map(|seen| seen.buses),
        controller: state.controller.as_ref().is_none_or(|controller| controller.heard.elapsed() < CONTROLLER_LIMIT),
    };
    let (orders, events) = state.director.step(now(), &view, &settings.rules());
    for order in orders {
        let sent = match order {
            Order::Preview(source) => switcher.preview(source),
            Order::Cut => switcher.cut(),
        };
        if let Err(error) = sent {
            // the director sees that the switcher does not follow, and stops
            wbs_log::warn("camera-follow", &format!("the switcher refused {order:?}: {error}"));
        }
    }
    state.note(events);
    let in_use = settings.has_switcher() && settings.microphones.iter().any(|microphone| microphone.input != 0);
    Duration::from_millis(if state.director.is_on() { 40 } else if in_use { 100 } else { 1000 })
}

/// Starts the round.
pub(crate) fn start() {
    wbs_plugin::spawn_named("camera-follow", || {
        let mut faders = Faders::default();
        loop {
            let wait = round(&mut faders);
            std::thread::sleep(wait);
        }
    });
}

#[cfg(test)]
mod tests;
