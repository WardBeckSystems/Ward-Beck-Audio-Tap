// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! M445 A/V automatic changeover: PRIMARY and SECONDARY, probed all the time, one of them on air.
//!
//! Why: XTM (Ward-Beck XTM console) issue XTM.WBSps.ca#269 (business case audit, 2026-12-23): video, audio and ancillary data switch together when the
//! source on air fails. Audio first: the changeover itself is native, between two MXL (Media eXchange Layer) audio
//! flows, into the flow `wbs-changeover-out`; video and ancillary data follow through the VIDEO ROUTER (follow.rs).
//! The model number M445 is a free number of the catalogue.
//!
//! - Conditions, each with ON, HOLD, a threshold where it has one, and a place in the priority list: LOST stream,
//!   SILENCE, FROZEN samples, LOW LEVEL, CLIPPING, PHASE inversion. Silence, clipping and phase are the detectors of
//!   XTM#286 (wbs-fault-detectors).
//! - AUTOMATIC takes the better source; MANUAL takes only on the operator's key. A key take sets MANUAL, so that the
//!   automatic rule does not take it straight back.
//! - Return: automatic (after the return hold), manual, or none (engine.rs `ReturnMode`).
//! - Transition: cut (a 5 milliseconds ramp), fade out then in, or cross-fade.
//! - Video and ancillary data of both sources are probed too (picture.rs): VIDEO LOST, BLACK, VIDEO FROZEN and
//!   ANCILLARY LOST are conditions in the same priority list, after the audio ones.
//! - With a map of the audio groups of the sources (groups.rs, wbs-audio-groups), each group is judged by itself and the
//!   groups of the main programme decide: a dead main programme is found while the description still sounds.
//! - It runs with no page open, and every state is an IS-07 tally under `changeover/`.
//!
//! Files: engine.rs (conditions, selection, gains; no I/O), groups.rs (the groups of a source, each judged by itself), picture.rs (the video and ancillary data probes), worker.rs (the audio
//! thread), clerk.rs (its work with files, flows and tallies, on another thread), follow.rs (the router),
//! plugin.rs (the host and the parameters), this file (the settings, the state and the API).
//!
//! API (Application Programming Interface):
//! - GET /api/changeover (`status`).
//! - POST /api/changeover (`post`): {"take": "primary"|"secondary"} · {"mode": "automatic"|"manual"} ·
//!   {"return": "automatic"|"manual"|"none"} · {"return_hold_s"} · {"transition": "cut"|"fade"|"crossfade"} ·
//!   {"transition_s"} · {"clear_s"} · {"source": "primary"|"secondary", "audio"?, "video"?, "ancillary"?} ·
//!   {"condition": word, "on"?, "hold_s"?, "threshold"?} · {"priority": [six words]} · {"video_destination"} ·
//!   {"ancillary_destination"} · {"groups": a record of wbs-audio-groups | null}

mod clerk;
pub mod engine;
pub mod follow;
pub mod groups;
pub mod picture;
mod plugin;
pub mod worker;

pub use plugin::params;
pub use plugin::plug;

use engine::{Condition, ReturnMode, Rules, Selector, Side, Transition, CONDITIONS, NO_SOURCE};
use serde_json::{json, Map, Value};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// The id of the output flow. Why: the router and the transmitters take the programme from it.
pub const OUTPUT_FLOW: &str = "wbs-changeover-out";
/// The longest HOLD, RETURN HOLD and clear time, seconds.
pub const HOLD_SECONDS: (f64, f64) = (0.0, 120.0);
/// The range of the fade and cross-fade, seconds.
pub const TRANSITION_SECONDS: (f64, f64) = (0.05, 5.0);

/// The flows of one source.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SourceFlows {
    pub audio: String,
    pub video: String,
    pub ancillary: String,
}

/// What the operator sets.
#[derive(Clone, Debug, PartialEq)]
pub struct Configuration {
    pub sources: [SourceFlows; 2],
    pub rules: Rules,
    pub return_mode: ReturnMode,
    pub return_hold_seconds: f64,
    pub transition: Transition,
    pub transition_seconds: f64,
    /// the MXL receivers that take the video and the ancillary data of the source on air ("": none)
    pub video_destination: String,
    pub ancillary_destination: String,
    /// the audio groups of both sources (None: each source is judged as one flow)
    pub groups: Option<wbs_audio_groups::AudioGroups>,
}

impl Default for Configuration {
    fn default() -> Configuration {
        Configuration {
            sources: Default::default(),
            rules: Rules::default(),
            return_mode: ReturnMode::default(),
            return_hold_seconds: 10.0,
            transition: Transition::default(),
            transition_seconds: 0.5,
            video_destination: String::new(),
            ancillary_destination: String::new(),
            groups: None,
        }
    }
}

/// What the worker last saw of one source.
#[derive(Clone, Debug, Default)]
pub struct Seen {
    /// the label of the flow that was opened last (clerk.rs); it counts only while `is_open`
    pub label: String,
    /// the worker reads the flow
    pub is_open: bool,
    /// the flow was looked for, and is not there
    pub is_missing: bool,
    /// 0 while the flow is not open
    pub channels: usize,
    /// the held peak of each channel
    pub peak: Vec<f32>,
    pub faults: [bool; CONDITIONS],
    pub severity: u8,
    /// the conditions of each group of the map, in its order (groups.rs)
    pub groups: [[bool; CONDITIONS]; groups::MOST_GROUPS],
}

/// A take that the worker did by itself.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AutomaticTake {
    pub side: Side,
    pub severity: [u8; 2],
}

/// The one state.
#[derive(Clone, Default)]
pub struct State {
    pub configuration: Configuration,
    pub selector: Selector,
    pub seen: [Seen; 2],
    /// what the picture probes last judged, by source (picture.rs)
    pub pictures: [picture::Judged; 2],
    /// counts each change of the settings of the sources: the worker opens the flows again
    pub revision: u64,
    /// counts each take and each change of a destination: the router follows
    pub take_serial: u64,
    pub follow_error: String,
    /// the width that the output needs (0: not known yet): the clerk makes it (clerk.rs)
    pub wanted_width: usize,
    /// the newest automatic take that is not logged and saved yet: the clerk does it (clerk.rs)
    pub automatic_take: Option<AutomaticTake>,
}

/// Locks the state (read from changeover.json the first time). Why: a poisoned lock must not stop the changeover.
pub fn lock() -> MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(load())).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// The path of changeover.json: beside the Tap log. Why: every Tap setting file is there.
fn save_path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("changeover.json")
}

/// Reads the saved settings and the source on air. Why: a restart must not switch back by itself.
fn load() -> State {
    let mut state = State::default();
    let saved: Value = std::fs::read_to_string(save_path()).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or(Value::Null);
    for request in saved["requests"].as_array().into_iter().flatten().filter_map(Value::as_object) {
        let _ = apply(&mut state, &complete_priority(request.clone()));
    }
    state.selector.active = saved["active"].as_str().and_then(Side::from_word).unwrap_or_default();
    state.selector.automatic = saved["mode"] == "automatic";
    state.take_serial = 0;
    state
}

/// Puts the conditions that a saved priority list does not name after it. Why: a file written before a condition was
/// added keeps the operator's order.
fn complete_priority(mut request: Map<String, Value>) -> Map<String, Value> {
    if let Some(words) = request.get_mut("priority").and_then(Value::as_array_mut) {
        for condition in Condition::ALL {
            let word = json!(condition.word());
            if !words.contains(&word) {
                words.push(word);
            }
        }
    }
    request
}

/// The settings as the POST requests that set them. Why: the file is read back by the same checks as the API.
fn requests(configuration: &Configuration) -> Vec<Value> {
    let rules = &configuration.rules;
    let mut list = vec![
        json!({"return": configuration.return_mode.word()}),
        json!({"return_hold_s": configuration.return_hold_seconds}),
        json!({"transition": configuration.transition.word()}),
        json!({"transition_s": configuration.transition_seconds}),
        json!({"clear_s": rules.clear_seconds}),
        json!({"priority": rules.priority.map(Condition::word)}),
        json!({"video_destination": configuration.video_destination}),
        json!({"ancillary_destination": configuration.ancillary_destination}),
        json!({"groups": groups_record(configuration)}),
    ];
    for (side, flows) in Side::BOTH.into_iter().zip(&configuration.sources) {
        list.push(json!({"source": side.word(), "audio": flows.audio, "video": flows.video, "ancillary": flows.ancillary}));
    }
    for condition in Condition::ALL {
        let rule = rules.rule(condition);
        let mut request = json!({"condition": condition.word(), "on": rule.on, "hold_s": rule.hold_seconds});
        if condition.threshold_range().is_some() {
            request["threshold"] = json!(rule.threshold);
        }
        list.push(request);
    }
    list
}

/// Writes changeover.json. Why: `load` reads it; a write error is logged and the changeover runs on.
///
/// The file is written after the state is let go: the audio thread waits for that lock. One save at a time, so the
/// newest settings are the last in the file.
pub(crate) fn save() {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _alone = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let (configuration, selector) = {
        let state = lock();
        (state.configuration.clone(), state.selector.clone())
    };
    let saved = json!({"requests": requests(&configuration), "active": selector.active.word(), "mode": mode_word(&selector)});
    if let Err(error) = std::fs::write(save_path(), saved.to_string()) {
        wbs_log::warn("changeover", &format!("changeover.json not written: {error}"));
    }
}

fn mode_word(selector: &Selector) -> &'static str {
    if selector.automatic { "automatic" } else { "manual" }
}

/// Gives a number of the request inside `range`.
fn number(value: &Value, key: &str, (lowest, highest): (f64, f64)) -> Result<f64, String> {
    value.as_f64().filter(|number| number.is_finite()).map(|number| number.clamp(lowest, highest)).ok_or(format!("{key} is a number"))
}

fn text<'value>(value: &'value Value, key: &str) -> Result<&'value str, String> {
    value.as_str().ok_or(format!("{key} is a text"))
}

/// Gives a flow id of the request: "" is none. The changeover's own output is refused: that would be a loop.
fn flow_id(value: &Value, key: &str) -> Result<String, String> {
    let id = text(value, key)?.trim().trim_start_matches("mxl:");
    if id == OUTPUT_FLOW {
        return Err("the changeover output cannot be its own input".into());
    }
    Ok(id.to_string())
}

/// Gives the map of the groups as its record (null: none).
fn groups_record(configuration: &Configuration) -> Value {
    let written = configuration.groups.as_ref().and_then(|map| map.write().ok());
    written.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or(Value::Null)
}

/// Reads the map of the groups of a request: null is none. A record that is not valid is refused with its reason.
fn groups_of(value: &Value) -> Result<Option<wbs_audio_groups::AudioGroups>, String> {
    if value.is_null() {
        return Ok(None);
    }
    wbs_audio_groups::AudioGroups::read(&value.to_string()).map(Some).map_err(|refusal| format!("groups: {refusal}"))
}

/// Gives the settings with the map of the groups of the request, when it has the key `groups`.
fn with_groups(mut configuration: Configuration, request: &Map<String, Value>) -> Result<Configuration, String> {
    if let Some(value) = request.get("groups") {
        configuration.groups = groups_of(value)?;
    }
    Ok(configuration)
}

/// Changes the state by one request. Nothing changes when a part of the request is wrong.
fn apply(state: &mut State, request: &Map<String, Value>) -> Result<(), String> {
    let mut configuration = with_groups(state.configuration.clone(), request)?;
    let (mut take, mut automatic) = (None, None);
    for (key, value) in request {
        match key.as_str() {
            "take" => take = Some(Side::from_word(text(value, key)?).ok_or("take is primary or secondary")?),
            "mode" => {
                automatic = Some(match text(value, key)? {
                    "automatic" => true,
                    "manual" => false,
                    _ => return Err("mode is automatic or manual".into()),
                })
            }
            // {"automatic": true|false}: the AUTO key
            "automatic" => automatic = Some(value.as_bool().ok_or("automatic is true or false")?),
            "return" => configuration.return_mode = ReturnMode::from_word(text(value, key)?).ok_or("return is automatic, manual or none")?,
            "return_hold_s" => configuration.return_hold_seconds = number(value, key, HOLD_SECONDS)?,
            "transition" => configuration.transition = Transition::from_word(text(value, key)?).ok_or("transition is cut, fade or crossfade")?,
            "transition_s" => configuration.transition_seconds = number(value, key, TRANSITION_SECONDS)?,
            "clear_s" => configuration.rules.clear_seconds = number(value, key, HOLD_SECONDS)?,
            "video_destination" => configuration.video_destination = text(value, key)?.trim().to_string(),
            "ancillary_destination" => configuration.ancillary_destination = text(value, key)?.trim().to_string(),
            "priority" => {
                let words = value.as_array().ok_or("priority is a list of every condition")?;
                let list: Vec<Condition> = words.iter().filter_map(|word| word.as_str().and_then(Condition::from_word)).collect();
                if words.len() != CONDITIONS || Condition::ALL.iter().any(|condition| !list.contains(condition)) {
                    return Err("priority names each condition once".into());
                }
                configuration.rules.priority.copy_from_slice(&list);
            }
            "source" => {
                let side = Side::from_word(text(value, key)?).ok_or("source is primary or secondary")?;
                let flows = &mut configuration.sources[side as usize];
                for (name, slot) in [("audio", &mut flows.audio), ("video", &mut flows.video), ("ancillary", &mut flows.ancillary)] {
                    if let Some(value) = request.get(name) {
                        *slot = flow_id(value, name)?;
                    }
                }
            }
            "condition" => {
                let condition = Condition::from_word(text(value, key)?).ok_or("unknown condition")?;
                let rule = &mut configuration.rules.each[condition as usize];
                if let Some(value) = request.get("on") {
                    rule.on = value.as_bool().ok_or("on is true or false")?;
                }
                if let Some(value) = request.get("hold_s") {
                    rule.hold_seconds = number(value, "hold_s", HOLD_SECONDS)?;
                }
                if let Some(value) = request.get("threshold") {
                    let (lowest, highest, _) = condition.threshold_range().ok_or("this condition has no threshold")?;
                    rule.threshold = number(value, "threshold", (lowest, highest))?;
                }
            }
            "audio" | "video" | "ancillary" | "on" | "hold_s" | "threshold" | "groups" => {}
            other => return Err(format!("unknown setting {other}")),
        }
    }
    let destinations_changed = configuration.video_destination != state.configuration.video_destination || configuration.ancillary_destination != state.configuration.ancillary_destination;
    let followed_changed = (0..2).any(|side| (&configuration.sources[side].video, &configuration.sources[side].ancillary) != (&state.configuration.sources[side].video, &state.configuration.sources[side].ancillary));
    if configuration.sources != state.configuration.sources {
        state.revision += 1;
    }
    state.configuration = configuration;
    if let Some(on) = automatic {
        state.selector.automatic = on;
    }
    if let Some(side) = take {
        // A key take is the operator's: the automatic rule must not take it back.
        state.selector.automatic = false;
        state.selector.active = side;
        state.selector.return_ready = false;
    }
    if take.is_some() || destinations_changed || followed_changed {
        state.take_serial += 1;
    }
    Ok(())
}

/// Handles POST /api/changeover. Gives the new GET.
///
/// Why: the face, the IS-12 parameters and LOGIC all set the changeover through it.
pub fn post(request: &Map<String, Value>) -> Result<Value, String> {
    let active;
    {
        let mut state = lock();
        apply(&mut state, request)?;
        active = state.selector.active;
    }
    if request.contains_key("take") {
        wbs_log::information("changeover", &format!("the operator takes {}", active.word()));
    }
    save();
    clerk::publish();
    Ok(status())
}

/// The level of a linear peak in dBFS, rounded to 0.1 (−120 at silence: JSON (JavaScript Object Notation) has no minus infinity).
fn decibels(peak: f32) -> f64 {
    if peak > 1e-6 { ((200.0 * f64::from(peak).log10()).round()) / 10.0 } else { -120.0 }
}

/// How long the list of flows is kept. Why: a look at the facts of each flow at each GET costs a core's share (Tap#38).
const FLOWS_KEEP: Duration = Duration::from_secs(5);

/// The audio, video and data flows for the face's lists: (audio flows of this engine).
fn flows() -> std::sync::Arc<Vec<Value>> {
    type Kept = Option<(Instant, std::sync::Arc<Vec<Value>>)>;
    static KEPT: Mutex<Kept> = Mutex::new(None);
    let mut kept = KEPT.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some((_, list)) = kept.as_ref().filter(|(taken, _)| taken.elapsed() < FLOWS_KEEP) {
        return list.clone();
    }
    let mxl = wbs_plugin::services::mxl();
    let list = std::sync::Arc::new(
        mxl.flow_ids()
            .into_iter()
            .filter(|id| id != OUTPUT_FLOW)
            .filter_map(|id| mxl.flow_information(&id))
            .map(|flow| json!({"id": flow.flow_id, "label": flow.label, "channels": flow.channel_count}))
            .collect::<Vec<_>>(),
    );
    *kept = Some((Instant::now(), list.clone()));
    list
}

/// Gives every error of the state as one line ("" none): the audio flows, then the picture probes.
fn errors_of(state: &State) -> String {
    let audio = Side::BOTH.into_iter().map(|side| {
        let (flow, seen) = (&state.configuration.sources[side as usize].audio, &state.seen[side as usize]);
        let is_missing = !flow.is_empty() && !seen.is_open && seen.is_missing;
        if is_missing { format!("{}: {flow} not open (48 kHz audio only)", side.word().to_uppercase()) } else { String::new() }
    });
    audio.chain(state.pictures.iter().map(|judged| judged.error.clone())).filter(|error| !error.is_empty()).collect::<Vec<_>>().join("; ")
}

/// Gives each group of the map as one source has it: its short name, its channels, whether it decides, and its
/// conditions of the audio.
fn groups_of_source(configuration: &Configuration, seen: &Seen) -> Vec<Value> {
    let Some(map) = &configuration.groups else { return Vec::new() };
    let spans = groups::Spans::of(Some(map));
    let each = map.groups.iter().zip(spans.list()).zip(&seen.groups);
    each.map(|((group, span), faults)| {
        let faults: Map<String, Value> = Condition::ALL.into_iter().take(engine::AUDIO_CONDITIONS).map(|condition| (condition.word().to_string(), json!(faults[condition as usize]))).collect();
        json!({"name": group.short_name(), "first_channel": group.first_channel, "channel_count": group.channel_count, "decides": span.decides, "faults": faults})
    })
    .collect()
}

/// Gives GET /api/changeover. Why: the face draws from it; the parameters read their values in it.
pub fn status() -> Value {
    let flows = flows();
    // A copy: the audio thread waits for this lock, and the text takes a while.
    let state = lock().clone();
    let configuration = &state.configuration;
    let sources: Map<String, Value> = Side::BOTH
        .into_iter()
        .map(|side| {
            let (flows, seen) = (&configuration.sources[side as usize], &state.seen[side as usize]);
            let faults: Map<String, Value> = Condition::ALL.into_iter().map(|condition| (condition.word().to_string(), json!(seen.faults[condition as usize]))).collect();
            let value = json!({
                "audio": flows.audio, "video": flows.video, "ancillary": flows.ancillary,
                "label": if seen.is_open { seen.label.as_str() } else { "" }, "channels": seen.channels,
                "luma": state.pictures[side as usize].luma_percent,
                "dbfs": seen.peak.iter().map(|&peak| decibels(peak)).collect::<Vec<_>>(),
                "groups": groups_of_source(configuration, seen),
                "faults": faults, "severity": seen.severity, "assigned": !flows.audio.is_empty(),
                "healthy": seen.severity == 0 && seen.severity != NO_SOURCE && !flows.audio.is_empty(),
            });
            (side.word().to_string(), value)
        })
        .collect();
    let conditions: Map<String, Value> = Condition::ALL
        .into_iter()
        .map(|condition| {
            let rule = configuration.rules.rule(condition);
            let mut value = json!({"on": rule.on, "hold_s": rule.hold_seconds});
            if condition.threshold_range().is_some() {
                value["threshold"] = json!(rule.threshold);
            }
            (condition.word().to_string(), value)
        })
        .collect();
    json!({
        "sources": sources, "conditions": conditions,
        "priority": configuration.rules.priority.map(Condition::word), "clear_s": configuration.rules.clear_seconds,
        "active": state.selector.active.word(), "mode": mode_word(&state.selector), "automatic": state.selector.automatic,
        "on_secondary": state.selector.active == Side::Secondary,
        "return": configuration.return_mode.word(), "return_hold_s": configuration.return_hold_seconds, "return_ready": state.selector.return_ready,
        "transition": configuration.transition.word(), "transition_s": configuration.transition_seconds,
        "video_destination": configuration.video_destination, "ancillary_destination": configuration.ancillary_destination,
        "groups": groups_record(configuration),
        "output": OUTPUT_FLOW, "follow_error": state.follow_error,
        "error": errors_of(&state), "flows": *flows,
    })
}

/// Gives the signal-path step of the output flow (`wbs_plugin::path`): the audio flow of the source on air, and how the
/// changeover takes it. Why: the SDP (Session Description Protocol) contract (host/tests/sdp_paths.rs): the AES67
/// transmitters and the signal map follow the programme back through the changeover, and follow each take.
pub(crate) fn hop(flow: &str) -> Option<wbs_plugin::path::Hop> {
    // Another flow is answered without the lock: every lookup of the Tap asks here.
    if flow != OUTPUT_FLOW {
        return None;
    }
    hop_in(&lock(), flow)
}

/// Gives the hop of `flow` in one state. Why: `hop` asks the one state; the test gives its own.
fn hop_in(state: &State, flow: &str) -> Option<wbs_plugin::path::Hop> {
    use wbs_plugin::path::Hop;
    if flow != OUTPUT_FLOW {
        return None;
    }
    let side = state.selector.active;
    let source = &state.configuration.sources[side as usize].audio;
    if source.is_empty() {
        return Some(Hop::new().idle());
    }
    Some(
        Hop::new()
            .flow(source.clone())
            .step(format!("M445 CHANGEOVER: {} on air, {} take, {} transition", side.word().to_uppercase(), mode_word(&state.selector), state.configuration.transition.word()))
            .control("/api/changeover"),
    )
}

/// One test at a time uses the one state.
#[cfg(test)]
pub(crate) static TEST_STATE: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;
    use wbs_plugin::path::Input;

    fn object(value: Value) -> Map<String, Value> {
        value.as_object().unwrap().clone()
    }

    #[test]
    fn a_wrong_request_changes_nothing() {
        let mut state = State::default();
        for wrong in [json!({"take": "both"}), json!({"transition_s": 1, "return": "never"}), json!({"priority": ["lost"]}), json!({"source": "primary", "audio": OUTPUT_FLOW}), json!({"condition": "lost", "threshold": -3}), json!({"mystery": 1})] {
            assert!(apply(&mut state, &object(wrong.clone())).is_err(), "{wrong}");
        }
        assert_eq!(state.configuration, Configuration::default());
        assert_eq!((state.revision, state.take_serial), (0, 0));
    }

    #[test]
    fn a_key_take_sets_manual_and_the_saved_requests_give_the_settings_back() {
        let mut state = State::default();
        apply(&mut state, &object(json!({"mode": "automatic"}))).unwrap();
        apply(&mut state, &object(json!({"take": "secondary"}))).unwrap();
        assert!(!state.selector.automatic && state.selector.active == Side::Secondary && state.take_serial == 1);
        apply(&mut state, &object(json!({"source": "primary", "audio": "mxl:one", "video": "two"}))).unwrap();
        apply(&mut state, &object(json!({"condition": "low_level", "on": true, "hold_s": 4, "threshold": -30}))).unwrap();
        let older = json!({"priority": ["phase", "lost", "silence", "frozen", "low_level", "clipping"]});
        assert!(apply(&mut state, &object(older.clone())).is_err(), "the API takes only a full list");
        apply(&mut state, &complete_priority(object(older))).unwrap();
        assert_eq!(state.configuration.rules.priority[0], Condition::Phase);
        assert_eq!(state.configuration.rules.priority[6..], Condition::ALL[6..]);
        apply(&mut state, &object(json!({"return": "automatic"}))).unwrap();
        let mut again = State::default();
        for request in requests(&state.configuration) {
            apply(&mut again, &object(request)).unwrap();
        }
        assert_eq!(again.configuration, state.configuration);
        assert_eq!(again.configuration.sources[0].audio, "one");
    }

    /// The SDP (Session Description Protocol) contract (host/tests/sdp_paths.rs): the path of the output follows the
    /// source put on the side on air, the take to the other side, and the source taken off.
    #[test]
    fn the_path_follows_what_is_added_and_taken() {
        let mut state = State::default();
        assert_eq!(hop_in(&state, "not-the-changeover"), None);
        assert_eq!(hop_in(&state, OUTPUT_FLOW), Some(wbs_plugin::path::Hop::new().idle()));
        apply(&mut state, &object(json!({"source": "primary", "audio": "mxl:one"}))).unwrap();
        apply(&mut state, &object(json!({"source": "secondary", "audio": "two"}))).unwrap();
        let primary = hop_in(&state, OUTPUT_FLOW).unwrap();
        assert_eq!(primary.inputs, vec![Input::Flow("one".into())]);
        assert!(primary.steps[0].contains("PRIMARY on air"), "{:?}", primary.steps);
        apply(&mut state, &object(json!({"take": "secondary"}))).unwrap();
        let secondary = hop_in(&state, OUTPUT_FLOW).unwrap();
        assert_eq!(secondary.inputs, vec![Input::Flow("two".into())]);
        assert!(secondary.steps[0].contains("SECONDARY on air, manual take"), "{:?}", secondary.steps);
        apply(&mut state, &object(json!({"source": "secondary", "audio": ""}))).unwrap();
        assert!(hop_in(&state, OUTPUT_FLOW).unwrap().inputs.is_empty(), "taken: no input");
    }
}
