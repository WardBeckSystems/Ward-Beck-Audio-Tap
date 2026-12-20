// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The GRAPHICS bucket of MXL (Media eXchange Layer) VIDEO (XTM.WBSps.ca#202, under the umbrella #185): graphics on air, driven as keys.
//!
//! Three modules, each driving its own mxl-browser-source (github.com/LeeO86/mxl-browser-source, MIT, its own
//! container; the Tap never links its code, it calls its REST API (Application Programming Interface)):
//!
//!   X770 CG                  OGraf templates on one layer: TEMPLATE ring, field text (dot keyboard), TAKE, CLEAR,
//!                            NEXT. Fill and key go to the VISION MIXER keyers as the browser source's flows.
//!   X771 CLOCK / TIMER GRAPHICS   a page the Tap serves (pages/clock.html), fed by the Tap's clocks (/api/clocks) and the
//!                            UP/DOWN TIMERs (/api/timer): FACE, ZONE, STYLE rings, TIMER A / B RUN.
//!   X772 PROMPTER            a page the Tap serves (pages/prompter.html) to the talent's monitor flow: SPEED (orange
//!                            knob), SIZE, PLAY, MIRROR, UPPERCASE, SCRIPT ring.
//!
//! Control only: the face has no picture. The browser source keeps its own picture.
//!
//! API:
//! - GET  /api/gfx                 the three modules' state (model.rs; what each browser source said last)
//! - POST /api/gfx: `{"cg": {base, layer, template, field, value, take, clear, next}}`,
//!   `{"clock": {base, face, zone, style, page, timer: {chan, run}}}`,
//!   `{"prompter": {base, speed, size, play, mirror, uppercase, script, name, text, new, home, page}}`,
//!   `{"tap_url": "http://host:8467"}`
//! - GET  /api/gfx/script          {name, text, rev}: the prompter page reads the script when `rev` moves
//! - GET  /api/gfx/page/clock, /api/gfx/page/prompter   the two graphic pages (plain HTML (HyperText Markup Language): the output, not a face)
//!
//! Other files: model.rs (state, gfx.json), character_generator.rs (OGraf), remote.rs (HTTP (HyperText Transfer Protocol)), plugin.rs (the host, the IS-12
//! parameters).

mod character_generator;
pub mod model;
mod plugin;
mod remote;
#[cfg(test)]
mod tests;
pub use plugin::plug;

use model::{GraphicsBucket, Script, CLOCK_PAGE, FACES, LAYERS, PROMPTER_PAGE, SIZES, SPEED_MAXIMUM, STYLES, ZONES};
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// The model numbers (reserved X770–X773 for GRAPHICS; X773 is kept free). Why: the faces and the devices list.
pub const MODELS: [&str; 3] = ["X770", "X771", "X772"];

/// Gives the one shared state; it loads gfx.json on the first call.
fn state() -> &'static Mutex<GraphicsBucket> {
    static STATE: OnceLock<Mutex<GraphicsBucket>> = OnceLock::new();
    STATE.get_or_init(|| Mutex::new(model::load()))
}
/// Locks the state; a poisoned lock still gives it. Why: a panic in the refresher must not stop the API.
fn lock() -> MutexGuard<'static, GraphicsBucket> {
    state().lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// True after the first `start`. Why: the refresher starts once.
static STARTED: AtomicBool = AtomicBool::new(false);

/// The running state of UP/DOWN TIMER A or B through the parameter registry (Null when the timer is not in this
/// Tap). Why: no plugin depends on another; the registry is in the contract.
fn timer_running(channel: &str) -> Value {
    wbs_plugin::params::value(&format!("timer/{}/running", channel.to_lowercase()))
}

/// Gives GET /api/gfx. Why: the face polls it; the parameters read their values here.
pub fn status() -> Value {
    let snapshot = lock().clone();
    status_of(&snapshot, Instant::now(), timer_running)
}

/// Gives the reply for state `bucket` at `now`; `timer` reads the RUN of A / B. Why: `status` and the tests share it.
fn status_of(bucket: &GraphicsBucket, now: Instant, timer: impl Fn(&str) -> Value) -> Value {
    let generator = &bucket.character_generator;
    let picked = generator.picked();
    let typed = generator.values.get(&generator.template);
    let clock_page = bucket.page(CLOCK_PAGE);
    let prompter_page = bucket.page(PROMPTER_PAGE);
    let prompter = &bucket.prompter;
    let (line, lines) = prompter.line(now);
    let timers: Vec<Value> = ["A", "B"].iter().map(|timer_id| json!({"id": timer_id, "running": timer(timer_id)})).collect();
    json!({
        "tap_url": bucket.tap_url,
        "cg": {
            "model": MODELS[0], "base": generator.base, "online": generator.online, "error": generator.error, "mode": generator.mode,
            "layer": generator.layer, "layers": LAYERS, "template": generator.template, "field": generator.field,
            // FIELD TEXT: the picked field's text ("" before one is typed), so its parameter has a value on every protocol
            "value": typed.and_then(|typed_fields| typed_fields.get(&generator.field)).map_or("", String::as_str),
            "name": picked.map_or("", |graphic| graphic.name.as_str()),
            "fields": picked.map(|graphic| graphic.fields.iter().map(|field| json!({"key": field.key, "label": field.label,
                "value": typed.and_then(|typed_fields| typed_fields.get(&field.key)).cloned().unwrap_or_default()})).collect::<Vec<_>>()).unwrap_or_default(),
            "graphics": generator.graphics.iter().map(|graphic| json!({"id": graphic.id, "name": graphic.name, "steps": graphic.steps})).collect::<Vec<_>>(),
            "state": generator.layer_state, "loaded": generator.layer_graphic, "step": generator.step, "on_air": generator.on_air(),
        },
        "clock": {
            "model": MODELS[1], "base": bucket.clock.base, "online": bucket.clock.online, "error": bucket.clock.error,
            "face": bucket.clock.face, "zone": bucket.clock.zone, "style": bucket.clock.style,
            "faces": FACES, "zones": ZONES, "styles": STYLES,
            "page_url": clock_page, "shows_page": bucket.clock.page_url == clock_page,
            "timers": timers,
        },
        "prompter": {
            "model": MODELS[2], "base": prompter.base, "online": prompter.online, "error": prompter.error,
            "page_url": prompter_page, "shows_page": prompter.page_url == prompter_page,
            "speed": prompter.speed, "speed_max": SPEED_MAXIMUM, "size": prompter.size, "sizes": SIZES,
            "playing": prompter.playing, "mirror": prompter.mirror, "uppercase": prompter.uppercase,
            "script": prompter.current().map_or("", |script| script.name.as_str()), "scripts": prompter.scripts.iter().map(|script| script.name.as_str()).collect::<Vec<_>>(),
            "rev": prompter.rev, "pos_px": (prompter.position(now) * 10.0).round() / 10.0, "line": line, "lines": lines,
        },
    })
}

/// Gives GET /api/gfx/script: the prompter's script. Why: the page reads the text only when `rev` moves.
pub fn script() -> Value {
    let bucket = lock();
    let prompter = &bucket.prompter;
    json!({"name": prompter.current().map_or("", |script| script.name.as_str()), "text": prompter.current().map_or("", |script| script.text.as_str()), "rev": prompter.rev})
}

/// What a POST asks for after the settings: the calls to the far functions, made without the lock.
#[derive(Default, Debug, PartialEq)]
struct Actions {
    take: bool,
    clear: bool,
    next: bool,
    clock_page: bool,
    prompter_page: bool,
    timer: Option<(String, bool)>,
}

/// Reads a switch as the Python Tap does (true, 1, "on" …). Why: LOGIC and the protocols send any of them.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Bool(flag) => *flag,
        Value::Number(number) => number.as_f64().is_some_and(|numeric| numeric != 0.0),
        Value::String(text) => !text.is_empty() && !matches!(text.to_lowercase().as_str(), "0" | "false" | "off" | "no"),
        _ => false,
    }
}

/// Gives a text field of `fields`, or Err naming it when it is not text. Why: a wrong type changes nothing.
fn text<'a>(fields: &'a Map<String, Value>, key: &str) -> Result<Option<&'a str>, String> {
    match fields.get(key) {
        None => Ok(None),
        Some(Value::String(text)) => Ok(Some(text)),
        Some(_) => Err(format!("{key} must be text")),
    }
}

/// Checks a base address (http://host:port). Why: a typo must not become a URL (Uniform Resource Locator) the refresher calls each second.
fn base_ok(typed: &str) -> Result<String, String> {
    let trimmed = typed.trim();
    if !(trimmed.starts_with("http://") || trimmed.starts_with("https://")) || trimmed.len() < 10 || trimmed.contains(char::is_whitespace) {
        return Err(format!("{trimmed}: not http://host:port"));
    }
    Ok(trimmed.trim_end_matches('/').to_string())
}

/// Applies the settings of a POST to `bucket` at `now`, and gives the actions that follow. Everything is checked before
/// anything changes: an error changes nothing. Why: `post` and the tests share it.
fn apply(bucket: &mut GraphicsBucket, body: &Map<String, Value>, now: Instant) -> Result<Actions, String> {
    let mut updated = bucket.clone();
    let mut acts = Actions::default();
    if let Some(url) = text(body, "tap_url")? {
        updated.tap_url = base_ok(url)?;
    }
    let object_of = |key: &str| -> Result<Option<&Map<String, Value>>, String> {
        match body.get(key) {
            None => Ok(None),
            Some(Value::Object(object)) => Ok(Some(object)),
            Some(_) => Err(format!("{key} must be an object")),
        }
    };
    if let Some(generator_fields) = object_of("cg")? {
        if let Some(base) = text(generator_fields, "base")? {
            updated.character_generator.base = base_ok(base)?;
        }
        if let Some(layer) = generator_fields.get("layer") {
            let layer = layer.as_u64().filter(|layer| (1..=LAYERS as u64).contains(layer)).ok_or("layer is 1 … 8")?;
            updated.character_generator.layer = layer as u8;
        }
        if let Some(template) = text(generator_fields, "template")? {
            updated.character_generator.template = template.into();
            updated.character_generator.field = updated.character_generator.picked().and_then(|graphic| graphic.fields.first()).map(|field| field.key.clone()).unwrap_or_default();
        }
        if let Some(field) = text(generator_fields, "field")? {
            updated.character_generator.field = field.into();
        }
        if let Some(value) = text(generator_fields, "value")? {
            if updated.character_generator.template.is_empty() || updated.character_generator.field.is_empty() {
                return Err("no field picked".into());
            }
            let (template, field) = (updated.character_generator.template.clone(), updated.character_generator.field.clone());
            updated.character_generator.values.entry(template).or_default().insert(field, value.into());
        }
        acts.take = generator_fields.get("take").is_some_and(truthy);
        acts.clear = generator_fields.get("clear").is_some_and(truthy);
        acts.next = generator_fields.get("next").is_some_and(truthy);
    }
    if let Some(clock_fields) = object_of("clock")? {
        if let Some(base) = text(clock_fields, "base")? {
            updated.clock.base = base_ok(base)?;
        }
        for (key, list, destination) in [("face", FACES, &mut updated.clock.face), ("zone", ZONES, &mut updated.clock.zone), ("style", STYLES, &mut updated.clock.style)] {
            if let Some(choice) = text(clock_fields, key)? {
                if !list.contains(&choice) {
                    return Err(format!("{key} is one of {}", list.join(", ")));
                }
                *destination = choice.into();
            }
        }
        acts.clock_page = clock_fields.get("page").is_some_and(truthy);
        if let Some(timer) = clock_fields.get("timer") {
            let channel = timer["chan"].as_str().map(str::to_uppercase).filter(|candidate| candidate == "A" || candidate == "B").ok_or("timer.chan is A or B")?;
            acts.timer = Some((channel, truthy(&timer["run"])));
        }
    }
    if let Some(prompter_fields) = object_of("prompter")? {
        updated.prompter.settle(now);
        if let Some(base) = text(prompter_fields, "base")? {
            updated.prompter.base = base_ok(base)?;
        }
        if let Some(speed_value) = prompter_fields.get("speed") {
            updated.prompter.speed = speed_value.as_f64().ok_or("speed must be a number")?.clamp(0.0, SPEED_MAXIMUM);
        }
        if let Some(size_value) = prompter_fields.get("size") {
            let size_value = size_value.as_u64().ok_or("size must be a number")? as u32;
            // the nearest size of the ring
            updated.prompter.size = *SIZES.iter().min_by_key(|size_option| size_option.abs_diff(size_value)).unwrap_or(&34);
        }
        for (key, destination) in [("mirror", &mut updated.prompter.mirror), ("uppercase", &mut updated.prompter.uppercase)] {
            if let Some(value) = prompter_fields.get(key) {
                *destination = truthy(value);
            }
        }
        if let Some(new_name) = text(prompter_fields, "new")? {
            let new_name = new_name.trim();
            if new_name.is_empty() || updated.prompter.scripts.iter().any(|script| script.name == new_name) {
                return Err(format!("{new_name}: a new script needs a name of its own"));
            }
            updated.prompter.scripts.push(Script { name: new_name.into(), text: String::new() });
            updated.prompter.script = updated.prompter.scripts.len() - 1;
            updated.prompter.position_pixels = 0.0;
            updated.prompter.rev += 1;
        }
        if let Some(script_value) = prompter_fields.get("script") {
            let index = match script_value {
                Value::String(script_name) => updated.prompter.scripts.iter().position(|script| &script.name == script_name),
                Value::Number(index) => index.as_u64().map(|index| index as usize).filter(|index| *index < updated.prompter.scripts.len()),
                _ => None,
            }
            .ok_or("script: no such script")?;
            if index != updated.prompter.script {
                updated.prompter.script = index;
                updated.prompter.position_pixels = 0.0;
                updated.prompter.rev += 1;
            }
        }
        if let Some(new_name) = text(prompter_fields, "name")? {
            let new_name = new_name.trim();
            let current = updated.prompter.script;
            if new_name.is_empty() || updated.prompter.scripts.iter().enumerate().any(|(index, script)| index != current && script.name == new_name) {
                return Err(format!("{new_name}: a script needs a name of its own"));
            }
            if let Some(script) = updated.prompter.scripts.get_mut(current) {
                script.name = new_name.into();
            }
        }
        if let Some(new_text) = text(prompter_fields, "text")? {
            if let Some(script) = updated.prompter.scripts.get_mut(updated.prompter.script) {
                script.text = new_text.into();
                updated.prompter.rev += 1;
            }
        }
        if prompter_fields.get("home").is_some_and(truthy) {
            updated.prompter.position_pixels = 0.0;
        }
        if let Some(value) = prompter_fields.get("play") {
            updated.prompter.playing = truthy(value);
        }
        updated.prompter.since = updated.prompter.playing.then_some(now);
        acts.prompter_page = prompter_fields.get("page").is_some_and(truthy);
    }
    *bucket = updated;
    Ok(acts)
}

/// Applies POST /api/gfx: the settings, then the calls to the browser sources and the timers. Gives the new GET reply,
/// with `did` (what TAKE / NEXT / CLEAR did) and `error` (the first call that failed). Why: the face draws the
/// result at once, and a far function's refusal shows as a dot alarm.
pub fn post(body: &Map<String, Value>) -> Result<Value, String> {
    let (acts, snapshot) = {
        let mut snapshot = lock();
        let actions = apply(&mut snapshot, body, Instant::now())?;
        model::save(&snapshot);
        (actions, snapshot.clone())
    };
    let mut did = Vec::new();
    let mut errors = Vec::new();
    let mut note = |result: Result<&'static str, String>| match result {
        Ok(what_it_did) => did.push(what_it_did),
        Err(error) => errors.push(error),
    };
    let generator = &snapshot.character_generator;
    if acts.take {
        note(character_generator::take(&generator.base, generator.layer, &generator.template, &generator.data()));
    }
    if acts.next {
        note(character_generator::next(&generator.base, generator.layer));
    }
    if acts.clear {
        note(character_generator::clear(&generator.base, generator.layer));
    }
    if acts.clock_page {
        note(navigate(&snapshot.clock.base, &snapshot.page(CLOCK_PAGE)));
    }
    if acts.prompter_page {
        note(navigate(&snapshot.prompter.base, &snapshot.page(PROMPTER_PAGE)));
    }
    if let Some((channel, run)) = &acts.timer {
        note(wbs_plugin::params::set(&format!("timer/{}/running", channel.to_lowercase()), &json!(run)).map(|_| "TIMER").map_err(|error| format!("TIMER {channel}: {error}")));
    }
    if acts.take || acts.next || acts.clear || acts.clock_page || acts.prompter_page {
        refresh_now(&snapshot);
    }
    let mut reply_value = status();
    reply_value["did"] = json!(did);
    reply_value["error"] = errors.first().map_or(Value::Null, |error| json!(error));
    Ok(reply_value)
}

/// PAGE: the browser source at `base` shows `page` (the source document's `mode` back to page, then navigate).
/// Why: the X771 and X772 are pages of the Tap; one key puts them in their browser source.
fn navigate(base: &str, page: &str) -> Result<&'static str, String> {
    let source = remote::get(&remote::url(base, "/api/v1/source"))?;
    if source["mode"].as_str().is_some_and(|mode| mode != "page") {
        remote::call("PATCH", &remote::url(base, "/api/v1/source"), Some(&json!({"mode": "page"})))?;
    }
    remote::post(&remote::url(base, "/api/v1/source/navigate"), &json!({"url": page}))?;
    Ok("PAGE")
}

/// Reads the page a browser source shows (GET /api/v1/status → page.url). Why: the PAGE lamps.
fn page_of(base: &str) -> Result<String, String> {
    Ok(remote::get(&remote::url(base, "/api/v1/status"))?["page"]["url"].as_str().unwrap_or("").to_string())
}

/// Reads the three browser sources once and writes what they said into the state (for the settings `bucket` it read
/// with). Why: the refresher each second, and a POST right after its calls.
fn refresh_now(bucket: &GraphicsBucket) {
    let known = bucket.character_generator.graphics.clone();
    let library = character_generator::graphics(&bucket.character_generator.base, &known);
    let layer = library.as_ref().ok().map(|_| character_generator::layer(&bucket.character_generator.base, bucket.character_generator.layer));
    let mode = library.as_ref().ok().map(|_| character_generator::mode(&bucket.character_generator.base));
    let clock = page_of(&bucket.clock.base);
    let prompter = page_of(&bucket.prompter.base);
    let mut state = lock();
    if state.character_generator.base == bucket.character_generator.base {
        match (library, layer, mode) {
            (Ok(list), Some(Ok(layer_reading)), Some(mode_reading)) => {
                state.character_generator.online = true;
                state.character_generator.error.clear();
                state.character_generator.graphics = list;
                state.character_generator.mode = mode_reading.unwrap_or_default();
                if state.character_generator.layer == bucket.character_generator.layer {
                    state.character_generator.layer_state = layer_reading.state;
                    state.character_generator.layer_graphic = layer_reading.graphic;
                    state.character_generator.instance = layer_reading.instance;
                    state.character_generator.step = layer_reading.step;
                }
            }
            (Err(error), _, _) | (_, Some(Err(error)), _) => {
                state.character_generator.online = false;
                state.character_generator.error = error;
                state.character_generator.layer_state.clear();
            }
            _ => {}
        }
    }
    for (base, result, which) in [(&bucket.clock.base, clock, 0), (&bucket.prompter.base, prompter, 1)] {
        let (state_base, online, error_text, url) = if which == 0 {
            let clock = &mut state.clock;
            (&clock.base, &mut clock.online, &mut clock.error, &mut clock.page_url)
        } else {
            let prompter = &mut state.prompter;
            (&prompter.base, &mut prompter.online, &mut prompter.error, &mut prompter.page_url)
        };
        if state_base != base {
            continue;
        }
        match result {
            Ok(page_url_now) => {
                *online = true;
                error_text.clear();
                *url = page_url_now;
            }
            Err(error) => {
                *online = false;
                *error_text = error;
                url.clear();
            }
        }
    }
}

/// Starts the refresher: each second while the browser sources answer, each five seconds while none does.
/// Why: the lamps (ON AIR, PAGE) and the TEMPLATE ring show what the far functions hold, without a page open.
pub fn start() {
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    wbs_plugin::spawn_named("gfx-refresh", || loop {
        let snapshot = lock().clone();
        refresh_now(&snapshot);
        let state = lock();
        let any = state.character_generator.online || state.clock.online || state.prompter.online;
        drop(state);
        std::thread::sleep(Duration::from_secs(if any { 1 } else { 5 }));
    });
}

/// Gives the three modules as the plugin's devices. Why: the devices list, NMOS (Networked Media Open Specifications) and BCP-008 show each one and what it
/// drives (`reads`: the browser source it controls).
pub fn devices() -> Vec<wbs_plugin::Device> {
    let state = lock();
    let device = |id: &str, model: &str, label: &str, on: bool, base: &str, extra: Value| wbs_plugin::Device {
        id: id.into(),
        label: format!("{model} {label}"),
        kind: "graphics-control".into(),
        on,
        reads: vec![base.to_string()],
        endpoints: vec![format!("/api/gfx#{id}")],
        extra,
        ..Default::default()
    };
    vec![
        device("cg", MODELS[0], "CG", state.character_generator.online, &state.character_generator.base, json!({"layer": state.character_generator.layer, "template": state.character_generator.template, "on_air": state.character_generator.on_air()})),
        device("clock", MODELS[1], "CLOCK / TIMER GFX", state.clock.online, &state.clock.base, json!({"face": state.clock.face, "zone": state.clock.zone, "style": state.clock.style})),
        device("prompter", MODELS[2], "PROMPTER", state.prompter.online, &state.prompter.base, json!({"script": state.prompter.current().map(|script| script.name.clone()), "playing": state.prompter.playing})),
    ]
}
