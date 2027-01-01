// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The VISION MIXER (MXL (Media eXchange Layer) VIDEO ▸ VISION MIXER BUCKET, XTM.WBSps.ca#195): the production switcher as keys and levers.
//!
//! Why: the MXL VIDEO set (#185) gives the console video control; this bucket drives the FlowXer vision mixer
//! (github.com/firesh0ot/FlowXer) over its HTTP (HyperText Transfer Protocol) API (Application Programming Interface) only. The face is control only: no picture.
//!
//! Modules (each control an IS-12 parameter, plugin.rs; each source's `PGM` / `PVW` an IS-07 tally):
//!   X730 `PGM / PST BUSES`         two rows of source keys, SHIFT pages over the 64 inputs and M/E 2-4
//!   X731 M/E TRANSITION      CUT, AUTO, T-bar, RATE, MIX / WIPE / STING, PATTERN ring, REV, FLIP, NEXT BKGD / KEY 1-4
//!   X732 KEYERS              KEY 1-4 ON / TIE, MODE, FILL ring, CLIP, GAIN
//!   X733 DSK                 DSK (Downstream Keyer) 1-2 CUT / AUTO / TIE, RATE, FILL
//!   X734 `AUX BUSES`             64 auxiliary buses shown six at a time, a source ring each, each a plain IS-05 route
//!   X744 VIDEO FOLLOW        the crosspoint table of audio-follows-video (video_follow.rs)
//!   X759 DVE                 the box of each keyer (Digital Video Effects): on, position, size, fly, presets
//!   X735 ME PRESETS / MACROS 8 presets (STORE / recall = FlowXer snapshots 1-8), MACRO `REC` / PLAY, SCENE ring (21-28)
//!   X736 STILLS / CLIPS      STILL 1-2 / CLIP 1-2 ring, PLAY / STOP / LOOP / CUE
//!   X737 AUDIO FOLLOW        8 GPI (General Purpose Interface) lamps, one per announcer turret, SOURCE / THRESHOLD /
//!                            ATTACK / RELEASE / HOLD-OFF and the SET A / SET B cameras of each, SET A / SET B,
//!                            AUTO-FOLLOW, CUT / AUTO, WIDE (follow.rs, follow_thread.rs; XTM.WBSps.ca#225, #226).
//!                            The FlowXer link settings sit under the X731's bottom screw.
//!
//!   X743 CHROMA KEYER        KEY 1-4, hue, range, softness, spill, garbage matte, PICK, on the outside keyer, a
//!                            CasparCG server (chroma.rs, chroma_thread.rs; XTM.WBSps.ca#271)
//!
//! MIX EFFECTS (XTM.WBSps.ca#270): four, FlowXer's panels me-1 … me-4. The panel is delegated to one
//! ({"delegate": n}); any body may name {"me": n} and work there without moving the panel. Sources 65-67 are the
//! programmes of M/E 2-4 (re-entry); an M/E takes only a higher one.
//!
//! API:
//! ```text
//! GET  /api/vmix         the whole state (`status`).
//! POST /api/vmix         one body of keys (engine.rs `apply`), {"macro": m, "record"|"play"|"clear": true},
//!                          {"link": {"base", "token", "enabled"}}, the AUDIO FOLLOW's keys (follow.rs `apply`:
//!                          {"gpi": n, "source" | "threshold_db" | "attack_ms" | "release_ms" | "hold_off_s" |
//!                          "camera_a" | "camera_b" | "preset"}, {"auto_follow", "follow_set", "follow_take", "wide",
//!                          "wide_after_s"}). The reply is the new GET (the follow under "follow").
//! GET  /api/vmix/tally   what is on air, for the PTZ (Pan-Tilt-Zoom) CAMERA SELECT lamps, the POOL MANAGER and the TALLY bucket:
//!                          `{online, pgm: {n, id, name}, pvw: {n, id, name}, program: [n], preview: [n], in_transition}`.
//!   The same as IS-07 tallies, readable in any process with `wbs_tally::value`:
//!     vmix/src/<n>/program  (boolean)   vmix/src/<n>/preview (boolean)   vmix/src/<n>/name (string), n = 1 … 28
//!     the two bus tallies `vmix/pgm`, `vmix/pvw` (number: the source on each bus)
//!     vmix/program/wbs-coms-mic<n> (boolean: a camera of turret n's announcer is on air; COMS lights its M755)
//!     vmix/gpi/<n>/on (boolean: announcer n talks)   vmix/gpi/<n>/program (boolean: a camera of GPI n is on air), n = 1 … 8
//! ```
//!
//!
//! VIDEO FOLLOW (audio follows the picture, XTM.WBSps.ca#270; video_follow.rs): the table is under "video_follow" in
//! GET, and POST /api/vmix {"video_follow": {…}} sets it (`Table::apply`). Off until {"enabled": true}.
//!
//! CHROMA KEYER (XTM.WBSps.ca#271): under "chroma" in GET, and POST /api/vmix {"chroma": {…}} sets it
//! (`Chroma::apply`). Off until {"chroma": {"link": {"enabled": true}}}.
//!
//! Files: chroma.rs (that keyer's settings and lines, no I/O), chroma_thread.rs (its link and read back), video_follow.rs (that table, no I/O), video_follow_thread.rs (it sets the faders), engine.rs (the keys, no I/O), flowxer.rs (the HTTP client), store.rs (vmix.json), plugin.rs (the host),
//! follow.rs (the AUDIO FOLLOW, no I/O), follow_thread.rs (its detectors, its actions, the STATEBASE).

mod chroma;
mod chroma_thread;
mod engine;
pub mod follow;
pub mod follow_thread;
mod flowxer;
mod plugin;
mod store;
pub mod video_follow;
pub mod video_follow_thread;

pub use engine::{SOURCES, INPUTS, LIVE, MEDIA, MIX_EFFECTS, KEYERS, DSKS, AUXES, PRESETS, MACROS, SCENES, PATTERNS, KEY_MODES, BOX_PRESETS};
pub use plugin::plug;

use engine::Vmix;
use flowxer::Link;
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// The shared state: the mixer, the link and what the link last said.
struct State {
    mixer: Vmix,
    link: Link,
    /// FlowXer answered the last request or poll
    online: bool,
    /// the last error from FlowXer or an IS-05 receiver ("" none)
    error: String,
    /// when the macro being recorded last got a step
    recorded_at: Option<Instant>,
    /// the AUDIO FOLLOW (X737): the GPIs of the announcers and the cameras they cut to
    follow: follow::AudioFollow,
    /// how many keys have changed the mixer, and how many of their requests are still on the way
    keys_sent: u64,
    keys_on_the_way: u32,
    /// the AUTO now running, for the VIDEO FOLLOW
    auto_fade: Option<AutoFade>,
    /// what the outside chroma keyer last said
    chroma: chroma_thread::Readback,
}

/// An AUTO transition as the VIDEO FOLLOW hears it: its end, its length and the picture it ends in.
struct AutoFade {
    until: Instant,
    seconds: f64,
    shares: Vec<f64>,
}

/// The one state, loaded from vmix.json on first use. Why: the API, the poll and the tallies share it.
fn lock() -> MutexGuard<'static, State> {
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    STATE.get_or_init(|| {
        let (mixer, link, follow) = store::load();
        Mutex::new(State { mixer, link, online: false, error: String::new(), recorded_at: None, follow, keys_sent: 0, keys_on_the_way: 0, auto_fade: None, chroma: Default::default() })
    })
    .lock()
    .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// GET /api/vmix: everything the face draws. Why: the face polls it; the parameters read their values in it.
pub fn status() -> Value {
    let state = lock();
    reply(&state)
}

fn reply(state: &State) -> Value {
    let mixer = &state.mixer;
    let (on_program, on_preview) = (mixer.program(), mixer.preview());
    let progress = if mixer.trans.from_top { mixer.trans.lever } else { 1.0 - mixer.trans.lever };
    let key = |keyer: &engine::Keyer, number: usize| json!({"n": number, "on": keyer.on, "tie": keyer.tie, "mode": KEY_MODES[keyer.mode], "fill": keyer.fill, "clip": keyer.clip, "gain": keyer.gain, "rate": keyer.rate,
        "box": {"on": keyer.box_on, "x": keyer.box_horizontal, "y": keyer.box_vertical, "size": keyer.box_size}, "fly": keyer.fly});
    let on_air_effects = shown_mix_effects(mixer);
    json!({
        "online": state.online, "error": state.error, "enabled": state.link.enabled, "base": state.link.base, "token_set": !state.link.token.is_empty(),
        "panel": mixer.panel, "fps": mixer.fps,
        "me": mixer.mix_effect + 1, "inputs": INPUTS, "box_presets": BOX_PRESETS,
        "mix_effects": (0..MIX_EFFECTS).map(|index| { let bank = mixer.bank(index); json!({"n": index + 1, "pgm": bank.program_source, "pvw": bank.preview_source, "on_air": on_air_effects[index], "in_transition": bank.trans.lever > 0.0 && bank.trans.lever < 1.0}) }).collect::<Vec<_>>(),
        "sources": mixer.sources.iter().enumerate().map(|(index, source)| json!({"n": index + 1, "id": source.id, "name": source.name, "sender": source.sender,
            "program": on_program.contains(&(index + 1)), "preview": on_preview.contains(&(index + 1))})).collect::<Vec<_>>(),
        "pgm": mixer.program_source, "pvw": mixer.preview_source,
        "trans": {"kind": mixer.trans.kind.name(), "rate": mixer.trans.rate, "pattern": mixer.trans.pattern, "reverse": mixer.trans.reverse,
            "flip_flop": mixer.trans.flip_flop, "bkgd": mixer.trans.bkgd, "lever": mixer.trans.lever, "from_top": mixer.trans.from_top, "progress": progress},
        "keyers": mixer.keyers.iter().enumerate().map(|(index, keyer)| key(keyer, index + 1)).collect::<Vec<_>>(),
        "dsks": mixer.dsks.iter().enumerate().map(|(index, keyer)| key(keyer, index + 1)).collect::<Vec<_>>(),
        "auxes": mixer.auxes.iter().enumerate().map(|(index, auxiliary)| json!({"n": index + 1, "name": auxiliary.name, "receiver": auxiliary.receiver, "source": auxiliary.source,
            "routed": !auxiliary.receiver.is_empty() && auxiliary.source > 0 && !mixer.sources[auxiliary.source - 1].sender.is_empty()})).collect::<Vec<_>>(),
        "store": mixer.store, "last_preset": mixer.last_preset,
        "presets": mixer.presets.iter().enumerate().map(|(index, preset)| json!({"n": index + 1, "stored": preset.is_some()})).collect::<Vec<_>>(),
        "scene": mixer.scene, "scenes": SCENES,
        "macros": mixer.macros.iter().enumerate().map(|(index, recorded)| json!({"n": index + 1, "steps": recorded.steps.len()})).collect::<Vec<_>>(),
        "recording": mixer.recording, "playing": mixer.playing,
        "player": mixer.player,
        "players": mixer.players.iter().enumerate().map(|(index, player)| json!({"n": index + 1, "source": LIVE + index + 1, "name": mixer.sources[LIVE + index].name, "playing": player.playing, "looped": player.looped})).collect::<Vec<_>>(),
        "patterns": PATTERNS.iter().map(|(code, name)| json!([code, name])).collect::<Vec<_>>(),
        "follow": state.follow.json(),
        "video_follow": mixer.video_follow.json(),
        "chroma": chroma_reply(state),
    })
}

/// Gives which M/Es are in the programme: M/E 1, and each one a shown M/E takes again. Why: the M/E keys' red lamps.
fn shown_mix_effects(mixer: &Vmix) -> [bool; MIX_EFFECTS] {
    let on_program = mixer.program();
    std::array::from_fn(|index| index == 0 || on_program.contains(&(INPUTS + index)))
}

/// The CHROMA KEYER for GET: its settings and what the outside keyer last said.
fn chroma_reply(state: &State) -> Value {
    let chroma = &state.mixer.chroma;
    let mut reply = chroma.json();
    reply["online"] = json!(chroma.enabled && state.chroma.online);
    reply["error"] = json!(state.chroma.error);
    reply["alignment_milliseconds"] = json!(state.chroma.alignment_milliseconds(chroma));
    for index in 0..KEYERS {
        reply["keyers"][index]["confirmed"] = json!(state.chroma.confirms(chroma, index));
    }
    reply
}

/// GET /api/vmix/tally: what is on air, short. Why: the PTZ (Pan-Tilt-Zoom) CAMERA SELECT lamps, the POOL MANAGER and TALLY read it.
pub fn tally_status() -> Value {
    let state = lock();
    let mixer = &state.mixer;
    // the buses of M/E 1, the programme, whichever M/E the panel is on
    let programme = mixer.bank(0);
    let one = |number: usize| if number == 0 { Value::Null } else { json!({"n": number, "id": mixer.sources[number - 1].id, "name": mixer.sources[number - 1].name}) };
    json!({
        "online": state.online, "pgm": one(programme.program_source), "pvw": one(programme.preview_source), "program": mixer.program(), "preview": mixer.preview(),
        "in_transition": programme.trans.lever > 0.0 && programme.trans.lever < 1.0,
    })
}

/// Puts programme / preview of each source, its name and the two buses into the tally store (IS-07). `set` sends only changes.
///
/// Why: the TALLY bucket, the PTZ lamps and any IS-07 listener read who is on air without asking this process.
fn publish(mixer: &Vmix) {
    let (on_program, on_preview) = (mixer.program(), mixer.preview());
    for (index, source) in mixer.sources.iter().enumerate() {
        let number = index + 1;
        wbs_tally::set(&format!("vmix/src/{number}/program"), &format!("VISION MIXER · {} · PGM", source.name), "VISION MIXER", json!(on_program.contains(&number)), "tap");
        wbs_tally::set(&format!("vmix/src/{number}/preview"), &format!("VISION MIXER · {} · PVW", source.name), "VISION MIXER", json!(on_preview.contains(&number)), "tap");
        wbs_tally::set(&format!("vmix/src/{number}/name"), &format!("VISION MIXER · SOURCE {number} · NAME"), "VISION MIXER", json!(source.name), "tap");
    }
    let programme = mixer.bank(0);
    wbs_tally::set("vmix/pgm", "VISION MIXER · PGM", "VISION MIXER", json!(programme.program_source), "tap");
    wbs_tally::set("vmix/pvw", "VISION MIXER · PVW", "VISION MIXER", json!(programme.preview_source), "tap");
}

/// Sends requests to FlowXer (or an IS-05 receiver) and keeps the outcome. Called without the lock.
fn send_all(link: &Link, requests: &[engine::Request]) -> (bool, String) {
    let mut failure = String::new();
    let mut flowxer_ok = None;
    for request in requests {
        match flowxer::send(link, request) {
            Ok(_) => {
                if matches!(request.to, engine::To::Flowxer(_)) {
                    flowxer_ok = Some(true);
                }
            }
            Err(error) => {
                wbs_log::log_limited(wbs_log::Level::Warn, "vmix", "send", Duration::from_secs(10), &format!("{} {}: {error}", request.method, flowxer::url(link, &request.to)));
                if matches!(request.to, engine::To::Flowxer(_)) {
                    flowxer_ok = Some(false);
                }
                failure = error;
            }
        }
    }
    (flowxer_ok.unwrap_or(true), failure)
}

/// POST /api/vmix. Why: each key of the face, each parameter, each macro step comes here.
pub fn post(keys: &Map<String, Value>) -> Result<Value, String> {
    post_from(keys, false)
}

/// Applies a body; `from_macro`: a macro's own step (it is not recorded again).
fn post_from(keys: &Map<String, Value>, from_macro: bool) -> Result<Value, String> {
    // the macro keys and the link are the Tap's own; they send nothing to the mixer
    if let Some(macro_value) = keys.get("macro") {
        return macro_key(macro_value, keys);
    }
    // the AUDIO FOLLOW's settings are the Tap's own too
    if follow::AudioFollow::is_follow_body(keys) {
        let mut state = lock();
        if state.follow.apply(keys)? {
            store::save(&state.mixer, &state.link, &state.follow);
            follow_thread::save_statebase(&state.follow);
            follow_thread::publish(&state.follow);
        }
        return Ok(reply(&state));
    }
    if let Some(link_keys) = keys.get("link").and_then(Value::as_object) {
        let mut state = lock();
        if let Some(base) = link_keys.get("base").and_then(Value::as_str) {
            if !base.starts_with("http://") {
                return Err("link.base: http://host:port/api/v1".into());
            }
            state.link.set_base(base.trim_end_matches('/'));
        }
        if let Some(token) = link_keys.get("token").and_then(Value::as_str) {
            state.link.token = token.into();
        }
        if let Some(enabled) = link_keys.get("enabled").and_then(Value::as_bool) {
            state.link.enabled = enabled;
        }
        state.online = false;
        store::save(&state.mixer, &state.link, &state.follow);
        return Ok(reply(&state));
    }
    let (requests, link) = {
        let mut state = lock();
        let requests = state.mixer.apply(keys)?;
        // RECORD: every body that drives the mixer, with the time since the step before (the first at 0)
        if state.mixer.recording > 0 && !from_macro && (!requests.is_empty() || keys.contains_key("chroma")) {
            let now = Instant::now();
            let waited = state.recorded_at.map_or(0, |before| now.duration_since(before).as_millis() as u64);
            state.recorded_at = Some(now);
            let recording = state.mixer.recording;
            if state.mixer.macros[recording - 1].steps.len() < engine::MACRO_STEPS {
                // the step keeps its M/E, wherever the panel is when it plays
                let mut step = keys.clone();
                if !step.contains_key("delegate") {
                    let number = state.mixer.mix_effect + 1;
                    step.entry("me").or_insert_with(|| json!(number));
                }
                let step = Value::Object(step);
                if step.to_string().len() <= LONGEST_STEP {
                    state.mixer.macros[recording - 1].steps.push((waited, step));
                }
            }
        }
        // the VIDEO FOLLOW's fade: an AUTO sets it, any other change of the picture ends it
        if keys.get("auto").is_some_and(|value| value.as_bool() == Some(true)) {
            let bank = state.mixer.bank(keys.get("me").and_then(Value::as_u64).map_or(state.mixer.mix_effect, |number| (number as usize).wrapping_sub(1).min(MIX_EFFECTS - 1)));
            let frames = match keys.get("dsk").and_then(Value::as_u64) {
                Some(number) => bank.dsks.get((number as usize).wrapping_sub(1)).map_or(0, |keyer| keyer.rate),
                None => bank.trans.rate,
            };
            let seconds = f64::from(frames) / f64::from(state.mixer.fps.max(1));
            state.auto_fade = Some(AutoFade { until: Instant::now() + Duration::from_secs_f64(seconds), seconds, shares: state.mixer.shares() });
        } else if ["pgm", "pvw", "cut", "lever", "preset", "key", "dsk"].iter().any(|name| keys.contains_key(*name)) {
            state.auto_fade = None;
        }
        publish(&state.mixer);
        follow_thread::publish(&state.follow);
        store::save(&state.mixer, &state.link, &state.follow);
        let link = state.link.clone();
        if link.enabled && !requests.is_empty() {
            state.keys_sent += 1;
            state.keys_on_the_way += 1;
        }
        (requests, link)
    };
    if link.enabled && !requests.is_empty() {
        let (ok, failure) = send_all(&link, &requests);
        let mut state = lock();
        state.keys_on_the_way -= 1;
        state.online = ok;
        state.error = failure;
    }
    Ok(status())
}

/// {"macro": m, "record": boolean | "play": true | "clear": true}. Why: MACRO `REC` / PLAY on the X735.
fn macro_key(macro_value: &Value, keys: &Map<String, Value>) -> Result<Value, String> {
    let macro_number = macro_value.as_u64().filter(|macro_number| (1..=MACROS as u64).contains(macro_number)).ok_or(format!("macro: 1 … {MACROS}"))? as usize;
    let is_true = |name: &str| keys.get(name).is_some_and(|value| value.as_bool() == Some(true));
    {
        let mut state = lock();
        if let Some(record) = keys.get("record").and_then(Value::as_bool) {
            if record {
                state.mixer.macros[macro_number - 1].steps.clear();
                state.mixer.recording = macro_number;
                state.recorded_at = None;
            } else if state.mixer.recording == macro_number {
                state.mixer.recording = 0;
            }
        }
        if is_true("clear") {
            state.mixer.macros[macro_number - 1].steps.clear();
        }
        if is_true("play") {
            if state.mixer.playing != 0 {
                return Err("a macro is playing".into());
            }
            if state.mixer.recording == macro_number {
                state.mixer.recording = 0;
            }
            let steps = state.mixer.macros[macro_number - 1].steps.clone();
            state.mixer.playing = macro_number;
            wbs_plugin::spawn_named("vmix-macro", move || {
                for (waited, step) in steps {
                    // a pause as recorded, at most 5 seconds
                    std::thread::sleep(Duration::from_millis(waited.min(5000)));
                    if let Some(object) = step.as_object() {
                        if let Err(error) = post_from(object, true) {
                            wbs_log::warn("vmix", &format!("macro {macro_number}: {error}"));
                        }
                    }
                }
                lock().mixer.playing = 0;
            });
        }
        store::save(&state.mixer, &state.link, &state.follow);
    }
    Ok(status())
}

/// The most bytes of one step of a macro, as JSON (JavaScript Object Notation) text. A longer body drives the mixer
/// but is not recorded. Why: a macro keeps 500 steps, and all of them are in the saved file.
const LONGEST_STEP: usize = 16 * 1024;

/// True once `start` ran. Why: the host may call it twice.
static STARTED: AtomicBool = AtomicBool::new(false);

/// Starts the readback: GET /console every 250 milliseconds while the link is on (1 second while FlowXer is away), so the keys
/// show what someone else did on FlowXer's own GUI (Graphical User Interface). Why: the tallies must be right whoever cut.
pub fn start() {
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    publish(&lock().mixer);
    follow_thread::start();
    video_follow_thread::start();
    start_chroma();
    wbs_plugin::spawn_named("vmix-readback", || loop {
        let (link, sent_before, settled_before) = {
            let state = lock();
            (state.link.clone(), state.keys_sent, state.keys_on_the_way == 0)
        };
        if !link.enabled {
            std::thread::sleep(Duration::from_secs(1));
            continue;
        }
        let got = flowxer::get(&link, "/console");
        let keyers = got.as_ref().ok().and_then(|_| flowxer::get(&link, "/keyers").ok());
        let online = {
            let mut state = lock();
            match &got {
                Ok(console) => {
                    let mut console = console.clone();
                    if let Some(found) = keyers.filter(|found| found.is_array()) {
                        console["keyers"] = found;
                    }
                    // an answer read while a key was on its way may be older than that key: the next poll reads it
                    let current = settled_before && state.keys_sent == sent_before;
                    if current && state.mixer.readback(&console) {
                        publish(&state.mixer);
                        follow_thread::publish(&state.follow);
                    }
                    state.online = true;
                }
                Err(error) => {
                    if state.online {
                        wbs_log::warn("vmix", &format!("FlowXer away: {error}"));
                    }
                    state.online = false;
                    state.error = error.clone();
                }
            }
            state.online
        };
        std::thread::sleep(Duration::from_millis(if online { 250 } else { 1000 }));
    });
}

/// Polls the outside chroma keyer every 250 milliseconds (1 second while it is off or away) and publishes its lamps.
/// Why: a key is lit only when the keyer itself says it holds the settings; the video delay goes to the tally store for
/// the audio alignment (XTM.WBSps.ca#274).
fn start_chroma() {
    wbs_plugin::spawn_named("vmix-chroma", || {
        let mut poller = chroma_thread::Poller::default();
        loop {
            let chroma = lock().mixer.chroma.clone();
            let readback = poller.poll(&chroma);
            let online = readback.online;
            {
                let mut state = lock();
                if !readback.error.is_empty() && state.chroma.error != readback.error {
                    wbs_log::warn("vmix", &format!("chroma keyer: {}", readback.error));
                }
                state.chroma = readback;
                publish_chroma(&state);
            }
            std::thread::sleep(Duration::from_millis(if online { 250 } else { 1000 }));
        }
    });
}

/// The chroma lamps and the video delay as IS-07 values.
fn publish_chroma(state: &State) {
    let chroma = &state.mixer.chroma;
    for (index, keyer) in chroma.keyers.iter().enumerate() {
        let number = index + 1;
        let lit = keyer.on && state.chroma.confirms(chroma, index);
        wbs_tally::set(&format!("vmix/chroma/{number}/keying"), &format!("CHROMA KEYER · KEY {number} · KEYING"), "VISION MIXER", json!(lit), "tap");
    }
    wbs_tally::set("vmix/chroma/alignment_milliseconds", "CHROMA KEYER · VIDEO DELAY (MILLISECONDS)", "VISION MIXER", json!(state.chroma.alignment_milliseconds(chroma)), "tap");
}

/// The modules as devices (GET /api/plugins, BCP-008). Why: the device list shows the mixer and whether it answers.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let state = lock();
    vec![wbs_plugin::Device {
        id: "vmix".into(),
        label: "X730 VISION MIXER".into(),
        kind: "vision-mixer".into(),
        on: state.online,
        endpoints: vec!["/api/vmix".into(), "/api/vmix/tally".into()],
        extra: json!({"flowxer": state.link.base, "panel": state.mixer.panel, "pgm": state.mixer.program_source, "pvw": state.mixer.preview_source}),
        ..Default::default()
    }]
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    /// GET has 64 inputs and three re-entry sources, programme 1 and preview 2 by default, and the tally reply names them.
    #[test]
    fn status_and_tally() {
        let reply = super::status();
        assert_eq!(reply["sources"].as_array().unwrap().len(), 67);
        assert_eq!((reply["mix_effects"].as_array().unwrap().len(), reply["auxes"].as_array().unwrap().len()), (4, 64));
        assert_eq!(reply["patterns"].as_array().unwrap().len(), 23);
        let tally = super::tally_status();
        assert!(tally["pgm"]["n"].is_u64() && tally["program"].is_array());
    }

    /// The tallies go into the store (link off: nothing is sent).
    #[test]
    fn post_publishes_tallies() {
        super::post(json!({"link": {"enabled": false}}).as_object().unwrap()).unwrap();
        super::post(json!({"pgm": 6, "pvw": 7}).as_object().unwrap()).unwrap();
        assert_eq!(wbs_tally::value("vmix/src/6/program"), Some(json!(true)));
        assert_eq!(wbs_tally::value("vmix/src/7/preview"), Some(json!(true)));
        assert_eq!(wbs_tally::value("vmix/src/1/program"), Some(json!(false)));
        assert_eq!(wbs_tally::value("vmix/pgm"), Some(json!(6)));
        // RECORD, a cut, stop: one step recorded
        super::post(json!({"macro": 2, "record": true}).as_object().unwrap()).unwrap();
        super::post(json!({"cut": true}).as_object().unwrap()).unwrap();
        let reply = super::post(json!({"macro": 2, "record": false}).as_object().unwrap()).unwrap();
        assert_eq!(reply["macros"][1]["steps"], 1);
        assert_eq!(reply["recording"], 0);
        // a body with a text of megabytes drives the mixer, and is no step
        super::post(json!({"macro": 3, "record": true}).as_object().unwrap()).unwrap();
        super::post(json!({"cut": true, "note": "n".repeat(super::LONGEST_STEP)}).as_object().unwrap()).unwrap();
        let reply = super::post(json!({"macro": 3, "record": false}).as_object().unwrap()).unwrap();
        assert_eq!(reply["macros"][2]["steps"], 0);
        assert!(super::post(json!({"link": {"base": "ftp://x"}}).as_object().unwrap()).is_err());
    }
}
