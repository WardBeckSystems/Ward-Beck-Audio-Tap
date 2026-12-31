// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The GANGED DELAY's controller (XTM.WBSps.ca#274): one master delay, five named delays that add to it while engaged,
//! and eight channels, each the sum of those and its own offset, on the eight M423 engines M423.201 … M423.208.
//!
//! Why it is in the Tap and not in the page: the delays must follow the video with no page open, presets keep them (they
//! are parameters of the registry), and a named delay can follow the latency that a video function reports
//! (chroma keyer XTM.WBSps.ca#271, scaler #272, dynamic range converter #273, frame rate converter #281).
//!
//! - GET  /api/racks/gang: the settings, each named delay's reported latency, the common delay and each channel's delay.
//! - POST /api/racks/gang: any of `master_milliseconds`, `frame_rate` (the face's readout, 0 … 4),
//!   `offset_<1 … 8>_milliseconds`, `bypass_<1 … 8>`, `named_<1 … 5>_milliseconds`, `named_<1 … 5>_engaged`,
//!   `named_<1 … 5>_follow`, `take_av_sync` (true: the master takes the offset that the AV (audio and video) sync
//!   analyzer X768 measures now).
//!
//! The settings are in gang.json beside the log. Until the first POST the controller changes no engine: engines that a
//! page of before set stay as they are (that page hands its settings over, web/gang-delay.ts).

use serde_json::{json, Map, Value};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use wbs_plugin::params::{declare, reply_value, Parameter};
use wbs_rackio::lock;

/// The delay channels.
const CHANNELS: usize = 8;
/// The named delays.
const NAMED: usize = 5;
/// The longest delay of the M423 engine, milliseconds.
const LONGEST_MILLISECONDS: f64 = 60_000.0;
/// How often the latencies are read and the engines set.
const TICK: Duration = Duration::from_millis(250);

/// What a named delay can follow: its word, the GET path of the function and where its latency is in the reply.
/// "manual" follows nothing: the named delay has its own stored time.
const SOURCES: [(&str, &str, &str); 4] = [
    ("chroma", "/api/vmix", "/chroma/alignment_milliseconds"),
    ("scaler", "/api/conditioning/scaler", "/alignment_milliseconds"),
    ("dynamic_range", "/api/conditioning/dynamic_range", "/alignment_milliseconds"),
    ("frame_rate", "/api/conditioning", "/frc/alignment_milliseconds"),
];
/// The words of the follow setting.
const FOLLOW_WORDS: [&str; 5] = ["manual", "chroma", "scaler", "dynamic_range", "frame_rate"];

/// One named delay.
#[derive(Clone, Debug, PartialEq)]
struct Named {
    /// The stored time (used while it follows nothing).
    milliseconds: f64,
    engaged: bool,
    follow: &'static str,
    /// The latency that the followed function last reported.
    reported_milliseconds: f64,
}

/// The controller.
#[derive(Clone, Debug, PartialEq)]
struct Gang {
    /// A POST or gang.json has set it: only then are the engines set.
    configured: bool,
    master_milliseconds: f64,
    frame_rate: u64,
    offsets_milliseconds: [f64; CHANNELS],
    bypass: [bool; CHANNELS],
    named: [Named; NAMED],
}

impl Default for Gang {
    /// No delay anywhere. The first four named delays follow a video function each and are engaged: a function that is
    /// off reports 0, so they add nothing until the video is delayed.
    fn default() -> Self {
        let named = std::array::from_fn(|index| {
            let follow = SOURCES.get(index).map_or("manual", |source| source.0);
            Named { milliseconds: 0.0, engaged: follow != "manual", follow, reported_milliseconds: 0.0 }
        });
        Gang { configured: false, master_milliseconds: 0.0, frame_rate: 2, offsets_milliseconds: [0.0; CHANNELS], bypass: [false; CHANNELS], named }
    }
}

impl Gang {
    /// The delay every channel follows: the master and the engaged named delays.
    fn common_milliseconds(&self) -> f64 {
        self.named.iter().filter(|named| named.engaged).fold(self.master_milliseconds, |total, named| {
            total + if named.follow == "manual" { named.milliseconds } else { named.reported_milliseconds }
        })
    }

    /// The delay of one channel: the common delay and its offset, never below 0 and never above the engine's longest.
    fn channel_milliseconds(&self, channel: usize) -> f64 {
        let delay = (self.common_milliseconds() + self.offsets_milliseconds[channel]).clamp(0.0, LONGEST_MILLISECONDS);
        (delay * 10_000.0).round() / 10_000.0
    }

    /// Changes settings from a POST body or gang.json; all are checked first (a bad value changes nothing).
    fn set(&mut self, fields: &Map<String, Value>) -> Result<(), String> {
        let mut next = self.clone();
        for (name, value) in fields {
            let number = |lowest: f64, highest: f64| {
                value.as_f64().filter(|number| (lowest..=highest).contains(number)).ok_or_else(|| format!("{name} is a number {lowest} … {highest}"))
            };
            let flag = || value.as_bool().ok_or_else(|| format!("{name} is true or false"));
            let mut parts = name.splitn(3, '_');
            let (first, second, third) = (parts.next().unwrap_or_default(), parts.next().unwrap_or_default(), parts.next().unwrap_or_default());
            let place = |count: usize| second.parse::<usize>().ok().filter(|place| (1..=count).contains(place)).map(|place| place - 1).ok_or_else(|| format!("no setting '{name}'"));
            match (first, third) {
                _ if name == "master_milliseconds" => next.master_milliseconds = number(0.0, LONGEST_MILLISECONDS)?,
                _ if name == "frame_rate" => next.frame_rate = number(0.0, 4.0)?.round() as u64,
                ("offset", "milliseconds") => next.offsets_milliseconds[place(CHANNELS)?] = number(-LONGEST_MILLISECONDS, LONGEST_MILLISECONDS)?,
                ("bypass", "") => next.bypass[place(CHANNELS)?] = flag()?,
                ("named", "milliseconds") => next.named[place(NAMED)?].milliseconds = number(0.0, LONGEST_MILLISECONDS)?,
                ("named", "engaged") => next.named[place(NAMED)?].engaged = flag()?,
                ("named", "follow") => {
                    let index = place(NAMED)?;
                    let word = value.as_str().and_then(|text| FOLLOW_WORDS.iter().find(|word| **word == text)).ok_or_else(|| format!("{name} is one of {}", FOLLOW_WORDS.join(", ")))?;
                    if next.named[index].follow != *word {
                        next.named[index].follow = word;
                        next.named[index].reported_milliseconds = 0.0;
                    }
                }
                _ => return Err(format!("no setting '{name}'")),
            }
        }
        next.configured = true;
        *self = next;
        Ok(())
    }

    /// Takes the offset that the AV (audio and video) sync analyzer measures (audio minus video; positive: the audio is
    /// late): the master gets that much shorter, never below 0.
    fn take_av_sync(&mut self, offset_milliseconds: f64) {
        self.master_milliseconds = (((self.master_milliseconds - offset_milliseconds) * 10_000.0).round() / 10_000.0).clamp(0.0, LONGEST_MILLISECONDS);
        self.configured = true;
    }

    /// The settings as POST takes them. Why: gang.json and GET.
    fn settings(&self) -> Map<String, Value> {
        let mut fields = Map::new();
        fields.insert("master_milliseconds".into(), json!(self.master_milliseconds));
        fields.insert("frame_rate".into(), json!(self.frame_rate));
        for channel in 0..CHANNELS {
            fields.insert(format!("offset_{}_milliseconds", channel + 1), json!(self.offsets_milliseconds[channel]));
            fields.insert(format!("bypass_{}", channel + 1), json!(self.bypass[channel]));
        }
        for (index, named) in self.named.iter().enumerate() {
            fields.insert(format!("named_{}_milliseconds", index + 1), json!(named.milliseconds));
            fields.insert(format!("named_{}_engaged", index + 1), json!(named.engaged));
            fields.insert(format!("named_{}_follow", index + 1), json!(named.follow));
        }
        fields
    }

    /// The reply of GET: the settings and what they give.
    fn reply(&self) -> Value {
        let mut reply = self.settings();
        reply.insert("configured".into(), json!(self.configured));
        for (index, named) in self.named.iter().enumerate() {
            reply.insert(format!("named_{}_reported_milliseconds", index + 1), json!(named.reported_milliseconds));
        }
        reply.insert("common_milliseconds".into(), json!(self.common_milliseconds()));
        for channel in 0..CHANNELS {
            reply.insert(format!("delay_{}_milliseconds", channel + 1), json!(self.channel_milliseconds(channel)));
        }
        Value::Object(reply)
    }

    /// Reads the latency of each named delay that follows a function. `read` gives the latency of one source; None (the
    /// function does not answer now) keeps the last one, so a delay does not move for a missed answer.
    fn follow(&mut self, read: impl Fn(&str, &str) -> Option<f64>) {
        for named in &mut self.named {
            let Some((_, path, pointer)) = SOURCES.iter().find(|source| source.0 == named.follow) else { continue };
            if !named.engaged {
                continue;
            }
            if let Some(latency) = read(path, pointer).filter(|latency| latency.is_finite()) {
                named.reported_milliseconds = latency.clamp(0.0, LONGEST_MILLISECONDS);
            }
        }
    }
}

/// The one controller, read from gang.json at its first use. Why: a request can come before the racks have started, and
/// it must see the saved settings (a page would take "not set yet" as leave to write its own over them).
fn state() -> &'static Mutex<Gang> {
    static STATE: OnceLock<Mutex<Gang>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(load()))
}

/// The controller as gang.json keeps it; a new one with no file or a bad one.
fn load() -> Gang {
    let mut gang = Gang::default();
    if let Some(Value::Object(saved)) = std::fs::read_to_string(file()).ok().and_then(|text| serde_json::from_str(&text).ok()) {
        if let Err(error) = gang.set(&saved) {
            wbs_log::warn("racks", &format!("gang.json: {error}; the GANGED DELAY starts new"));
        }
    }
    gang
}

/// The id of the engine of channel `channel` (0 … 7).
fn engine_id(channel: usize) -> String {
    format!("M423.{}", 201 + channel)
}

/// The path of gang.json (beside the log).
fn file() -> PathBuf {
    wbs_log::log_path().with_file_name("gang.json")
}

/// Writes the settings to gang.json.
fn save(gang: &Gang) {
    let path = file();
    if let Some(folder) = path.parent() {
        let _ = std::fs::create_dir_all(folder);
    }
    if let Err(error) = std::fs::write(&path, serde_json::to_string_pretty(&Value::Object(gang.settings())).unwrap_or_default()) {
        wbs_log::warn("racks", &format!("could not save {}: {error}", path.display()));
    }
}

/// Gives each engine that exists its total and its BYPASS. Gives whether an engine changed.
fn apply(gang: &Gang) -> bool {
    if !gang.configured {
        return false;
    }
    let mut changed = false;
    for channel in 0..CHANNELS {
        let Some(module) = crate::existing(&engine_id(channel)) else { continue };
        let mut locked = lock(&module);
        let (delay, inserted) = (gang.channel_milliseconds(channel), !gang.bypass[channel]);
        let settings = locked.insert.dsp.settings();
        if (settings["ms1"].as_f64().unwrap_or(0.0) - delay).abs() > 0.00005 || settings["insert"].as_bool() != Some(inserted) {
            if let Err(error) = locked.insert.dsp.set(json!({"ms1": delay, "insert": inserted}).as_object().unwrap_or(&Map::new())) {
                wbs_log::warn("racks", &format!("GANGED DELAY {}: {error}", engine_id(channel)));
                continue;
            }
            changed = true;
        }
    }
    changed
}

/// Reads a number at `pointer` of the GET answer of `path`, from the plugin that owns it (in this process or another).
fn read_number(path: &str, pointer: &str) -> Option<f64> {
    wbs_plugin::route_get(path, "").as_ref().and_then(reply_value)?.pointer(pointer)?.as_f64()
}

/// Gives GET /api/racks/gang.
pub(crate) fn status() -> Value {
    lock(state()).reply()
}

/// Does POST /api/racks/gang and gives the reply of GET.
pub(crate) fn post(fields: &Map<String, Value>) -> Result<Value, String> {
    let mut fields = fields.clone();
    let take = fields.remove("take_av_sync").is_some_and(|value| wbs_values::is_switched_on(&value));
    // read before the lock: the analyzer answers over HTTP (HyperText Transfer Protocol)
    let measured = if take {
        Some(read_number("/api/tsig", "/avana/offset_ms").ok_or("the AV sync analyzer X768 has no measurement")?)
    } else {
        None
    };
    let reply = {
        let mut gang = lock(state());
        gang.set(&fields)?;
        if let Some(offset) = measured {
            gang.take_av_sync(offset);
        }
        apply(&gang);
        save(&gang);
        gang.reply()
    };
    crate::store::save();
    Ok(reply)
}

/// One turn of the thread: when an engine has a source, the followed latencies are read and the engines set.
fn turn() {
    // with no engine at work nothing is asked: a question would start a video function's process for no one
    if !(0..CHANNELS).any(|channel| crate::existing(&engine_id(channel)).is_some_and(|module| !lock(&module).source.is_empty())) {
        return;
    }
    let mut copy = lock(state()).clone();
    if !copy.configured {
        return;
    }
    copy.follow(read_number);
    let changed = {
        let mut gang = lock(state());
        for (named, read) in gang.named.iter_mut().zip(&copy.named) {
            // a POST between the copy and now can have changed what this one follows
            if named.follow == read.follow {
                named.reported_milliseconds = read.reported_milliseconds;
            }
        }
        apply(&gang)
    };
    if changed {
        crate::store::save();
    }
}

/// The parameters of the controller: presets, the protocols and LOGIC set it by them.
fn parameters() -> Vec<Parameter> {
    let read = |parameter: Parameter, key: &str| {
        parameter.read("/api/racks/gang", format!("/{key}")).write("/api/racks/gang", format!(r#"{{"{key}": $v}}"#))
    };
    let number = |key: String, label: String, lowest: f64| {
        read(Parameter::number("racks", format!("racks/gang/{key}"), format!("GANGED DELAY · {label}"), lowest, LONGEST_MILLISECONDS, "ms", 0.01), &key)
    };
    let flag = |key: String, label: String| read(Parameter::boolean("racks", format!("racks/gang/{key}"), format!("GANGED DELAY · {label}")), &key);
    let mut list = vec![number("master_milliseconds".into(), "MASTER".into(), 0.0)];
    for channel in 1..=CHANNELS {
        list.push(number(format!("offset_{channel}_milliseconds"), format!("DELAY {channel} OFFSET"), -LONGEST_MILLISECONDS));
        list.push(flag(format!("bypass_{channel}"), format!("DELAY {channel} BYPASS")));
    }
    for index in 1..=NAMED {
        list.push(number(format!("named_{index}_milliseconds"), format!("ALIGNMENT {index} TIME"), 0.0));
        list.push(flag(format!("named_{index}_engaged"), format!("ALIGNMENT {index}")));
        let key = format!("named_{index}_follow");
        list.push(read(Parameter::options("racks", format!("racks/gang/{key}"), format!("GANGED DELAY · ALIGNMENT {index} FOLLOWS"), &FOLLOW_WORDS), &key));
    }
    list.push(Parameter::action("racks", "racks/gang/take_av_sync", "GANGED DELAY · TAKE AV SYNC").write("/api/racks/gang", r#"{"take_av_sync": true}"#));
    list
}

/// Declares the parameters. Why: plugin.rs calls it at plug time.
pub(crate) fn plug() {
    declare(parameters());
}

/// Starts the thread that follows. Why: plugin.rs calls it when the racks start.
pub(crate) fn start() {
    wbs_plugin::spawn_named("racks-gang", || {
        while !wbs_common::is_shutting_down() {
            std::thread::sleep(TICK);
            turn();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(gang: &mut Gang, fields: Value) -> Result<(), String> {
        gang.set(fields.as_object().unwrap())
    }

    #[test]
    fn channels_follow_the_master_and_the_engaged_named_delays() {
        let mut gang = Gang::default();
        set(&mut gang, json!({"master_milliseconds": 100.0, "named_5_milliseconds": 40.0, "named_5_engaged": true, "offset_1_milliseconds": 12.5, "offset_2_milliseconds": -200.0})).unwrap();
        assert_eq!(gang.common_milliseconds(), 140.0);
        assert_eq!((gang.channel_milliseconds(0), gang.channel_milliseconds(1), gang.channel_milliseconds(2)), (152.5, 0.0, 140.0));
        set(&mut gang, json!({"named_5_engaged": false, "master_milliseconds": 60000.0})).unwrap();
        assert_eq!(gang.channel_milliseconds(0), LONGEST_MILLISECONDS);
    }

    #[test]
    fn a_named_delay_follows_the_reported_latency_and_keeps_it_when_the_function_is_silent() {
        let mut gang = Gang::default();
        set(&mut gang, json!({"master_milliseconds": 10.0})).unwrap();
        let answers = |path: &str, pointer: &str| match (path, pointer) {
            ("/api/vmix", "/chroma/alignment_milliseconds") => Some(80.0),
            ("/api/conditioning", "/frc/alignment_milliseconds") => Some(100.0),
            _ => None,
        };
        gang.follow(answers);
        assert_eq!(gang.common_milliseconds(), 190.0);
        gang.follow(|_, _| None);
        assert_eq!(gang.common_milliseconds(), 190.0, "a missed answer moves nothing");
        set(&mut gang, json!({"named_1_engaged": false, "named_4_follow": "manual", "named_4_milliseconds": 5.0})).unwrap();
        assert_eq!(gang.common_milliseconds(), 15.0, "not engaged adds nothing; manual uses its own time");
        set(&mut gang, json!({"named_4_engaged": false})).unwrap();
        assert_eq!(gang.common_milliseconds(), 10.0);
    }

    #[test]
    fn the_av_sync_offset_moves_the_master_against_it() {
        let mut gang = Gang::default();
        gang.take_av_sync(-42.5);
        assert_eq!(gang.master_milliseconds, 42.5, "audio early: more delay");
        gang.take_av_sync(100.0);
        assert_eq!(gang.master_milliseconds, 0.0, "audio late: less delay, never below 0");
    }

    #[test]
    fn a_bad_value_changes_nothing_and_saved_settings_round_trip() {
        let mut gang = Gang::default();
        for bad in [json!({"master_milliseconds": -1.0}), json!({"offset_9_milliseconds": 1.0}), json!({"named_1_follow": "toaster"}), json!({"master_milliseconds": 5.0, "surprise": 1})] {
            assert!(set(&mut gang, bad.clone()).is_err(), "{bad}");
            assert_eq!(gang, Gang::default(), "{bad}");
        }
        set(&mut gang, json!({"master_milliseconds": 33.3667, "bypass_8": true, "named_2_follow": "manual", "frame_rate": 4})).unwrap();
        let mut again = Gang::default();
        again.set(&gang.settings()).unwrap();
        assert_eq!(again, gang);
    }

    #[test]
    fn every_setting_is_a_parameter() {
        let list = parameters();
        let paths: Vec<&str> = list.iter().map(|parameter| parameter.path.as_str()).collect();
        for key in Gang::default().settings().keys().filter(|key| *key != "frame_rate") {
            assert!(paths.contains(&format!("racks/gang/{key}").as_str()), "{key}");
        }
    }

    /// An engine that exists takes its total, once the controller is set.
    #[test]
    fn the_engines_take_their_totals() {
        let module = crate::module("M423.203").unwrap();
        let before = lock(&module).insert.dsp.settings()["ms1"].clone();
        let mut gang = Gang::default();
        assert!(!apply(&gang), "not configured: no engine is touched");
        assert_eq!(lock(&module).insert.dsp.settings()["ms1"], before);
        set(&mut gang, json!({"master_milliseconds": 250.0, "offset_3_milliseconds": 1.5, "bypass_3": true})).unwrap();
        assert!(apply(&gang));
        let settings = lock(&module).insert.dsp.settings();
        assert_eq!((settings["ms1"].as_f64(), settings["insert"].as_bool()), (Some(251.5), Some(false)));
        assert!(!apply(&gang), "nothing differs the second time");
    }
}
