// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The VISION MIXER (MXL VIDEO ▸ VISION MIXER BUCKET, XTM.WBSps.ca#195): the production switcher as keys and levers.
//!
//! Why: the MXL VIDEO set (#185) gives the console video control; this bucket drives the FlowXer vision mixer
//! (github.com/firesh0ot/FlowXer) over its HTTP API only. The face is control only: no picture.
//!
//! Modules (each control an IS-12 parameter, plugin.rs; each source's PGM / PVW an IS-07 tally):
//!   X730 PGM / PST BUSES     two rows of source keys, SHIFT for 13-24 and the media 25-28
//!   X731 M/E TRANSITION      CUT, AUTO, T-bar, RATE, MIX / WIPE / STING, PATTERN ring, REV, FLIP, NEXT BKGD / KEY 1-4
//!   X732 KEYERS              KEY 1-4 ON / TIE, MODE, FILL ring, CLIP, GAIN
//!   X733 DSK                 DSK 1-2 CUT / AUTO / TIE, RATE, FILL
//!   X734 AUX BUSES           6 aux rows, a source ring each, each a plain IS-05 route
//!   X735 ME PRESETS / MACROS 8 presets (STORE / recall = FlowXer snapshots 1-8), MACRO REC / PLAY, SCENE ring (21-28)
//!   X736 STILLS / CLIPS      STILL 1-2 / CLIP 1-2 ring, PLAY / STOP / LOOP / CUE
//!   X737 AUDIO FOLLOW        8 GPI (General Purpose Interface) lamps, one per announcer turret, SOURCE / THRESHOLD /
//!                            ATTACK / RELEASE / HOLD-OFF and the SET A / SET B cameras of each, SET A / SET B,
//!                            AUTO-FOLLOW, CUT / AUTO, WIDE (follow.rs, follow_thread.rs; XTM.WBSps.ca#225, #226).
//!                            The FlowXer link settings sit under the X731's bottom screw.
//!
//! API:
//! ```text
//! GET  /api/vmix         the whole state (`status`).
//! POST /api/vmix         one body of keys (engine.rs `apply`), {"macro": m, "record"|"play"|"clear": true},
//!                          {"link": {"base", "token", "enabled"}}, the AUDIO FOLLOW's keys (follow.rs `apply`:
//!                          {"gpi": n, "source" | "threshold_db" | "attack_ms" | "release_ms" | "hold_off_s" |
//!                          "camera_a" | "camera_b" | "preset"}, {"auto_follow", "follow_set", "follow_take", "wide",
//!                          "wide_after_s"}). The reply is the new GET (the follow under "follow").
//! GET  /api/vmix/tally   what is on air, for the PTZ CAMERA SELECT lamps, the POOL MANAGER and the TALLY bucket:
//!                          {online, pgm: {n, id, name}, pvw: {n, id, name}, program: [n], preview: [n], in_transition}.
//!   The same as IS-07 tallies, readable in any process with `wbs_tally::value`:
//!     vmix/src/<n>/program  (bool)   vmix/src/<n>/preview (bool)   vmix/src/<n>/name (string), n = 1 … 28
//!     vmix/pgm, vmix/pvw (number: the source on each bus)
//!     vmix/program/wbs-coms-mic<n> (bool: a camera of turret n's announcer is on air; COMS lights its M755)
//!     vmix/gpi/<n>/on (bool: announcer n talks)   vmix/gpi/<n>/program (bool: a camera of GPI n is on air), n = 1 … 8
//! ```
//!
//! Files: engine.rs (the keys, no I/O), flowxer.rs (the HTTP client), store.rs (vmix.json), plugin.rs (the host),
//! follow.rs (the AUDIO FOLLOW, no I/O), follow_thread.rs (its detectors, its actions, the STATEBASE).

mod engine;
pub mod follow;
pub mod follow_thread;
mod flowxer;
mod plugin;
mod store;

pub use engine::{SOURCES, LIVE, MEDIA, KEYERS, DSKS, AUXES, PRESETS, MACROS, SCENES, PATTERNS, KEY_MODES};
pub use plugin::plug;

use engine::Vmix;
use flowxer::Link;
use serde_json::{json, Map, Value};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant};

/// The shared state: the mixer, the link and what the link last said.
struct State {
    m: Vmix,
    link: Link,
    /// FlowXer answered the last request or poll
    online: bool,
    /// the last error from FlowXer or an IS-05 receiver ("" none)
    error: String,
    /// when the macro being recorded last got a step
    rec_at: Option<Instant>,
    /// the AUDIO FOLLOW (X737): the GPIs of the announcers and the cameras they cut to
    follow: follow::AudioFollow,
    /// how many keys have changed the mixer, and how many of their requests are still on the way
    keys_sent: u64,
    keys_on_the_way: u32,
}

/// The one state, loaded from vmix.json on first use. Why: the API, the poll and the tallies share it.
fn lock() -> MutexGuard<'static, State> {
    static S: OnceLock<Mutex<State>> = OnceLock::new();
    S.get_or_init(|| {
        let (m, link, follow) = store::load();
        Mutex::new(State { m, link, online: false, error: String::new(), rec_at: None, follow, keys_sent: 0, keys_on_the_way: 0 })
    })
    .lock()
    .unwrap_or_else(|e| e.into_inner())
}

/// GET /api/vmix: everything the face draws. Why: the face polls it; the parameters read their values in it.
pub fn status() -> Value {
    let s = lock();
    reply(&s)
}

fn reply(s: &State) -> Value {
    let m = &s.m;
    let (prog, prev) = (m.program(), m.preview());
    let progress = if m.trans.from_top { m.trans.lever } else { 1.0 - m.trans.lever };
    let key = |k: &engine::Keyer, n: usize| json!({"n": n, "on": k.on, "tie": k.tie, "mode": KEY_MODES[k.mode], "fill": k.fill, "clip": k.clip, "gain": k.gain, "rate": k.rate});
    json!({
        "online": s.online, "error": s.error, "enabled": s.link.enabled, "base": s.link.base, "token_set": !s.link.token.is_empty(),
        "panel": m.panel, "fps": m.fps,
        "sources": m.sources.iter().enumerate().map(|(i, x)| json!({"n": i + 1, "id": x.id, "name": x.name, "sender": x.sender,
            "program": prog.contains(&(i + 1)), "preview": prev.contains(&(i + 1))})).collect::<Vec<_>>(),
        "pgm": m.pgm, "pvw": m.pvw,
        "trans": {"kind": m.trans.kind.name(), "rate": m.trans.rate, "pattern": m.trans.pattern, "reverse": m.trans.reverse,
            "flip_flop": m.trans.flip_flop, "bkgd": m.trans.bkgd, "lever": m.trans.lever, "from_top": m.trans.from_top, "progress": progress},
        "keyers": m.keyers.iter().enumerate().map(|(i, k)| key(k, i + 1)).collect::<Vec<_>>(),
        "dsks": m.dsks.iter().enumerate().map(|(i, k)| key(k, i + 1)).collect::<Vec<_>>(),
        "auxes": m.auxes.iter().enumerate().map(|(i, a)| json!({"n": i + 1, "name": a.name, "receiver": a.receiver, "source": a.source,
            "routed": !a.receiver.is_empty() && a.source > 0 && !m.sources[a.source - 1].sender.is_empty()})).collect::<Vec<_>>(),
        "store": m.store, "last_preset": m.last_preset,
        "presets": m.presets.iter().enumerate().map(|(i, p)| json!({"n": i + 1, "stored": p.is_some()})).collect::<Vec<_>>(),
        "scene": m.scene, "scenes": SCENES,
        "macros": m.macros.iter().enumerate().map(|(i, mc)| json!({"n": i + 1, "steps": mc.steps.len()})).collect::<Vec<_>>(),
        "recording": m.recording, "playing": m.playing,
        "player": m.player,
        "players": m.players.iter().enumerate().map(|(i, p)| json!({"n": i + 1, "source": LIVE + i + 1, "name": m.sources[LIVE + i].name, "playing": p.playing, "looped": p.looped})).collect::<Vec<_>>(),
        "patterns": PATTERNS.iter().map(|(c, n)| json!([c, n])).collect::<Vec<_>>(),
        "follow": s.follow.json(),
    })
}

/// GET /api/vmix/tally: what is on air, short. Why: the PTZ CAMERA SELECT lamps, the POOL MANAGER and TALLY read it.
pub fn tally_status() -> Value {
    let s = lock();
    let m = &s.m;
    let one = |n: usize| if n == 0 { Value::Null } else { json!({"n": n, "id": m.sources[n - 1].id, "name": m.sources[n - 1].name}) };
    json!({
        "online": s.online, "pgm": one(m.pgm), "pvw": one(m.pvw), "program": m.program(), "preview": m.preview(),
        "in_transition": m.trans.lever > 0.0 && m.trans.lever < 1.0,
    })
}

/// Puts PGM / PVW of each source, its name and the two buses into the tally store (IS-07). `set` sends only changes.
///
/// Why: the TALLY bucket, the PTZ lamps and any IS-07 listener read who is on air without asking this process.
fn publish(m: &Vmix) {
    let (prog, prev) = (m.program(), m.preview());
    for (i, s) in m.sources.iter().enumerate() {
        let n = i + 1;
        wbs_tally::set(&format!("vmix/src/{n}/program"), &format!("VISION MIXER · {} · PGM", s.name), "VISION MIXER", json!(prog.contains(&n)), "tap");
        wbs_tally::set(&format!("vmix/src/{n}/preview"), &format!("VISION MIXER · {} · PVW", s.name), "VISION MIXER", json!(prev.contains(&n)), "tap");
        wbs_tally::set(&format!("vmix/src/{n}/name"), &format!("VISION MIXER · SOURCE {n} · NAME"), "VISION MIXER", json!(s.name), "tap");
    }
    wbs_tally::set("vmix/pgm", "VISION MIXER · PGM", "VISION MIXER", json!(m.pgm), "tap");
    wbs_tally::set("vmix/pvw", "VISION MIXER · PVW", "VISION MIXER", json!(m.pvw), "tap");
}

/// Sends requests to FlowXer (or an IS-05 receiver) and keeps the outcome. Called without the lock.
fn send_all(link: &Link, reqs: &[engine::Req]) -> (bool, String) {
    let mut err = String::new();
    let mut fx_ok = None;
    for r in reqs {
        match flowxer::send(link, r) {
            Ok(_) => {
                if matches!(r.to, engine::To::Flowxer(_)) {
                    fx_ok = Some(true);
                }
            }
            Err(e) => {
                wbs_log::log_limited(wbs_log::Level::Warn, "vmix", "send", Duration::from_secs(10), &format!("{} {}: {e}", r.method, flowxer::url(link, &r.to)));
                if matches!(r.to, engine::To::Flowxer(_)) {
                    fx_ok = Some(false);
                }
                err = e;
            }
        }
    }
    (fx_ok.unwrap_or(true), err)
}

/// POST /api/vmix. Why: each key of the face, each parameter, each macro step comes here.
pub fn post(d: &Map<String, Value>) -> Result<Value, String> {
    post_from(d, false)
}

/// Applies a body; `from_macro`: a macro's own step (it is not recorded again).
fn post_from(d: &Map<String, Value>, from_macro: bool) -> Result<Value, String> {
    // the macro keys and the link are the Tap's own; they send nothing to the mixer
    if let Some(mv) = d.get("macro") {
        return macro_key(mv, d);
    }
    // the AUDIO FOLLOW's settings are the Tap's own too
    if follow::AudioFollow::is_follow_body(d) {
        let mut state = lock();
        if state.follow.apply(d)? {
            store::save(&state.m, &state.link, &state.follow);
            follow_thread::save_statebase(&state.follow);
            follow_thread::publish(&state.follow);
        }
        return Ok(reply(&state));
    }
    if let Some(l) = d.get("link").and_then(Value::as_object) {
        let mut s = lock();
        if let Some(b) = l.get("base").and_then(Value::as_str) {
            if !b.starts_with("http://") {
                return Err("link.base: http://host:port/api/v1".into());
            }
            s.link.base = b.trim_end_matches('/').into();
        }
        if let Some(t) = l.get("token").and_then(Value::as_str) {
            s.link.token = t.into();
        }
        if let Some(e) = l.get("enabled").and_then(Value::as_bool) {
            s.link.enabled = e;
        }
        s.online = false;
        store::save(&s.m, &s.link, &s.follow);
        return Ok(reply(&s));
    }
    let (reqs, link) = {
        let mut s = lock();
        let reqs = s.m.apply(d)?;
        // REC: every body that drives the mixer, with the time since the step before (the first at 0)
        if s.m.recording > 0 && !from_macro && !reqs.is_empty() {
            let now = Instant::now();
            let dt = s.rec_at.map_or(0, |t| now.duration_since(t).as_millis() as u64);
            s.rec_at = Some(now);
            let r = s.m.recording;
            if s.m.macros[r - 1].steps.len() < engine::MACRO_STEPS {
                s.m.macros[r - 1].steps.push((dt, Value::Object(d.clone())));
            }
        }
        publish(&s.m);
        follow_thread::publish(&s.follow);
        store::save(&s.m, &s.link, &s.follow);
        let link = s.link.clone();
        if link.enabled && !reqs.is_empty() {
            s.keys_sent += 1;
            s.keys_on_the_way += 1;
        }
        (reqs, link)
    };
    if link.enabled && !reqs.is_empty() {
        let (ok, err) = send_all(&link, &reqs);
        let mut s = lock();
        s.keys_on_the_way -= 1;
        s.online = ok;
        s.error = err;
    }
    Ok(status())
}

/// {"macro": m, "record": bool | "play": true | "clear": true}. Why: MACRO REC / PLAY on the X735.
fn macro_key(mv: &Value, d: &Map<String, Value>) -> Result<Value, String> {
    let m = mv.as_u64().filter(|m| (1..=MACROS as u64).contains(m)).ok_or(format!("macro: 1 … {MACROS}"))? as usize;
    let t = |k: &str| d.get(k).is_some_and(|v| v.as_bool() == Some(true));
    {
        let mut s = lock();
        if let Some(r) = d.get("record").and_then(Value::as_bool) {
            if r {
                s.m.macros[m - 1].steps.clear();
                s.m.recording = m;
                s.rec_at = None;
            } else if s.m.recording == m {
                s.m.recording = 0;
            }
        }
        if t("clear") {
            s.m.macros[m - 1].steps.clear();
        }
        if t("play") {
            if s.m.playing != 0 {
                return Err("a macro is playing".into());
            }
            if s.m.recording == m {
                s.m.recording = 0;
            }
            let steps = s.m.macros[m - 1].steps.clone();
            s.m.playing = m;
            wbs_plugin::spawn_named("vmix-macro", move || {
                for (dt, b) in steps {
                    // a pause as recorded, at most 5 s
                    std::thread::sleep(Duration::from_millis(dt.min(5000)));
                    if let Some(o) = b.as_object() {
                        if let Err(e) = post_from(o, true) {
                            wbs_log::warn("vmix", &format!("macro {m}: {e}"));
                        }
                    }
                }
                lock().m.playing = 0;
            });
        }
        store::save(&s.m, &s.link, &s.follow);
    }
    Ok(status())
}

/// True once `start` ran. Why: the host may call it twice.
static STARTED: AtomicBool = AtomicBool::new(false);

/// Starts the readback: GET /console every 250 ms while the link is on (1 s while FlowXer is away), so the keys
/// show what someone else did on FlowXer's own GUI. Why: the tallies must be right whoever cut.
pub fn start() {
    if STARTED.swap(true, Ordering::AcqRel) {
        return;
    }
    publish(&lock().m);
    follow_thread::start();
    wbs_plugin::spawn_named("vmix-readback", || loop {
        let (link, sent_before, settled_before) = {
            let s = lock();
            (s.link.clone(), s.keys_sent, s.keys_on_the_way == 0)
        };
        if !link.enabled {
            std::thread::sleep(Duration::from_secs(1));
            continue;
        }
        let got = flowxer::get(&link, "/console");
        let keyers = got.as_ref().ok().and_then(|_| flowxer::get(&link, "/keyers").ok());
        let online = {
            let mut s = lock();
            match &got {
                Ok(c) => {
                    let mut c = c.clone();
                    if let Some(k) = keyers.filter(|k| k.is_array()) {
                        c["keyers"] = k;
                    }
                    // an answer read while a key was on its way may be older than that key: the next poll reads it
                    let current = settled_before && s.keys_sent == sent_before;
                    if current && s.m.readback(&c) {
                        publish(&s.m);
                        follow_thread::publish(&s.follow);
                    }
                    s.online = true;
                }
                Err(e) => {
                    if s.online {
                        wbs_log::warn("vmix", &format!("FlowXer away: {e}"));
                    }
                    s.online = false;
                    s.error = e.clone();
                }
            }
            s.online
        };
        std::thread::sleep(Duration::from_millis(if online { 250 } else { 1000 }));
    });
}

/// The modules as devices (GET /api/plugins, BCP-008). Why: the device list shows the mixer and whether it answers.
pub fn devices() -> Vec<wbs_plugin::Device> {
    let s = lock();
    vec![wbs_plugin::Device {
        id: "vmix".into(),
        label: "X730 VISION MIXER".into(),
        kind: "vision-mixer".into(),
        on: s.online,
        endpoints: vec!["/api/vmix".into(), "/api/vmix/tally".into()],
        extra: json!({"flowxer": s.link.base, "panel": s.m.panel, "pgm": s.m.pgm, "pvw": s.m.pvw}),
        ..Default::default()
    }]
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    /// GET has 28 sources, PGM 1 and PVW 2 by default, and the tally reply names them.
    #[test]
    fn status_and_tally() {
        let s = super::status();
        assert_eq!(s["sources"].as_array().unwrap().len(), 28);
        assert_eq!(s["patterns"].as_array().unwrap().len(), 23);
        let t = super::tally_status();
        assert!(t["pgm"]["n"].is_u64() && t["program"].is_array());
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
        // REC, a cut, stop: one step recorded
        super::post(json!({"macro": 2, "record": true}).as_object().unwrap()).unwrap();
        super::post(json!({"cut": true}).as_object().unwrap()).unwrap();
        let s = super::post(json!({"macro": 2, "record": false}).as_object().unwrap()).unwrap();
        assert_eq!(s["macros"][1]["steps"], 1);
        assert_eq!(s["recording"], 0);
        assert!(super::post(json!({"link": {"base": "ftp://x"}}).as_object().unwrap()).is_err());
    }
}
