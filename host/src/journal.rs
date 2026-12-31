// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The command journal: while SPROCKETS records, every command for the console, the router and the intercom is written
//! as one line of an EDL (edit decision list) in JSON (JavaScript Object Notation) Lines, beside the audio
//! (XTM (Ward-Beck XTM console) #347). GET /api/journal reads it.
//!
//! Why here: the host is where the POSTs of the windows and scripts arrive. A command is written as it came, so a press
//! and its release are two lines, however short the press. A GET that sets a rack (GET /api/racks/<id>?<settings>) is
//! written as the POST /api/racks that does the same.
//!
//! The file, `<audio file>.edl.jsonl` (the audio file that is written when the journal opens: the first of the take,
//! when the journal opens with the take), one JSON object on each line:
//! - `header`: the format and its version, and when the journal was opened.
//! - `keyframe`: the state of the console, router and intercom at the start (the answers of their GET routes). The
//!   parameters come in a second `keyframe` line a moment later; a take that stops before then has none.
//! - `event`: `n` (1, 2 …), the time, `path` and `body` of the command, `from` (the client). The commands that came
//!   while no journal was open yet stand before the keyframe, which may hold them already.
//! - `audio`: an audio file of the take, once for each: `uuid` (Universally Unique Identifier) and `file`, its name then.
//!   Why: a file can be renamed or moved; GET /api/sprockets/asset?uuid= still finds it. A SPROCKETS older than the
//!   identifiers gives no such line.
//! - `end`: the take stopped. Without it the Tap stopped first, or the file could not be written.
//!
//! The time of a line: `utc` (UTC (Coordinated Universal Time) as hours:minutes:seconds.milliseconds), `time_reference`
//! (samples at 48 kHz since UTC midnight, the number of the `bext` chunk of the SPROCKETS Broadcast WAVE files) and
//! `tai` (TAI (International Atomic Time) seconds).
//!
//! Secrets: only the routes of COMMAND_ROUTES are written, and in them the value of each field that is named like a
//! secret is replaced, and the keypad digits of a telephone call (they can be a PIN (personal identification number)).
//!
//! In a split Tap the supervisor writes the journal (it sees each POST once); the racks write nothing.
//!
//! Not written: what is set inside the Tap without a POST to the host (LOGIC, automation, hardware control surfaces,
//! network control protocols).
//! Any command starts the watch for a take, because a capture can also be started without POST /api/sprockets (POST
//! /api/params). A capture started inside the Tap is journalled from the first command that follows.
//!
//! A new take is told from the running one by the status of SPROCKETS: nothing rolls, or the audio file of the last look
//! closed sooner than a cut closes it. The commands of the one look before the change stay in the journal of the old take.

use std::collections::VecDeque;
use std::fs::File;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};
use wbs_plugin::reply::unquote_plus;
use wbs_plugin::Reply;

/// The routes whose POST is a command of the console, the router, the intercom or the recorder.
pub const COMMAND_ROUTES: [&str; 23] = [
    "/api/faders", "/api/racks", "/api/racks/gang", "/api/inserts", "/api/matrix", "/api/pods", "/api/premix", "/api/radiomix",
    "/api/a566", "/api/snapshot", "/api/params", "/api/params/undo",
    "/api/router", "/api/receiver", "/api/set_source", "/api/toggle", "/api/reset_all",
    "/api/coms", "/api/coms/talk", "/api/telephone", "/api/paging",
    "/api/sprockets", "/api/vrouter",
];
/// The GET routes whose answers make the keyframe. A route that this Tap does not have is left out.
const KEYFRAME_ROUTES: [&str; 12] = [
    "/api/faders", "/api/racks", "/api/router", "/api/matrix", "/api/inserts", "/api/coms",
    "/api/pods", "/api/premix", "/api/radiomix", "/api/a566", "/api/snapshot", "/api/vrouter",
];
/// The last part of the keyframe, read on its own thread: its answer is some megabytes and takes seconds on a loaded
/// computer, and the watcher of the take must not wait for it.
const PARAMETERS_ROUTE: &str = "/api/params";
/// The fields of a parameter that the keyframe keeps.
const PARAMETER_FIELDS: [&str; 6] = ["path", "module", "label", "kind", "unit", "value"];
/// A field whose name holds one of these words is a secret.
const SECRET_NAMES: [&str; 5] = ["password", "passphrase", "secret", "token", "credential"];
/// Seconds that TAI is ahead of UTC.
const ATOMIC_OFFSET: u64 = 37;
/// How often SPROCKETS is asked while a take is waited for or runs.
const LOOK: Duration = Duration::from_millis(250);
/// The looks in a row that SPROCKETS may give no answer (a busy or restarting rack) before the journal of a take closes.
const MOST_MISSED_LOOKS: u32 = 40;
/// The looks in a row that SPROCKETS may roll with no audio file open (the first file opens a little after the roll
/// begins) before the capture counts as one with nothing armed, and the held commands are dropped.
const MOST_EMPTY_LOOKS: u32 = 40;
/// The most events that one GET gives.
const MOST_EVENTS: usize = 500;
/// The most commands that wait for a journal to open; the oldest go first.
const MOST_HELD: usize = 500;
/// How long an audio file of SPROCKETS stays open after a cut (the overlap of two files).
const OVERLAP: Duration = Duration::from_secs(1);

/// The journal of one take. Why: apart from the globals, so that the tests can write one.
struct Journal {
    file: File,
    path: PathBuf,
    events: u64,
    /// The identifiers of the audio files that have their line.
    audio: Vec<String>,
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
        let mut journal = Journal { file, path, events: 0, audio: Vec::new() };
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

    /// Writes the line of each audio file (identifier, path) that has none yet.
    fn audio(&mut self, at: SystemTime, files: &[(String, String)]) -> std::io::Result<()> {
        for (identifier, path) in files {
            if !self.audio.contains(identifier) {
                let name = Path::new(path).file_name().map(|name| name.to_string_lossy());
                self.line("audio", at, json!({"uuid": identifier, "file": name}))?;
                self.audio.push(identifier.clone());
            }
        }
        Ok(())
    }

    /// Writes one command.
    fn event(&mut self, at: SystemTime, path: &str, body: &[u8], from: &str) -> std::io::Result<()> {
        let mut body: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
        redact(&mut body);
        if path == "/api/telephone" {
            if let Some(digits) = body.get_mut("digits") {
                *digits = json!("[redacted]");
            }
        }
        self.line("event", at, json!({"n": self.events + 1, "path": path, "body": body, "from": from}))?;
        self.events += 1;
        Ok(())
    }
}

/// A command that no journal was open for.
struct Held {
    at: SystemTime,
    path: String,
    body: Vec<u8>,
    from: String,
}

/// The journal that is open, and the file and count of the last one.
struct State {
    open: Option<Journal>,
    last: Option<(PathBuf, u64)>,
    /// The commands since the last look that saw no take roll: the journal that opens next starts with them.
    held: VecDeque<Held>,
    /// True while the watch thread runs; `asked` counts the commands, so that none is missed.
    watched: bool,
    asked: u64,
}

impl State {
    const fn new() -> State {
        State { open: None, last: None, held: VecDeque::new(), watched: false, asked: 0 }
    }

    /// Closes the open journal with its end line.
    fn close(&mut self) {
        if let Some(mut journal) = self.open.take() {
            let _ = journal.line("end", SystemTime::now(), json!({"events": journal.events}));
            self.last = Some((journal.path, journal.events));
        }
    }

    /// Drops the commands that came before `at`: a look asked then saw no take roll.
    fn forget_before(&mut self, at: SystemTime) {
        self.held.retain(|command| command.at >= at);
    }

    /// Takes `journal` as the open one and writes the held commands into it.
    fn start(&mut self, journal: Journal) {
        self.open = Some(journal);
        for command in std::mem::take(&mut self.held) {
            append(self, command.at, &command.path, &command.body, &command.from);
        }
    }
}

static STATE: Mutex<State> = Mutex::new(State::new());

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
            state.last = Some((journal.path.clone(), journal.events));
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
    if state.open.is_some() {
        append(&mut state, at, path, body, from);
    } else {
        if state.held.len() == MOST_HELD {
            state.held.pop_front();
        }
        state.held.push_back(Held { at, path: path.into(), body: body.into(), from: from.into() });
    }
    state.asked += 1;
    if !state.watched {
        state.watched = true;
        wbs_common::spawn_named("journal-watch", watch);
    }
}

/// Gives the body of the POST /api/racks that does what GET /api/racks/<id>?<query> does (apps/racks/src/plugin.rs
/// `by_url`, which reads the same query); None when the GET sets nothing.
fn rack_command(path: &str, query: &str) -> Option<Value> {
    let id = path.strip_prefix("/api/racks/").filter(|id| !["", "flows", "gang"].contains(id))?;
    let mut fields = Map::new();
    let mut settings = Map::new();
    for part in query.split('&').filter(|part| !part.is_empty()) {
        let (name, text) = part.split_once('=').unwrap_or((part, ""));
        let (name, text) = (unquote_plus(name), unquote_plus(text));
        let value = match text.as_str() {
            "true" | "on" => Value::Bool(true),
            "false" | "off" => Value::Bool(false),
            _ => text.parse::<f64>().ok().and_then(serde_json::Number::from_f64).map_or_else(|| Value::String(text.clone()), Value::Number),
        };
        match name.as_str() {
            "source" | "key" => fields.insert(name, Value::String(text)),
            "on" | "key_db" => fields.insert(name, value),
            _ => settings.insert(name, value),
        };
    }
    if !settings.is_empty() {
        fields.insert("settings".into(), Value::Object(settings));
    }
    if fields.is_empty() {
        return None;
    }
    fields.insert("id".into(), Value::String(unquote_plus(id)));
    Some(Value::Object(fields))
}

/// Hears each GET that the Tap answered with `status`: one that sets a rack is a command like a POST /api/racks.
pub fn heard_get(path: &str, query: &str, from: &str, at: SystemTime, status: u16) {
    if let Some(body) = rack_command(path, query) {
        heard("/api/racks", body.to_string().as_bytes(), from, at, status);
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
    /// Asked for, and not rolling (it waits for IN, or for the start of the A/V take).
    Coming,
    /// Rolling: its open audio files, the newest first (none for a moment at the start).
    Rolling(Vec<PathBuf>),
}

fn take_of(status: &Value) -> Take {
    let state = status["state"].as_str().unwrap_or("off");
    if state == "off" && !status["av"]["running"].as_bool().unwrap_or(false) {
        return Take::None;
    }
    if state != "roll" {
        return Take::Coming;
    }
    let files = status["files"].as_array().into_iter().flatten().filter(|file| file["open"].as_bool() == Some(true));
    Take::Rolling(files.filter_map(|file| file["path"].as_str()).map(PathBuf::from).collect())
}

/// Gives the open audio files of the status of SPROCKETS that have an identifier: (identifier, path).
fn open_audio(status: &Value) -> Vec<(String, String)> {
    let files = status["files"].as_array().into_iter().flatten().filter(|file| file["open"].as_bool() == Some(true));
    files.filter_map(|file| Some((file["uuid"].as_str()?.to_string(), file["path"].as_str()?.to_string()))).collect()
}

/// Writes the audio files of the running take in the open journal, if there is one.
fn note_audio(at: SystemTime, files: &[(String, String)]) {
    if let Some(journal) = state().open.as_mut() {
        if let Err(error) = journal.audio(at, files) {
            wbs_log::error("journal", &format!("{}: {error}", journal.path.display()));
        }
    }
}

/// What the watch does after one look.
#[derive(Debug, PartialEq)]
enum Step {
    /// Nothing changes.
    Keep,
    /// A journal opens at this path; an open one belongs to an older take and closes first.
    Begin(PathBuf),
    /// Nothing rolls: an open journal closes.
    Close,
    /// Nothing to wait for: an open journal closes and the watch ends.
    End,
}

/// What the watch remembers from look to look.
#[derive(Default)]
struct Watch {
    missed_looks: u32,
    /// The looks in a row that saw SPROCKETS roll with no audio file open.
    empty_looks: u32,
    /// The open audio files of the last look that saw any, and when that look was asked.
    audio: Vec<PathBuf>,
    seen_at: Option<Instant>,
}

impl Watch {
    /// Tells what to do with the answer to a look that was asked at `asked_at` and answered at `answered_at`.
    fn step(&mut self, take: Option<Take>, journal_open: bool, asked_at: Instant, answered_at: Instant) -> Step {
        let Some(take) = take else {
            // No answer says nothing about a take whose journal is open: look again.
            self.missed_looks += 1;
            return if journal_open && self.missed_looks < MOST_MISSED_LOOKS { Step::Keep } else { Step::End };
        };
        self.missed_looks = 0;
        self.empty_looks = if matches!(&take, Take::Rolling(audio) if audio.is_empty()) { self.empty_looks + 1 } else { 0 };
        match take {
            Take::None => Step::End,
            Take::Coming => Step::Close,
            Take::Rolling(audio) => {
                let Some(newest) = audio.first() else {
                    return if !journal_open && self.empty_looks > MOST_EMPTY_LOOKS { Step::Close } else { Step::Keep };
                };
                // A cut leaves the old file open for OVERLAP, and two quick cuts leave two new files open. One file that
                // is new, sooner than that, is a capture that stopped and started between the looks.
                let another_take = audio.len() == 1
                    && !self.audio.contains(newest)
                    && self.seen_at.is_some_and(|seen_at| answered_at.duration_since(seen_at) < OVERLAP);
                let begin = !journal_open || another_take;
                let path = newest.with_extension("edl.jsonl");
                self.audio = audio;
                self.seen_at = Some(asked_at);
                if begin { Step::Begin(path) } else { Step::Keep }
            }
        }
    }
}

/// Opens the journal of a take that starts to roll, writes its keyframe, and closes it when the take stops.
fn watch() {
    let mut watch = Watch::default();
    loop {
        let asked = state().asked;
        let (asked_at, asked_time) = (Instant::now(), SystemTime::now());
        let status = answer_of("/api/sprockets");
        let audio = status.as_ref().map(open_audio).unwrap_or_default();
        let take = status.map(|status| take_of(&status));
        let journal_open = state().open.is_some();
        match watch.step(take, journal_open, asked_at, Instant::now()) {
            Step::Keep => {}
            Step::Begin(path) => {
                state().close();
                if begin(path).is_err() {
                    break;
                }
            }
            Step::Close => {
                let mut state = state();
                state.close();
                state.forget_before(asked_time);
            }
            Step::End => {
                let mut state = state();
                state.close();
                state.forget_before(asked_time);
                if state.asked == asked {
                    state.watched = false;
                    return;
                }
            }
        }
        note_audio(asked_time, &audio);
        std::thread::sleep(LOOK);
    }
    let mut state = state();
    state.held.clear();
    state.watched = false;
}

/// Gives the state for the keyframe: the answer of each route of KEYFRAME_ROUTES that `read` knows, without secrets.
fn keyframe(read: impl Fn(&str) -> Option<Value>) -> Map<String, Value> {
    let mut routes: Map<String, Value> = KEYFRAME_ROUTES.iter().filter_map(|route| read(route).map(|answer| (route.to_string(), answer))).collect();
    routes.values_mut().for_each(redact);
    routes
}

/// The part of the keyframe that PARAMETERS_ROUTE gives, without secrets.
fn parameters_keyframe(read: impl Fn(&str) -> Option<Value>) -> Option<Map<String, Value>> {
    let mut answer = read(PARAMETERS_ROUTE)?;
    redact(&mut answer);
    slim(&mut answer);
    Some(Map::from_iter([(PARAMETERS_ROUTE.to_string(), answer)]))
}

/// Adds the parameters to the journal at `path` as a second keyframe line, unless its take has stopped by then.
fn add_parameters(path: PathBuf) {
    let at = SystemTime::now();
    let Some(routes) = parameters_keyframe(answer_of) else { return };
    if let Some(journal) = state().open.as_mut().filter(|journal| journal.path == path) {
        if let Err(error) = journal.line("keyframe", at, json!({"state": routes})) {
            wbs_log::error("journal", &format!("{}: {error}", path.display()));
        }
    }
}

/// The answer of /api/params is some megabytes, mostly how each parameter is read and set. A reader of a take needs
/// the values, so the keyframe keeps of each parameter that can be set only what names and shows it.
fn slim(answer: &mut Value) {
    let Some(parameters) = answer.get_mut("params").and_then(Value::as_array_mut) else { return };
    parameters.retain(|parameter| !parameter["set"].is_null());
    for parameter in parameters.iter_mut().filter_map(Value::as_object_mut) {
        parameter.retain(|name, _| PARAMETER_FIELDS.contains(&name.as_str()));
    }
}

/// Opens the journal at `path` and writes the keyframe. Commands that come while the state is read are written too.
fn begin(path: PathBuf) -> std::io::Result<()> {
    let at = SystemTime::now();
    let journal = Journal::open(path.clone(), at).inspect_err(|error| wbs_log::error("journal", &format!("{}: {error}", path.display())))?;
    state().start(journal);
    let routes = keyframe(answer_of);
    if let Some(journal) = state().open.as_mut() {
        journal.line("keyframe", at, json!({"state": routes}))?;
    }
    wbs_log::information("journal", &format!("the commands of this take go to {}", path.display()));
    std::thread::spawn(move || add_parameters(path));
    Ok(())
}

/// What one reading of a journal gives.
#[derive(Default)]
struct Reading {
    /// The header: when the journal was opened.
    opened: Value,
    /// The state of the keyframe, by route.
    state: Value,
    /// The events after the number asked, at most MOST_EVENTS.
    events: Vec<Value>,
}

/// Puts the routes of one keyframe line into `state`.
fn add_state(state: &mut Value, more: Value) {
    match (state.as_object_mut(), more) {
        (Some(routes), Value::Object(more)) => routes.extend(more),
        (_, more) => *state = more,
    }
}

/// Reads the journal at `path`: its events after number `after`. The numbers start again when a journal was continued,
/// so only the lines after the last header count.
fn read_after(path: &Path, after: u64) -> Reading {
    let mut reading = Reading::default();
    let Ok(file) = File::open(path) else { return reading };
    for line in BufReader::new(file).lines().map_while(Result::ok) {
        let Ok(mut line) = serde_json::from_str::<Value>(&line) else { continue };
        match line["type"].as_str() {
            Some("header") => reading = Reading { opened: line, ..Reading::default() },
            Some("keyframe") => add_state(&mut reading.state, line["state"].take()),
            Some("event") if line["n"].as_u64().unwrap_or(0) > after && reading.events.len() < MOST_EVENTS => reading.events.push(line),
            _ => {}
        }
    }
    reading
}

/// GET /api/journal?after=n: {recording, file, count, events: the events after number n}, of the take that rolls or of
/// the last one since the Tap started. From the start (no n, or 0) it also gives `opened`, the header line, and `state`,
/// that of the keyframe.
pub fn get(query: &str) -> Reply {
    let after = wbs_plugin::reply::query_value(query, "after").and_then(|text| text.parse().ok()).unwrap_or(0);
    let (recording, journal) = {
        let state = state();
        match &state.open {
            Some(journal) => (true, Some((journal.path.clone(), journal.events))),
            None => (false, state.last.clone()),
        }
    };
    let (file, count, reading) = match journal {
        Some((path, count)) => (json!(path.display().to_string()), count, read_after(&path, after)),
        None => (Value::Null, 0, Reading::default()),
    };
    let mut answer = json!({"recording": recording, "file": file, "count": count, "events": reading.events});
    if after == 0 {
        answer["opened"] = reading.opened;
        answer["state"] = reading.state;
    }
    wbs_plugin::json_reply(&answer)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let path = std::env::temp_dir().join(format!("wbs-journal-{}-{name}.edl.jsonl", std::process::id()));
        let _ = std::fs::remove_file(&path);
        path
    }

    #[test]
    fn the_keyframe_keeps_the_values_of_the_parameters_that_can_be_set() {
        let listed = json!({"path": "a/1", "module": "a", "label": "One", "kind": "bool", "unit": "", "value": true, "set": {"path": "/api/a"}, "get": {}});
        let action = json!({"path": "a/2", "kind": "action", "set": null});
        let routes = parameters_keyframe(|_| Some(json!({"params": [listed, action]}))).unwrap();
        assert_eq!(routes["/api/params"]["params"], json!([{"path": "a/1", "module": "a", "label": "One", "kind": "bool", "unit": "", "value": true}]));
    }

    /// A press and its release are two lines however close they are, and the reading starts after the number asked.
    #[test]
    fn a_press_and_its_release_are_both_kept() {
        let path = scratch("press");
        let at = UNIX_EPOCH + Duration::new(20000 * 86400 + 50602, 500_000_000);
        let mut journal = Journal::open(path.clone(), at).unwrap();
        journal.event(at, "/api/coms/talk", br#"{"station": 1, "talk": true}"#, "turret").unwrap();
        journal.event(at, "/api/coms/talk", br#"{"station": 1, "talk": false}"#, "turret").unwrap();
        let events = read_after(&path, 0).events;
        assert_eq!(events.len(), 2);
        assert_eq!((events[0]["body"]["talk"].clone(), events[1]["body"]["talk"].clone()), (json!(true), json!(false)));
        assert_eq!(events[0]["utc"], "14:03:22.500");
        assert_eq!(events[0]["time_reference"], json!(50602u64 * 48000 + 24000));
        assert_eq!(events[0]["tai"], format!("{}.500000", 20000u64 * 86400 + 50602 + 37));
        assert_eq!(read_after(&path, 1).events.len(), 1);
        std::fs::remove_file(path).unwrap();
    }

    /// Why: the journal of a take leads to its audio by the identifier, whatever the files are called later.
    #[test]
    fn each_audio_file_of_the_take_has_one_line_with_its_identifier() {
        let path = scratch("audio");
        let mut journal = Journal::open(path.clone(), SystemTime::now()).unwrap();
        let row = |name: &str, open: bool| json!({"path": format!("/audio/{name}.wav"), "uuid": format!("uuid-{name}"), "open": open});
        for files in [json!([row("a", true)]), json!([row("b", true), row("a", true), row("before", false)]), json!([row("b", true)])] {
            journal.audio(SystemTime::now(), &open_audio(&json!({"files": files}))).unwrap();
        }
        // An older SPROCKETS gives no identifier.
        journal.audio(SystemTime::now(), &open_audio(&json!({"files": [{"path": "/audio/c.wav", "open": true}]}))).unwrap();
        let lines: Vec<Value> = std::fs::read_to_string(&path).unwrap().lines().map(|line| serde_json::from_str(line).unwrap()).collect();
        let audio: Vec<(&str, &str)> = lines.iter().filter(|line| line["type"] == "audio").map(|line| (line["uuid"].as_str().unwrap(), line["file"].as_str().unwrap())).collect();
        assert_eq!(audio, [("uuid-a", "a.wav"), ("uuid-b", "b.wav")]);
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
        assert_eq!(take_of(&json!({"state": "roll", "files": file})), Take::Rolling(vec!["/audio/2026-12-27/2026-12-27 14-00-00.wav".into()]));
    }

    /// Gives the look that sees these audio files open.
    fn rolling(files: &[&str]) -> Option<Take> {
        Some(Take::Rolling(files.iter().map(PathBuf::from).collect()))
    }

    /// A cut keeps the journal, a stop and start between two looks does not, and neither does a wait.
    #[test]
    fn a_new_take_gets_a_new_journal() {
        let start = Instant::now();
        let at = |milliseconds| start + Duration::from_millis(milliseconds);
        let mut watch = Watch::default();
        assert_eq!(watch.step(rolling(&["a.wav"]), false, at(0), at(5)), Step::Begin("a.edl.jsonl".into()));
        assert_eq!(watch.step(rolling(&["b.wav", "a.wav"]), true, at(250), at(255)), Step::Keep);
        assert_eq!(watch.step(rolling(&["b.wav"]), true, at(1500), at(1505)), Step::Keep);
        // Two cuts between two looks leave two new files open.
        assert_eq!(watch.step(rolling(&["d.wav", "c.wav"]), true, at(1750), at(1755)), Step::Keep);
        assert_eq!(watch.step(rolling(&["e.wav"]), true, at(2000), at(2005)), Step::Begin("e.edl.jsonl".into()));
        // After a slow answer a new file can be a cut.
        assert_eq!(watch.step(rolling(&["f.wav"]), true, at(4000), at(4005)), Step::Keep);
        assert_eq!(watch.step(Some(Take::Coming), true, at(4250), at(4255)), Step::Close);
        for _ in 0..MOST_EMPTY_LOOKS {
            assert_eq!(watch.step(rolling(&[]), false, at(4500), at(4505)), Step::Keep);
        }
        assert_eq!(watch.step(rolling(&[]), false, at(4750), at(4755)), Step::Close);
    }

    #[test]
    fn a_missed_look_keeps_an_open_journal_for_a_while() {
        let now = Instant::now();
        let mut watch = Watch::default();
        for _ in 1..MOST_MISSED_LOOKS {
            assert_eq!(watch.step(None, true, now, now), Step::Keep);
        }
        assert_eq!(watch.step(None, true, now, now), Step::End);
        assert_eq!(Watch::default().step(None, false, now, now), Step::End);
    }

    /// The commands that came before the journal opened are in it, but not those from before the take.
    #[test]
    fn held_commands_start_the_journal() {
        let path = scratch("held");
        let mut state = State::new();
        let time = |seconds| UNIX_EPOCH + Duration::from_secs(seconds);
        for (seconds, level) in [(10, 1), (30, 2)] {
            let body = json!({"level_db": level}).to_string().into_bytes();
            state.held.push_back(Held { at: time(seconds), path: "/api/faders".into(), body, from: "page".into() });
        }
        state.forget_before(time(20));
        state.start(Journal::open(path.clone(), time(40)).unwrap());
        let events = read_after(&path, 0).events;
        assert_eq!(events.len(), 1);
        assert_eq!((events[0]["n"].clone(), events[0]["body"]["level_db"].clone()), (json!(1), json!(2)));
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn the_keyframe_and_keypad_digits_hold_no_secrets() {
        let routes = keyframe(|_| Some(json!({"trunks": [{"password": "hunter5"}]})));
        assert_eq!(routes.len(), KEYFRAME_ROUTES.len());
        assert!(!Value::Object(routes).to_string().contains("hunter"));
        let path = scratch("digits");
        let mut journal = Journal::open(path.clone(), SystemTime::now()).unwrap();
        journal.event(SystemTime::now(), "/api/telephone", br#"{"line": 1, "digits": "4711#"}"#, "page").unwrap();
        assert_eq!(read_after(&path, 0).events[0]["body"], json!({"line": 1, "digits": "[redacted]"}));
        std::fs::remove_file(path).unwrap();
    }

    /// A reading gives when the journal opened and the state it opened with, from the last header only.
    #[test]
    fn a_reading_gives_the_header_and_the_keyframe() {
        let path = scratch("reading");
        let at = UNIX_EPOCH + Duration::from_secs(100);
        let mut journal = Journal::open(path.clone(), at).unwrap();
        journal.line("keyframe", at, json!({"state": {"/api/faders": {"channels": []}}})).unwrap();
        journal.line("keyframe", at, json!({"state": {"/api/params": {"params": []}}})).unwrap();
        let reading = read_after(&path, 0);
        assert_eq!(reading.opened["tai"], "137.000000");
        assert_eq!(reading.state, json!({"/api/faders": {"channels": []}, "/api/params": {"params": []}}));
        Journal::open(path.clone(), at).unwrap();
        assert_eq!(read_after(&path, 0).state, Value::Null);
        std::fs::remove_file(path).unwrap();
    }

    /// The numbers of a continued journal start again; a journal that cannot be written is still the last one.
    #[test]
    fn a_continued_journal_and_a_failed_write() {
        let path = scratch("continued");
        for level in [1, 2] {
            let mut journal = Journal::open(path.clone(), SystemTime::now()).unwrap();
            journal.event(SystemTime::now(), "/api/faders", json!({"level_db": level}).to_string().as_bytes(), "page").unwrap();
        }
        let events = read_after(&path, 0).events;
        assert_eq!(events.len(), 1);
        assert_eq!(events[0]["body"]["level_db"], json!(2));
        let mut state = State::new();
        // Opened for reading only: every write fails.
        state.open = Some(Journal { file: File::open(&path).unwrap(), path: path.clone(), events: 1, audio: Vec::new() });
        append(&mut state, SystemTime::now(), "/api/faders", b"{}", "page");
        assert!(state.open.is_none());
        assert_eq!(state.last, Some((path.clone(), 1)));
        std::fs::remove_file(path).unwrap();
    }

    /// A GET that sets a rack is written as its POST; a GET that only reads is not.
    #[test]
    fn a_get_that_sets_a_rack_is_a_command() {
        let body = rack_command("/api/racks/M462B.2", "on=true&lf_gain_db=3&source=flow+a").unwrap();
        assert_eq!(body, json!({"id": "M462B.2", "on": true, "source": "flow a", "settings": {"lf_gain_db": 3.0}}));
        assert_eq!(rack_command("/api/racks/M462B.2", ""), None);
        assert_eq!(rack_command("/api/racks/flows", "after=1"), None);
        assert_eq!(rack_command("/api/faders", "on=true"), None);
    }

    /// Neither a refused command nor a route that is no command (a page's heartbeat) starts a watch.
    #[test]
    fn only_accepted_commands_are_heard() {
        heard("/api/sprockets", b"{}", "page", SystemTime::now(), 409);
        heard("/api/heartbeat", b"{}", "page", SystemTime::now(), 200);
        assert_eq!(state().asked, 0);
    }
}
