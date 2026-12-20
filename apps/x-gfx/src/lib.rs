// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The GRAPHICS bucket of MXL VIDEO (XTM.WBSps.ca#202, under the umbrella #185): graphics on air, driven as keys.
//!
//! Three modules, each driving its own mxl-browser-source (github.com/LeeO86/mxl-browser-source, MIT, its own
//! container; the Tap never links its code, it calls its REST API):
//!
//!   X770 CG                  OGraf templates on one layer: TEMPLATE ring, field text (dot keyboard), TAKE, CLEAR,
//!                            NEXT. Fill and key go to the VISION MIXER keyers as the browser source's flows.
//!   X771 CLOCK / TIMER GFX   a page the Tap serves (pages/clock.html), fed by the Tap's clocks (/api/clocks) and the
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
//! - GET  /api/gfx/page/clock, /api/gfx/page/prompter   the two graphic pages (plain HTML: the output, not a face)
//!
//! Other files: model.rs (state, gfx.json), cg.rs (OGraf), remote.rs (HTTP), plugin.rs (the host, the IS-12
//! parameters).

mod cg;
pub mod model;
mod plugin;
mod remote;
#[cfg(test)]
mod tests;
pub use plugin::plug;

use model::{Gfx, Script, CLOCK_PAGE, FACES, LAYERS, PROMPTER_PAGE, SIZES, SPEED_MAX, STYLES, ZONES};
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// The model numbers (reserved X770–X773 for GRAPHICS; X773 is kept free). Why: the faces and the devices list.
pub const MODELS: [&str; 3] = ["X770", "X771", "X772"];

/// Gives the one shared state; it loads gfx.json on the first call.
fn state() -> &'static Mutex<Gfx> {
    static S: OnceLock<Mutex<Gfx>> = OnceLock::new();
    S.get_or_init(|| Mutex::new(model::load()))
}
/// Locks the state; a poisoned lock still gives it. Why: a panic in the refresher must not stop the API.
fn lock() -> MutexGuard<'static, Gfx> {
    state().lock().unwrap_or_else(|e| e.into_inner())
}

/// True after the first `start`. Why: the refresher starts once.
static STARTED: AtomicBool = AtomicBool::new(false);

/// The running state of UP/DOWN TIMER A or B through the parameter registry (Null when the timer is not in this
/// Tap). Why: no plugin depends on another; the registry is in the contract.
fn timer_running(chan: &str) -> Value {
    wbs_plugin::params::value(&format!("timer/{}/running", chan.to_lowercase()))
}

/// Gives GET /api/gfx. Why: the face polls it; the parameters read their values here.
pub fn status() -> Value {
    let g = lock().clone();
    status_of(&g, Instant::now(), timer_running)
}

/// Gives the reply for state `g` at `now`; `timer` reads the RUN of A / B. Why: `status` and the tests share it.
fn status_of(g: &Gfx, now: Instant, timer: impl Fn(&str) -> Value) -> Value {
    let c = &g.cg;
    let picked = c.picked();
    let typed = c.values.get(&c.template);
    let clock_page = g.page(CLOCK_PAGE);
    let prompter_page = g.page(PROMPTER_PAGE);
    let p = &g.prompter;
    let (line, lines) = p.line(now);
    let timers: Vec<Value> = ["A", "B"].iter().map(|t| json!({"id": t, "running": timer(t)})).collect();
    json!({
        "tap_url": g.tap_url,
        "cg": {
            "model": MODELS[0], "base": c.base, "online": c.online, "error": c.error, "mode": c.mode,
            "layer": c.layer, "layers": LAYERS, "template": c.template, "field": c.field,
            // FIELD TEXT: the picked field's text ("" before one is typed), so its parameter has a value on every protocol
            "value": typed.and_then(|typed_fields| typed_fields.get(&c.field)).map_or("", String::as_str),
            "name": picked.map_or("", |g| g.name.as_str()),
            "fields": picked.map(|g| g.fields.iter().map(|f| json!({"key": f.key, "label": f.label,
                "value": typed.and_then(|t| t.get(&f.key)).cloned().unwrap_or_default()})).collect::<Vec<_>>()).unwrap_or_default(),
            "graphics": c.graphics.iter().map(|g| json!({"id": g.id, "name": g.name, "steps": g.steps})).collect::<Vec<_>>(),
            "state": c.layer_state, "loaded": c.layer_graphic, "step": c.step, "on_air": c.on_air(),
        },
        "clock": {
            "model": MODELS[1], "base": g.clock.base, "online": g.clock.online, "error": g.clock.error,
            "face": g.clock.face, "zone": g.clock.zone, "style": g.clock.style,
            "faces": FACES, "zones": ZONES, "styles": STYLES,
            "page_url": clock_page, "shows_page": g.clock.page_url == clock_page,
            "timers": timers,
        },
        "prompter": {
            "model": MODELS[2], "base": p.base, "online": p.online, "error": p.error,
            "page_url": prompter_page, "shows_page": p.page_url == prompter_page,
            "speed": p.speed, "speed_max": SPEED_MAX, "size": p.size, "sizes": SIZES,
            "playing": p.playing, "mirror": p.mirror, "uppercase": p.uppercase,
            "script": p.current().map_or("", |s| s.name.as_str()), "scripts": p.scripts.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
            "rev": p.rev, "pos_px": (p.pos(now) * 10.0).round() / 10.0, "line": line, "lines": lines,
        },
    })
}

/// Gives GET /api/gfx/script: the prompter's script. Why: the page reads the text only when `rev` moves.
pub fn script() -> Value {
    let g = lock();
    let p = &g.prompter;
    json!({"name": p.current().map_or("", |s| s.name.as_str()), "text": p.current().map_or("", |s| s.text.as_str()), "rev": p.rev})
}

/// What a POST asks for after the settings: the calls to the far functions, made without the lock.
#[derive(Default, Debug, PartialEq)]
struct Acts {
    take: bool,
    clear: bool,
    next: bool,
    clock_page: bool,
    prompter_page: bool,
    timer: Option<(String, bool)>,
}

/// Reads a switch as the Python Tap does (true, 1, "on" …). Why: LOGIC and the protocols send any of them.
fn truthy(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64().is_some_and(|x| x != 0.0),
        Value::String(s) => !s.is_empty() && !matches!(s.to_lowercase().as_str(), "0" | "false" | "off" | "no"),
        _ => false,
    }
}

/// Gives a text field of `o`, or Err naming it when it is not text. Why: a wrong type changes nothing.
fn text<'a>(o: &'a Map<String, Value>, k: &str) -> Result<Option<&'a str>, String> {
    match o.get(k) {
        None => Ok(None),
        Some(Value::String(s)) => Ok(Some(s)),
        Some(_) => Err(format!("{k} must be text")),
    }
}

/// Checks a base address (http://host:port). Why: a typo must not become a URL the refresher calls each second.
fn base_ok(s: &str) -> Result<String, String> {
    let t = s.trim();
    if !(t.starts_with("http://") || t.starts_with("https://")) || t.len() < 10 || t.contains(char::is_whitespace) {
        return Err(format!("{t}: not http://host:port"));
    }
    Ok(t.trim_end_matches('/').to_string())
}

/// Applies the settings of a POST to `g` at `now`, and gives the acts that follow. Everything is checked before
/// anything changes: an error changes nothing. Why: `post` and the tests share it.
fn apply(g: &mut Gfx, d: &Map<String, Value>, now: Instant) -> Result<Acts, String> {
    let mut n = g.clone();
    let mut acts = Acts::default();
    if let Some(u) = text(d, "tap_url")? {
        n.tap_url = base_ok(u)?;
    }
    let obj = |k: &str| -> Result<Option<&Map<String, Value>>, String> {
        match d.get(k) {
            None => Ok(None),
            Some(Value::Object(o)) => Ok(Some(o)),
            Some(_) => Err(format!("{k} must be an object")),
        }
    };
    if let Some(c) = obj("cg")? {
        if let Some(b) = text(c, "base")? {
            n.cg.base = base_ok(b)?;
        }
        if let Some(l) = c.get("layer") {
            let l = l.as_u64().filter(|l| (1..=LAYERS as u64).contains(l)).ok_or("layer is 1 … 8")?;
            n.cg.layer = l as u8;
        }
        if let Some(t) = text(c, "template")? {
            n.cg.template = t.into();
            n.cg.field = n.cg.picked().and_then(|g| g.fields.first()).map(|f| f.key.clone()).unwrap_or_default();
        }
        if let Some(f) = text(c, "field")? {
            n.cg.field = f.into();
        }
        if let Some(v) = text(c, "value")? {
            if n.cg.template.is_empty() || n.cg.field.is_empty() {
                return Err("no field picked".into());
            }
            let (t, f) = (n.cg.template.clone(), n.cg.field.clone());
            n.cg.values.entry(t).or_default().insert(f, v.into());
        }
        acts.take = c.get("take").is_some_and(truthy);
        acts.clear = c.get("clear").is_some_and(truthy);
        acts.next = c.get("next").is_some_and(truthy);
    }
    if let Some(k) = obj("clock")? {
        if let Some(b) = text(k, "base")? {
            n.clock.base = base_ok(b)?;
        }
        for (key, list, dst) in [("face", FACES, &mut n.clock.face), ("zone", ZONES, &mut n.clock.zone), ("style", STYLES, &mut n.clock.style)] {
            if let Some(x) = text(k, key)? {
                if !list.contains(&x) {
                    return Err(format!("{key} is one of {}", list.join(", ")));
                }
                *dst = x.into();
            }
        }
        acts.clock_page = k.get("page").is_some_and(truthy);
        if let Some(t) = k.get("timer") {
            let chan = t["chan"].as_str().map(str::to_uppercase).filter(|c| c == "A" || c == "B").ok_or("timer.chan is A or B")?;
            acts.timer = Some((chan, truthy(&t["run"])));
        }
    }
    if let Some(p) = obj("prompter")? {
        n.prompter.settle(now);
        if let Some(b) = text(p, "base")? {
            n.prompter.base = base_ok(b)?;
        }
        if let Some(s) = p.get("speed") {
            n.prompter.speed = s.as_f64().ok_or("speed must be a number")?.clamp(0.0, SPEED_MAX);
        }
        if let Some(s) = p.get("size") {
            let s = s.as_u64().ok_or("size must be a number")? as u32;
            // the nearest size of the ring
            n.prompter.size = *SIZES.iter().min_by_key(|x| x.abs_diff(s)).unwrap_or(&34);
        }
        for (key, dst) in [("mirror", &mut n.prompter.mirror), ("uppercase", &mut n.prompter.uppercase)] {
            if let Some(v) = p.get(key) {
                *dst = truthy(v);
            }
        }
        if let Some(nm) = text(p, "new")? {
            let nm = nm.trim();
            if nm.is_empty() || n.prompter.scripts.iter().any(|s| s.name == nm) {
                return Err(format!("{nm}: a new script needs a name of its own"));
            }
            n.prompter.scripts.push(Script { name: nm.into(), text: String::new() });
            n.prompter.script = n.prompter.scripts.len() - 1;
            n.prompter.pos_px = 0.0;
            n.prompter.rev += 1;
        }
        if let Some(s) = p.get("script") {
            let i = match s {
                Value::String(nm) => n.prompter.scripts.iter().position(|x| &x.name == nm),
                Value::Number(i) => i.as_u64().map(|i| i as usize).filter(|i| *i < n.prompter.scripts.len()),
                _ => None,
            }
            .ok_or("script: no such script")?;
            if i != n.prompter.script {
                n.prompter.script = i;
                n.prompter.pos_px = 0.0;
                n.prompter.rev += 1;
            }
        }
        if let Some(nm) = text(p, "name")? {
            let nm = nm.trim();
            let cur = n.prompter.script;
            if nm.is_empty() || n.prompter.scripts.iter().enumerate().any(|(i, s)| i != cur && s.name == nm) {
                return Err(format!("{nm}: a script needs a name of its own"));
            }
            if let Some(s) = n.prompter.scripts.get_mut(cur) {
                s.name = nm.into();
            }
        }
        if let Some(t) = text(p, "text")? {
            if let Some(s) = n.prompter.scripts.get_mut(n.prompter.script) {
                s.text = t.into();
                n.prompter.rev += 1;
            }
        }
        if p.get("home").is_some_and(truthy) {
            n.prompter.pos_px = 0.0;
        }
        if let Some(v) = p.get("play") {
            n.prompter.playing = truthy(v);
        }
        n.prompter.since = n.prompter.playing.then_some(now);
        acts.prompter_page = p.get("page").is_some_and(truthy);
    }
    *g = n;
    Ok(acts)
}

/// Applies POST /api/gfx: the settings, then the calls to the browser sources and the timers. Gives the new GET reply,
/// with `did` (what TAKE / NEXT / CLEAR did) and `error` (the first call that failed). Why: the face draws the
/// result at once, and a far function's refusal shows as a dot alarm.
pub fn post(d: &Map<String, Value>) -> Result<Value, String> {
    let (acts, g) = {
        let mut g = lock();
        let a = apply(&mut g, d, Instant::now())?;
        model::save(&g);
        (a, g.clone())
    };
    let mut did = Vec::new();
    let mut errs = Vec::new();
    let mut note = |r: Result<&'static str, String>| match r {
        Ok(w) => did.push(w),
        Err(e) => errs.push(e),
    };
    let c = &g.cg;
    if acts.take {
        note(cg::take(&c.base, c.layer, &c.template, &c.data()));
    }
    if acts.next {
        note(cg::next(&c.base, c.layer));
    }
    if acts.clear {
        note(cg::clear(&c.base, c.layer));
    }
    if acts.clock_page {
        note(navigate(&g.clock.base, &g.page(CLOCK_PAGE)));
    }
    if acts.prompter_page {
        note(navigate(&g.prompter.base, &g.page(PROMPTER_PAGE)));
    }
    if let Some((chan, run)) = &acts.timer {
        note(wbs_plugin::params::set(&format!("timer/{}/running", chan.to_lowercase()), &json!(run)).map(|_| "TIMER").map_err(|e| format!("TIMER {chan}: {e}")));
    }
    if acts.take || acts.next || acts.clear || acts.clock_page || acts.prompter_page {
        refresh_now(&g);
    }
    let mut v = status();
    v["did"] = json!(did);
    v["error"] = errs.first().map_or(Value::Null, |e| json!(e));
    Ok(v)
}

/// PAGE: the browser source at `base` shows `page` (the source document's `mode` back to page, then navigate).
/// Why: the X771 and X772 are pages of the Tap; one key puts them in their browser source.
fn navigate(base: &str, page: &str) -> Result<&'static str, String> {
    let src = remote::get(&remote::url(base, "/api/v1/source"))?;
    if src["mode"].as_str().is_some_and(|m| m != "page") {
        remote::call("PATCH", &remote::url(base, "/api/v1/source"), Some(&json!({"mode": "page"})))?;
    }
    remote::post(&remote::url(base, "/api/v1/source/navigate"), &json!({"url": page}))?;
    Ok("PAGE")
}

/// Reads the page a browser source shows (GET /api/v1/status → page.url). Why: the PAGE lamps.
fn page_of(base: &str) -> Result<String, String> {
    Ok(remote::get(&remote::url(base, "/api/v1/status"))?["page"]["url"].as_str().unwrap_or("").to_string())
}

/// Reads the three browser sources once and writes what they said into the state (for the settings `g` it read
/// with). Why: the refresher each second, and a POST right after its calls.
fn refresh_now(g: &Gfx) {
    let known = g.cg.graphics.clone();
    let lib = cg::graphics(&g.cg.base, &known);
    let layer = lib.as_ref().ok().map(|_| cg::layer(&g.cg.base, g.cg.layer));
    let mode = lib.as_ref().ok().map(|_| cg::mode(&g.cg.base));
    let clock = page_of(&g.clock.base);
    let prompter = page_of(&g.prompter.base);
    let mut s = lock();
    if s.cg.base == g.cg.base {
        match (lib, layer, mode) {
            (Ok(list), Some(Ok(l)), Some(m)) => {
                s.cg.online = true;
                s.cg.error.clear();
                s.cg.graphics = list;
                s.cg.mode = m.unwrap_or_default();
                if s.cg.layer == g.cg.layer {
                    s.cg.layer_state = l.state;
                    s.cg.layer_graphic = l.graphic;
                    s.cg.instance = l.instance;
                    s.cg.step = l.step;
                }
            }
            (Err(e), _, _) | (_, Some(Err(e)), _) => {
                s.cg.online = false;
                s.cg.error = e;
                s.cg.layer_state.clear();
            }
            _ => {}
        }
    }
    for (base, r, dst) in [(&g.clock.base, clock, 0), (&g.prompter.base, prompter, 1)] {
        let (b, online, err, url) = if dst == 0 {
            let c = &mut s.clock;
            (&c.base, &mut c.online, &mut c.error, &mut c.page_url)
        } else {
            let p = &mut s.prompter;
            (&p.base, &mut p.online, &mut p.error, &mut p.page_url)
        };
        if b != base {
            continue;
        }
        match r {
            Ok(u) => {
                *online = true;
                err.clear();
                *url = u;
            }
            Err(e) => {
                *online = false;
                *err = e;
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
        let g = lock().clone();
        refresh_now(&g);
        let s = lock();
        let any = s.cg.online || s.clock.online || s.prompter.online;
        drop(s);
        std::thread::sleep(Duration::from_secs(if any { 1 } else { 5 }));
    });
}

/// Gives the three modules as the plugin's devices. Why: the devices list, NMOS and BCP-008 show each one and what it
/// drives (`reads`: the browser source it controls).
pub fn devices() -> Vec<wbs_plugin::Device> {
    let g = lock();
    let dev = |id: &str, model: &str, label: &str, on: bool, base: &str, extra: Value| wbs_plugin::Device {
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
        dev("cg", MODELS[0], "CG", g.cg.online, &g.cg.base, json!({"layer": g.cg.layer, "template": g.cg.template, "on_air": g.cg.on_air()})),
        dev("clock", MODELS[1], "CLOCK / TIMER GFX", g.clock.online, &g.clock.base, json!({"face": g.clock.face, "zone": g.clock.zone, "style": g.clock.style})),
        dev("prompter", MODELS[2], "PROMPTER", g.prompter.online, &g.prompter.base, json!({"script": g.prompter.current().map(|s| s.name.clone()), "playing": g.prompter.playing})),
    ]
}
