// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The command journal: while SPROCKETS records, every command for the console, the router and the intercom is written
//! as one line of an EDL (edit decision list) in JSON (JavaScript Object Notation) Lines, beside the audio
//! (XTM (Ward-Beck XTM console) #347). GET /api/journal reads it.
//!
//! Why here: the host is the one place that sees every POST from every window and script. A command is written as it
//! came, so a press and its release are two lines, however short the press. Changes made inside the Tap (LOGIC,
//! automation) come as no POST and are not written.
//!
//! The file, `<first audio file of the take>.edl.jsonl`, one JSON object on each line:
//! - `header`: the format and its version, and when the journal was opened.
//! - `keyframe`: the state of the console, router and intercom at the start (the answers of their GET routes).
//! - `event`: `n` (1, 2 …), the time, `path` and `body` of the command, `from` (the client).
//! - `end`: the take stopped. Without it the Tap stopped first.
//!
//! The time of a line: `utc` (UTC (Coordinated Universal Time) as hours:minutes:seconds.milliseconds), `time_reference`
//! (samples at 48 kHz since UTC midnight, the number of the `bext` chunk of the SPROCKETS Broadcast WAVE files) and
//! `tai` (TAI (International Atomic Time) seconds).
//!
//! Secrets: only the routes of COMMAND_ROUTES are written, and in them the value of each field that is named like a
//! secret is replaced.
//!
//! In a split Tap the supervisor writes the journal (it sees each POST once); the racks write nothing.
//!
//! What no POST carries is not written: what LOGIC, automation and the hardware control surfaces set inside the Tap.
//! Any command starts the watch for a take, because a capture can also be started without POST /api/sprockets (POST
//! /api/params). A capture started inside the Tap is journalled from the first command that follows.

use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};
use wbs_plugin::Reply;

/// The routes whose POST is a command of the console, the router, the intercom or the recorder.
pub const COMMAND_ROUTES: [&str; 20] = [
    "/api/faders", "/api/racks", "/api/racks/gang", "/api/inserts", "/api/matrix", "/api/pods", "/api/premix", "/api/radiomix",
    "/api/a566", "/api/snapshot", "/api/params", "/api/params/undo",
    "/api/router", "/api/receiver",
    "/api/coms", "/api/coms/talk", "/api/telephone", "/api/paging",
    "/api/sprockets", "/api/vrouter",
];
/// The GET routes whose answers make the keyframe. A route that this Tap does not have is left out.
const KEYFRAME_ROUTES: [&str; 6] = ["/api/faders", "/api/racks", "/api/router", "/api/matrix", "/api/inserts", "/api/coms"];
/// A field whose name holds one of these words is a secret.
const SECRET_NAMES: [&str; 5] = ["password", "passphrase", "secret", "token", "credential"];
/// Seconds that TAI is ahead of UTC.
const ATOMIC_OFFSET: u64 = 37;
/// How often SPROCKETS is asked while a take is waited for or runs.
const LOOK: Duration = Duration::from_millis(250);
/// The looks in a row that SPROCKETS may give no answer (a busy or restarting rack) before the journal of a take closes.
const MOST_MISSED_LOOKS: u32 = 40;
/// The most events that one GET gives.
const MOST_EVENTS: usize = 500;

/// The journal of one take. Why: apart from the globals, so that the tests can write one.
struct Journal {
    file: File,
    path: PathBuf,
    events: u64,
}

/// Gives the three forms of one instant that each line carries.
fn stamp(at: SystemTime) -> Map<String, Value> {
    let since = at.duration_since(UNIX_EPOCH).unwrap_or_default();
    let (seconds, microseconds) = (since.as_secs(), since.subsec_micros() as u64);
    let of_day = seconds % 86400;
    let mut fields = Map::new();
    fields.insert("utc".into(), json!(format!("{:02}:{:02}:{:02}.{:03}", of_day / 3600, of_day / 60 % 60, of_day % 60, microseconds / 1000)));
    fields.insert("time_reference".into(), json!(of_day * 48000 + microseconds * 48 / 1000));
    fields.insert("tai".into(), json!(format!("{}.{microseconds:06}", seconds + ATOMIC_OFFSET)));
    fields
}

/// Tells if a field of this name holds a secret.
fn secret(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    SECRET_NAMES.iter().any(|word| name.contains(word))
}

/// Replaces every secret in `value`: a field named like one, and the `value` beside a `path` or `key` that names one
/// (the form of POST /api/params).
fn redact(value: &mut Value) {
    match value {
        Value::Object(fields) => {
            let names_a_secret = ["path", "key"].iter().any(|field| fields.get(*field).and_then(Value::as_str).is_some_and(secret));
            for (name, field) in fields.iter_mut() {
                if secret(name) || (names_a_secret && name == "value") {
                    *field = json!("[redacted]");
                } else {
                    redact(field);
                }
            }
        }
        Value::Array(items) => items.iter_mut().for_each(redact),
        _ => {}
    }
}

impl Journal {
    /// Opens (or continues) the journal file and writes its header.
    fn open(path: PathBuf, at: SystemTime) -> std::io::Result<Journal> {
        let file = std::fs::OpenOptions::new().create(true).append(true).open(&path)?;
        let mut journal = Journal { file, path, events: 0 };
        journal.line("header", at, json!({"format": "wbs-command-journal", "version": 1}))?;
        Ok(journal)
    }

    /// Writes one line. Why one write for each line: a Tap that stops leaves whole lines.
    fn line(&mut self, kind: &str, at: SystemTime, rest: Value) -> std::io::Result<()> {
        let mut fields = stamp(at);
        fields.insert("type".into(), json!(kind));
        if let Value::Object(rest) = rest {
            fields.extend(rest);
        }
        let mut text = Value::Object(fields).to_string();
        text.push('\n');
        self.file.write_all(text.as_bytes())
    }

    /// Writes one command.
    fn event(&mut self, at: SystemTime, path: &str, body: &[u8], from: &str) -> std::io::Result<()> {
        let mut body: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
        redact(&mut body);
        self.events += 1;
        self.line("event", at, json!({"n": self.events, "path": path, "body": body, "from": from}))
    }
}

/// The journal that is open, and the file and count of the last one.
struct State {
    open: Option<Journal>,
    last: Option<(PathBuf, u64)>,
    /// True while the watch thread runs; `asked` counts the commands, so that none is missed.
    watched: bool,
    asked: u64,
}

static STATE: Mutex<State> = Mutex::new(State { open: None, last: None, watched: false, asked: 0 });

fn state() -> MutexGuard<'static, State> {
    STATE.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Gives the HTTP (HyperText Transfer Protocol) status of an answer.
pub fn status_of(reply: &Reply) -> u16 {
    match reply {
        Reply::Empty(status) | Reply::Json(status, _) | Reply::Raw(status, _, _) => *status,
        Reply::Html(_) => 200,
    }
}

/// Appends a command to the open journal; a journal that cannot be written is closed and said so.
fn append(state: &mut State, at: SystemTime, path: &str, body: &[u8], from: &str) {
    if let Some(journal) = state.open.as_mut() {
        if let Err(error) = journal.event(at, path, body, from) {
            wbs_log::error("journal", &format!("{}: {error}: the journal stops", journal.path.display()));
            state.open = None;
        }
    }
}

/// Hears each POST that the Tap answered with `status`, received at `at`. A refused command changed nothing and is not
/// written. A command starts the watch for a take.
pub fn heard(path: &str, body: &[u8], from: &str, at: SystemTime, status: u16) {
    if status >= 400 || !COMMAND_ROUTES.contains(&path) {
        return;
    }
    let mut state = state();
    append(&mut state, at, path, body, from);
    state.asked += 1;
    if !state.watched {
        state.watched = true;
        wbs_common::spawn_named("journal-watch", watch);
    }
}

/// Gives the answer of a GET route as JSON, or None.
fn answer_of(path: &str) -> Option<Value> {
    match crate::http::do_get(path, "") {
        // Raw: the answer of a rack, as the supervisor of a split Tap gets it.
        Ok(Reply::Json(200, body) | Reply::Raw(200, _, body)) => serde_json::from_slice(&body).ok(),
        _ => None,
    }
}

/// What the status of SPROCKETS says of a take.
#[derive(Debug, PartialEq)]
enum Take {
    /// No capture and no A/V (audio and video) record: nothing to wait for.
    None,
    /// Asked for, and no file yet (it waits for IN, or for the start of the A/V take).
    Coming,
    /// Rolling: the journal beside its first audio file.
    Rolling(PathBuf),
}

fn take_of(status: &Value) -> Take {
    let state = status["state"].as_str().unwrap_or("off");
    if state == "off" && !status["av"]["running"].as_bool().unwrap_or(false) {
        return Take::None;
    }
    let audio = status["files"].as_array().into_iter().flatten().find(|file| file["open"].as_bool() == Some(true)).and_then(|file| file["path"].as_str());
    match audio {
        Some(audio) if state == "roll" => Take::Rolling(Path::new(audio).with_extension("edl.jsonl")),
        _ => Take::Coming,
    }
}

/// Opens the journal of a take that starts to roll, writes its keyframe, and closes it when the take stops.
fn watch() {
    let mut missed_looks = 0;
    loop {
        let asked = state().asked;
        let take = answer_of("/api/sprockets").map(|status| take_of(&status));
        missed_looks = if take.is_some() { 0 } else { missed_looks + 1 };
        // No answer says nothing about a take whose journal is open: look again.
        if take.is_none() && missed_looks < MOST_MISSED_LOOKS && state().open.is_some() {
            std::thread::sleep(LOOK);
            continue;
        }
        match take {
            Some(Take::Rolling(path)) => {
                if state().open.is_none() && begin(path).is_err() {
                    break;
                }
            }
            Some(Take::Coming) => {}
            Some(Take::None) | None => {
                let mut state = state();
                if state.asked == asked {
                    if let Some(mut journal) = state.open.take() {
                        let _ = journal.line("end", SystemTime::now(), json!({"events": journal.events}));
                        state.last = Some((journal.path, journal.events));
                    }
                    state.watched = false;
                    return;
                }
            }
        }
        std::thread::sleep(LOOK);
    }
    state().watched = false;
}

/// Opens the journal at `path` and writes the keyframe. Commands that come while the state is read are written too.
fn begin(path: PathBuf) -> std::io::Result<()> {
    let at = SystemTime::now();
    let journal = Journal::open(path.clone(), at).inspect_err(|error| wbs_log::error("journal", &format!("{}: {error}", path.display())))?;
    state().open = Some(journal);
    let mut routes: Map<String, Value> = KEYFRAME_ROUTES.iter().filter_map(|route| answer_of(route).map(|answer| (route.to_string(), answer))).collect();
    routes.values_mut().for_each(redact);
    if let Some(journal) = state().open.as_mut() {
        journal.line("keyframe", at, json!({"state": routes}))?;
    }
    wbs_log::info("journal", &format!("the commands of this take go to {}", path.display()));
    Ok(())
}

/// Gives the events of the journal at `path` after number `after`, at most MOST_EVENTS. The numbers start again when a
/// journal was continued, so only the lines after the last header count.
fn events_after(path: &Path, after: u64) -> Vec<Value> {
    let Ok(file) = File::open(path) else { return Vec::new() };
    let mut events = Vec::new();
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        let Ok(line) = serde_json::from_str::<Value>(&line) else { continue };
        match line["type"].as_str() {
            Some("header") => events.clear(),
            Some("event") if line["n"].as_u64().unwrap_or(0) > after && events.len() < MOST_EVENTS => events.push(line),
            _ => {}
        }
    }
    events
}

/// GET /api/journal?after=n: {recording, file, count, events: the events after number n}, of the take that rolls or of
/// the last one since the Tap started.
pub fn get(query: &str) -> Reply {
    let after = wbs_plugin::reply::qs_first(query, "after").and_then(|text| text.parse().ok()).unwrap_or(0);
    let (recording, journal) = {
        let state = state();
        match &state.open {
            Some(journal) => (true, Some((journal.path.clone(), journal.events))),
            None => (false, state.last.clone()),
        }
    };
    let (file, count, events) = match journal {
        Some((path, count)) => (json!(path.display().to_string()), count, events_after(&path, after)),
        None => (Value::Null, 0, Vec::new()),
    };
    wbs_plugin::json_reply(&json!({"recording": recording, "file": file, "count": count, "events": events}))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("wbs-journal-{}-{name}.edl.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&path);
        path
    }

    /// A press and its release are two lines however close they are, and the reading starts after the number asked.
    #[test]
    fn a_press_and_its_release_are_both_kept() {
        let path = scratch("press");
        let at = UNIX_EPOCH + Duration::new(20000 * 86400 + 50602, 500_000_000);
        let mut journal = Journal::open(path.clone(), at).unwrap();
        journal.event(at, "/api/coms/talk", br#"{"station": 1, "talk": true}"#, "turret").unwrap();
        journal.event(at, "/api/coms/talk", br#"{"station": 1, "talk": false}"#, "turret").unwrap();
        let events = events_after(&path, 0);
        assert_eq!(events.len(), 2);
        assert_eq!((events[0]["body"]["talk"].clone(), events[1]["body"]["talk"].clone()), (json!(true), json!(false)));
        assert_eq!(events[0]["utc"], "14:03:22.500");
        assert_eq!(events[0]["time_reference"], json!(50602u64 * 48000 + 24000));
        assert_eq!(events[0]["tai"], format!("{}.500000", 20000u64 * 86400 + 50602 + 37));
        assert_eq!(events_after(&path, 1).len(), 1);
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn secrets_are_not_written() {
        let path = scratch("secrets");
        let mut journal = Journal::open(path.clone(), SystemTime::now()).unwrap();
        journal.event(SystemTime::now(), "/api/telephone", br#"{"line": 1, "password": "hunter2", "more": [{"api_token": "hunter3"}]}"#, "page").unwrap();
        journal.event(SystemTime::now(), "/api/params", br#"{"path": "obs/1/password", "value": "hunter4"}"#, "page").unwrap();
        let text = std::fs::read_to_string(&path).unwrap();
        assert!(!text.contains("hunter"), "{text}");
        assert!(text.contains(r#""line":1"#));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn the_take_of_the_status() {
        let file = json!([{"path": "/audio/2026-12-27/2026-12-27 14-00-00.wav", "open": true}]);
        assert_eq!(take_of(&json!({"state": "off", "av": {"running": false}, "files": file})), Take::None);
        assert_eq!(take_of(&json!({"state": "wait", "files": []})), Take::Coming);
        assert_eq!(take_of(&json!({"state": "off", "av": {"running": true}})), Take::Coming);
        assert_eq!(take_of(&json!({"state": "roll", "files": file})), Take::Rolling("/audio/2026-12-27/2026-12-27 14-00-00.edl.jsonl".into()));
    }

    /// Neither a refused command nor a route that is no command (a page's heartbeat) starts a watch.
    #[test]
    fn only_accepted_commands_are_heard() {
        heard("/api/sprockets", b"{}", "page", SystemTime::now(), 409);
        heard("/api/heartbeat", b"{}", "page", SystemTime::now(), 200);
        assert_eq!(state().asked, 0);
    }
}
