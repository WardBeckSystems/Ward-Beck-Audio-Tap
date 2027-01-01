// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The command journal: while SPROCKETS records, every command for the console, the router and the intercom is written
//! as one line of an EDL (edit decision list) in JSON (JavaScript Object Notation) Lines, beside the audio
//! (XTM (Ward-Beck XTM console) #347). GET /api/journal reads it.
//!
//! Where the commands come from: each accepted POST to a route of COMMAND_ROUTES, whoever makes it, passes one place of the
//! plugin contract (wbs_plugin::command): a page or script over HTTP (HyperText Transfer Protocol), LOGIC, a hardware
//! control surface, MIDI (Musical Instrument Digital Interface) or a network control protocol. A command is written as it
//! came, so a press and its release are two lines, however short the press. A GET that sets a rack (GET /api/racks/<id>?<settings>) is
//! written as the POST /api/racks that does the same.
//!
//! The file, `<audio file>.edl.jsonl` (the audio file that is written when the journal opens: the first of the take,
//! when the journal opens with the take), one JSON object on each line:
//! - `header`: the format and its version, and when the journal was opened.
//! - `keyframe`: the state of the console, router and intercom (the answers of their GET routes). Number 1 is the start; one
//!   more comes for each new audio file of the take, and KEYFRAME_EVERY after the last one. `number`, `audio` (the audio
//!   files that it is the first one for), `state`; its time is when its reading began and `read_until` (TAI) when that ended:
//!   a command between the two can be in the state or not. The parameters come in a second line with the same number, with
//!   its own times; a take that stops before then has none. A journal of an older Tap has only the start, with no number.
//! - `event`: `n` (1, 2 …), the time, `path` and `body` of the command, `from` (the client, or `tap/<thread name>` for one
//!   made inside the Tap with no name), and `cause` for what a recall or an undo set: the route that made it. The commands
//!   that came while no journal was open yet stand before the keyframe, which may hold them already. The lines are in the
//!   order in which they were written; those of two processes can differ a little from the order of their times.
//! - `lost`: `count` commands came faster than the journal could take them and are not in it.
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
//! Nothing waits for the journal: a command goes into a queue, and one thread writes it. A full queue drops it and counts it.
//!
//! In a split Tap the supervisor writes the journal. It hears each POST of a page itself; a rack sends it the commands that
//! its own plugins make (POST /__rack/commands).
//!
//! A fade of a snapshot recall is one line for each fader, POST /api/params with `was`, `value` and `over_seconds`, and not
//! its steps (apps/snapshot/src/recall.rs). What a module does by itself is told by by_itself.rs: a ducker that goes down.
//! Not written: the gain that a module follows all the time, and what is set without a command route.
//! Any command starts the watch for a take, because a capture can also be started without POST /api/sprockets (POST
//! /api/params).
//!
//! A new take is told from the running one by the status of SPROCKETS: nothing rolls, or the audio file of the last look
//! closed sooner than a cut closes it. The commands of the one look before the change stay in the journal of the old take.

mod by_itself;
mod reading;

use std::collections::VecDeque;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, Receiver, SyncSender, TrySendError};
use std::sync::{Mutex, MutexGuard, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Map, Value};
use wbs_plugin::reply::unquote_plus;
use wbs_plugin::Reply;

use reading::{read_after, read_keyframe};

/// The routes whose POST is a command of the console, the router, the intercom or the recorder.
pub const COMMAND_ROUTES: [&str; 27] = [
    "/api/faders", "/api/racks", "/api/racks/gang", "/api/inserts", "/api/matrix", "/api/pods", "/api/premix", "/api/radiomix",
    "/api/a566", "/api/snapshot", "/api/params", "/api/params/undo",
    "/api/router", "/api/receiver", "/api/set_source", "/api/toggle", "/api/reset_all", "/api/changeover", "/api/hw", "/api/x-record",
    "/api/coms", "/api/coms/talk", "/api/telephone", "/api/paging",
    "/api/sprockets", "/api/vrouter",
    // USE of a studio and the lists of the named sources (apps/router/src/source_routes.rs)
    "/api/sources",
];
/// The routes of COMMAND_ROUTES whose body does not say what they change: what they set is written too, with its cause.
const INDIRECT_ROUTES: [&str; 2] = ["/api/snapshot", "/api/params/undo"];
/// The GET routes whose answers make the keyframe. A route that this Tap does not have is left out.
const KEYFRAME_ROUTES: [&str; 12] = [
    "/api/faders", "/api/racks", "/api/router", "/api/matrix", "/api/inserts", "/api/coms",
    "/api/pods", "/api/premix", "/api/radiomix", "/api/a566", "/api/snapshot", "/api/vrouter",
];
/// The last part of the keyframe, read on its own thread: its answer is some megabytes and takes seconds on a loaded
/// computer, and the watcher of the take must not wait for it.
const PARAMETERS_ROUTE: &str = "/api/params";
/// The fields of a parameter that the keyframe keeps. Why `set`: a fader that a surface sets as a parameter is the same
/// control as the one of POST /api/faders, and a reader must know it.
const PARAMETER_FIELDS: [&str; 7] = ["path", "module", "label", "kind", "unit", "value", "set"];
/// Seconds that TAI is ahead of UTC.
const ATOMIC_OFFSET: u64 = 37;
/// The longest time from one keyframe to the next. Why: a take can be one long audio file.
const KEYFRAME_EVERY: Duration = Duration::from_secs(600);
/// The most commands that wait to be written. Why this many: a recall sets a whole console at once.
const MOST_QUEUED: usize = 8192;
/// The most commands that a rack sends to the supervisor in one request.
const MOST_REPORTED: usize = 256;
/// The longest wait of a GET for the commands that are in the queue.
const SETTLE: Duration = Duration::from_secs(2);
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
/// The most bytes of the bodies of those commands together.
const MOST_HELD_BYTES: usize = 32 * 1024 * 1024;
/// How long an audio file of SPROCKETS stays open after a cut (the overlap of two files).
const OVERLAP: Duration = Duration::from_secs(1);

/// The journal of one take. Why: apart from the globals, so that the tests can write one.
struct Journal {
    file: File,
    path: PathBuf,
    events: u64,
    /// The identifiers of the audio files that have their line.
    audio: Vec<String>,
    /// The number of the last keyframe, when its reading began, and the audio files that were open then.
    keyframes: u64,
    keyframe_at: Option<Instant>,
    keyframe_audio: Vec<PathBuf>,
}

/// Which keyframe a reading makes.
#[derive(Debug, PartialEq)]
struct Keyframe {
    number: u64,
    /// The names of the audio files that it is the first one for.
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
    fields.insert("tai".into(), json!(atomic_time(at)));
    fields
}

/// Gives an instant as TAI seconds.
fn atomic_time(at: SystemTime) -> String {
    let since = at.duration_since(UNIX_EPOCH).unwrap_or_default();
    format!("{}.{:06}", since.as_secs() + ATOMIC_OFFSET, since.subsec_micros())
}

/// Tells if a field of this name holds a secret (the same list as the console file and the support zip).
use wbs_common::secret_name::is_secret_name as secret;

mod secrets;
pub use secrets::redact;

impl Journal {
    /// Opens (or continues) the journal file and writes its header.
    fn open(path: PathBuf, at: SystemTime) -> std::io::Result<Journal> {
        let file = std::fs::OpenOptions::new().create(true).append(true).open(&path)?;
        let mut journal = Journal { file, path, events: 0, audio: Vec::new(), keyframes: 0, keyframe_at: None, keyframe_audio: Vec::new() };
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

    /// Gives the keyframe that is due at `now` with these audio files open, and takes it as begun; None when none is due.
    fn next_keyframe(&mut self, open: &[PathBuf], now: Instant) -> Option<Keyframe> {
        let new: Vec<&PathBuf> = open.iter().filter(|path| !self.keyframe_audio.contains(path)).collect();
        let late = self.keyframe_at.is_none_or(|at| now.duration_since(at) >= KEYFRAME_EVERY);
        if open.is_empty() || (new.is_empty() && !late) {
            return None;
        }
        let audio = new.iter().filter_map(|path| path.file_name()).map(|name| name.to_string_lossy().into_owned()).collect();
        self.keyframes += 1;
        self.keyframe_at = Some(now);
        self.keyframe_audio = open.to_vec();
        Some(Keyframe { number: self.keyframes, audio })
    }

    /// Writes one part of a keyframe, whose reading began at `at` and ended now. `state` is the last field, so that a
    /// reader can take the line without it (`keyframe_head`).
    fn keyframe(&mut self, keyframe: &Keyframe, at: SystemTime, routes: Map<String, Value>) -> std::io::Result<()> {
        self.line("keyframe", at, json!({"number": keyframe.number, "audio": keyframe.audio, "read_until": atomic_time(SystemTime::now()), "state": routes}))
    }

    /// Writes one command.
    fn event(&mut self, command: &Command) -> std::io::Result<()> {
        let path = command.path.as_str();
        let mut body: Value = serde_json::from_slice(&command.body).unwrap_or(Value::Null);
        redact(&mut body);
        if path == "/api/telephone" {
            if let Some(digits) = body.get_mut("digits") {
                *digits = json!("[redacted]");
            }
        }
        let mut fields = json!({"n": self.events + 1, "path": path, "body": body, "from": command.from});
        if let Some(cause) = &command.cause {
            fields["cause"] = json!(cause);
        }
        self.line("event", command.at, fields)?;
        self.events += 1;
        Ok(())
    }
}

/// One command, on its way to the journal.
#[derive(Clone, Debug, PartialEq)]
struct Command {
    at: SystemTime,
    path: String,
    body: Vec<u8>,
    from: String,
    /// The route of the command that made this one (INDIRECT_ROUTES).
    cause: Option<String>,
}

impl Command {
    /// Gives the command for the supervisor of a split Tap.
    fn json(&self) -> Value {
        let at = self.at.duration_since(UNIX_EPOCH).unwrap_or_default();
        json!({"at": [at.as_secs(), at.subsec_nanos()], "path": self.path, "body": String::from_utf8_lossy(&self.body), "from": self.from, "cause": self.cause})
    }

    /// Reads what `json` gave.
    fn from_json(fields: &Value) -> Option<Command> {
        let text = |name: &str| fields[name].as_str().map(String::from);
        let at = UNIX_EPOCH + Duration::new(fields["at"][0].as_u64()?, fields["at"][1].as_u64()?.try_into().ok()?);
        Some(Command { at, path: text("path")?, body: text("body")?.into_bytes(), from: text("from")?, cause: text("cause") })
    }
}

/// The journal that is open, and the file and count of the last one.
struct State {
    open: Option<Journal>,
    last: Option<(PathBuf, u64)>,
    /// The commands since the last look that saw no take roll: the journal that opens next starts with them.
    held: VecDeque<Command>,
    /// True while the watch thread runs; `asked` counts the commands, so that none is missed.
    watched: bool,
    asked: u64,
    /// True while a keyframe is read: one reading at a time.
    reading: bool,
}

impl State {
    const fn new() -> State {
        State { open: None, last: None, held: VecDeque::new(), watched: false, asked: 0, reading: false }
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

    /// Keeps a command until a journal opens. The oldest ones go when there are more than `MOST_HELD`, or more than
    /// `MOST_HELD_BYTES` in all. Why: one body can have 16 megabytes.
    fn hold(&mut self, command: Command) {
        self.held.push_back(command);
        let mut bytes: usize = self.held.iter().map(|command| command.body.len()).sum();
        while self.held.len() > MOST_HELD || (bytes > MOST_HELD_BYTES && self.held.len() > 1) {
            bytes -= self.held.pop_front().map_or(0, |command| command.body.len());
        }
    }

    /// Takes `journal` as the open one and writes the held commands into it.
    fn start(&mut self, journal: Journal) {
        self.open = Some(journal);
        for command in std::mem::take(&mut self.held) {
            append(self, &command);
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
fn append(state: &mut State, command: &Command) {
    if let Some(journal) = state.open.as_mut() {
        if let Err(error) = journal.event(command) {
            wbs_log::error("journal", &format!("{}: {error}: the journal stops", journal.path.display()));
            state.last = Some((journal.path.clone(), journal.events));
            state.open = None;
        }
    }
}

/// What the thread of the journal gets.
enum Order {
    Write(Command),
    /// Tells the sender when all orders before this one are done.
    Settle(SyncSender<()>),
}

/// The commands that did not fit in the queue since the last one that was written.
static LOST: AtomicU64 = AtomicU64::new(0);

/// Gives the queue of the thread that writes the commands (in a rack: sends them to the supervisor).
fn queue() -> &'static SyncSender<Order> {
    static QUEUE: OnceLock<SyncSender<Order>> = OnceLock::new();
    QUEUE.get_or_init(|| {
        let (sender, receiver) = sync_channel(MOST_QUEUED);
        wbs_common::spawn_named("journal-write", move || write_orders(receiver));
        sender
    })
}

/// Puts a command in the queue. It never waits: a command that does not fit is dropped and counted in `lost`.
fn offer(queue: &SyncSender<Order>, lost: &AtomicU64, command: Command) {
    if let Err(TrySendError::Full(_)) = queue.try_send(Order::Write(command)) {
        lost.fetch_add(1, Ordering::Relaxed);
    }
}

/// Starts the journal of this process: from now on it hears the commands that the plugins of this process make, and in a
/// Tap of one process those of the pages too. The supervisor has no plugins; it hears the pages with `heard`.
pub fn listen() {
    // The thread starts here, not at the first command, which can come from a control thread.
    queue();
    wbs_plugin::command::provide_listener(wbs_plugin::command::Listener {
        routes: &COMMAND_ROUTES,
        indirect: &INDIRECT_ROUTES,
        hear: |command| {
            let cause = command.cause.map(String::from);
            offer(queue(), &LOST, Command { at: command.at, path: command.path.into(), body: command.body.into(), from: command.from, cause });
        },
    });
}

/// Hears a POST that the Tap answered with `status`, received at `at`, where no plugin of this process hears it (the
/// supervisor, `heard_get`). A refused command changed nothing and is not written.
pub fn heard(path: &str, body: &[u8], from: &str, at: SystemTime, status: u16) {
    if status < 400 && COMMAND_ROUTES.contains(&path) {
        offer(queue(), &LOST, Command { at, path: path.into(), body: body.into(), from: from.into(), cause: None });
    }
}

/// The thread of the journal: it writes each command, or sends it to the supervisor.
fn write_orders(receiver: Receiver<Order>) {
    let rack = crate::racks::rack().is_some();
    while let Ok(first) = receiver.recv() {
        let mut commands = Vec::new();
        let mut settled = Vec::new();
        for order in std::iter::once(first).chain(receiver.try_iter().take(MOST_REPORTED - 1)) {
            match order {
                Order::Write(command) => commands.push(command),
                Order::Settle(sender) => settled.push(sender),
            }
        }
        let lost = LOST.swap(0, Ordering::Relaxed);
        if rack {
            report(&commands, lost);
        } else {
            commands.into_iter().for_each(take);
            note_lost(lost);
        }
        for sender in settled {
            let _ = sender.try_send(());
        }
    }
}

/// Sends the commands that this rack made to the supervisor, which writes the journal.
fn report(commands: &[Command], lost: u64) {
    let body = json!({"commands": commands.iter().map(Command::json).collect::<Vec<_>>(), "lost": lost}).to_string();
    let answer = crate::racks::remote::call("POST", "/__rack/commands", Vec::new(), body.as_bytes());
    if !answer.as_ref().is_ok_and(|response| response.status < 400) {
        LOST.fetch_add(commands.len() as u64 + lost, Ordering::Relaxed);
        let why = answer.map_or_else(|error| error, |response| format!("HTTP {}", response.status));
        wbs_log::log_limited(wbs_log::Level::Warn, "journal", "report", Duration::from_secs(10), &format!("{} commands did not reach the journal: {why}", commands.len()));
    }
}

/// Hears the commands that a rack made (`report`). The supervisor calls it for POST /__rack/commands.
pub fn reported(body: &[u8]) {
    let report: Value = serde_json::from_slice(body).unwrap_or_default();
    LOST.fetch_add(report["lost"].as_u64().unwrap_or(0), Ordering::Relaxed);
    for command in report["commands"].as_array().into_iter().flatten().filter_map(Command::from_json) {
        offer(queue(), &LOST, command);
    }
}

/// Says in the open journal that `count` commands are missing from it.
fn note_lost(count: u64) {
    if count == 0 {
        return;
    }
    wbs_log::warn("journal", &format!("{count} commands came too fast and are not in the journal"));
    if let Some(journal) = state().open.as_mut() {
        if let Err(error) = journal.line("lost", SystemTime::now(), json!({"count": count})) {
            wbs_log::error("journal", &format!("{}: {error}", journal.path.display()));
        }
    }
}

/// Writes a command into the open journal, else holds it for the next one. A command starts the watch for a take.
fn take(command: Command) {
    let mut state = state();
    if state.open.is_some() {
        append(&mut state, &command);
    } else {
        state.hold(command);
    }
    state.asked += 1;
    if !state.watched {
        state.watched = true;
        wbs_common::spawn_named("journal-watch", watch);
    }
}

/// Waits until the commands that came before now are written, at most SETTLE. Why: a page that sent a command and then
/// reads the journal must find it.
fn settle() {
    let (sender, receiver) = sync_channel(1);
    if queue().try_send(Order::Settle(sender)).is_ok() {
        let _ = receiver.recv_timeout(SETTLE);
    }
}

/// Gives the body of the POST /api/racks that does what GET /api/racks/<id>?<query> does (apps/racks/src/plugin.rs
/// `by_url`, which reads the same query); None when the GET sets nothing.
fn rack_command(path: &str, query: &str) -> Option<Value> {
    let id = path.strip_prefix("/api/racks/").filter(|id| !["", "flows", "gang", "pairs"].contains(id))?;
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

/// Gives the rows of the open audio files in the status of SPROCKETS, the newest first.
fn open_files(status: &Value) -> impl Iterator<Item = &Value> {
    status["files"].as_array().into_iter().flatten().filter(|file| file["open"].as_bool() == Some(true))
}

fn take_of(status: &Value) -> Take {
    let state = status["state"].as_str().unwrap_or("off");
    if state == "off" && !status["av"]["running"].as_bool().unwrap_or(false) {
        return Take::None;
    }
    if state != "roll" {
        return Take::Coming;
    }
    Take::Rolling(open_files(status).filter_map(|file| file["path"].as_str()).map(PathBuf::from).collect())
}

/// Gives the open audio files of the status of SPROCKETS that have an identifier: (identifier, path).
fn open_audio(status: &Value) -> Vec<(String, String)> {
    open_files(status).filter_map(|file| Some((file["uuid"].as_str()?.to_string(), file["path"].as_str()?.to_string()))).collect()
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

/// Closes the journal after a look (asked at `at`, after `asked` commands) that found nothing to wait for. Gives true when
/// no command came for the time of one look: the watch ends. Why the wait: LOGIC or a surface can send many commands each
/// second with no take, and each one would start a watch of its own.
fn rest(asked: u64, at: SystemTime) -> bool {
    {
        let mut state = state();
        state.close();
        state.forget_before(at);
    }
    std::thread::sleep(LOOK);
    let mut state = state();
    state.watched = state.asked != asked;
    !state.watched
}

/// Opens the journal of a take that starts to roll, writes its keyframes, and closes it when the take stops.
fn watch() {
    let (mut watch, mut own) = (Watch::default(), by_itself::Watcher::default());
    loop {
        let asked = state().asked;
        let (asked_at, asked_time) = (Instant::now(), SystemTime::now());
        // Why the guard: a route that fails must not end the watch (then no later take would have a journal)
        let status = wbs_common::guard(|| answer_of("/api/sprockets")).flatten();
        let audio = status.as_ref().map(open_audio).unwrap_or_default();
        let take = status.map(|status| take_of(&status));
        let journal_open = state().open.is_some();
        match watch.step(take, journal_open, asked_at, Instant::now()) {
            Step::Keep => keep_keyframes(&watch.audio),
            Step::Begin(path) => {
                state().close();
                if begin(path, &watch.audio).is_err() {
                    break;
                }
            }
            Step::Close => {
                let mut state = state();
                state.close();
                state.forget_before(asked_time);
            }
            Step::End => {
                if rest(asked, asked_time) {
                    return;
                }
                continue;
            }
        }
        note_audio(asked_time, &audio);
        by_itself::tell(&mut own);
        std::thread::sleep(LOOK);
    }
    let mut state = state();
    state.held.clear();
    state.watched = false;
}

/// Gives the state for a keyframe: the answer of each route of KEYFRAME_ROUTES that `read` knows, without secrets.
fn state_routes(read: impl Fn(&str) -> Option<Value>) -> Map<String, Value> {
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

/// Writes one part of a keyframe into the journal at `path`, unless its take has stopped by then.
fn write_keyframe(path: &Path, keyframe: &Keyframe, at: SystemTime, routes: Map<String, Value>) -> std::io::Result<()> {
    match state().open.as_mut().filter(|journal| journal.path == path) {
        Some(journal) => journal.keyframe(keyframe, at, routes).inspect_err(|error| wbs_log::error("journal", &format!("{}: {error}", path.display()))),
        None => Ok(()),
    }
}

/// Reads the console, the router and the intercom for `keyframe`.
fn read_state(path: &Path, keyframe: &Keyframe) -> std::io::Result<()> {
    let at = SystemTime::now();
    write_keyframe(path, keyframe, at, state_routes(answer_of))
}

/// Reads the parameters for `keyframe`.
fn read_parameters(path: &Path, keyframe: &Keyframe) {
    let at = SystemTime::now();
    if let Some(routes) = parameters_keyframe(answer_of) {
        let _ = write_keyframe(path, keyframe, at, routes);
    }
}

/// Marks that a keyframe is read, until it goes. Why a guard: a reading that fails must not stop the later keyframes.
struct Reader;

impl Drop for Reader {
    fn drop(&mut self) {
        state().reading = false;
    }
}

/// Starts the next keyframe of the running take when one is due: a new audio file is open, or the last keyframe is
/// KEYFRAME_EVERY old. Why its own thread: the answers take seconds on a loaded computer, and the watch must go on.
fn keep_keyframes(open: &[PathBuf]) {
    let (path, keyframe) = {
        let mut state = state();
        if state.reading {
            return;
        }
        let Some(journal) = state.open.as_mut() else { return };
        let Some(keyframe) = journal.next_keyframe(open, Instant::now()) else { return };
        let path = journal.path.clone();
        state.reading = true;
        (path, keyframe)
    };
    wbs_common::spawn_named("journal-keyframe", move || {
        let _reader = Reader;
        if read_state(&path, &keyframe).is_ok() {
            read_parameters(&path, &keyframe);
        }
    });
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

/// Opens the journal at `path` and writes its first keyframe. Commands that come while the state is read are written too.
fn begin(path: PathBuf, open: &[PathBuf]) -> std::io::Result<()> {
    let mut journal = Journal::open(path.clone(), SystemTime::now()).inspect_err(|error| wbs_log::error("journal", &format!("{}: {error}", path.display())))?;
    let keyframe = journal.next_keyframe(open, Instant::now());
    state().start(journal);
    let Some(keyframe) = keyframe else { return Ok(()) };
    read_state(&path, &keyframe)?;
    wbs_log::information("journal", &format!("the commands of this take go to {}", path.display()));
    state().reading = true;
    wbs_common::spawn_named("journal-keyframe", move || {
        let _reader = Reader;
        read_parameters(&path, &keyframe);
    });
    Ok(())
}

/// GET /api/journal?after=n: {recording, file, count, events: the events after number n}, of the take that rolls or of
/// the last one since the Tap started. From the start (no n, or 0) it also gives `opened`, the header line, `state`,
/// that of the first keyframe, `keyframes`, the lines of the later ones without their state, and `lost`, how many commands
/// are missing.
/// GET /api/journal?keyframe=n: {recording, file, keyframe: the lines of keyframe n}.
pub fn get(query: &str) -> Reply {
    settle();
    let number_of = |name: &str| wbs_plugin::reply::query_value(query, name).and_then(|text| text.parse::<u64>().ok());
    let (recording, journal) = {
        let state = state();
        match &state.open {
            Some(journal) => (true, Some((journal.path.clone(), journal.events))),
            None => (false, state.last.clone()),
        }
    };
    let file = journal.as_ref().map(|(path, _)| path.display().to_string());
    if let Some(number) = number_of("keyframe") {
        let lines = journal.map(|(path, _)| read_keyframe(&path, number)).unwrap_or_default();
        return wbs_plugin::json_reply(&json!({"recording": recording, "file": file, "keyframe": lines}));
    }
    let after = number_of("after").unwrap_or(0);
    let (count, reading) = journal.map(|(path, count)| (count, read_after(&path, after))).unwrap_or_default();
    let mut answer = json!({"recording": recording, "file": file, "count": count, "events": reading.events});
    if after == 0 {
        answer["opened"] = reading.opened;
        answer["state"] = reading.state;
        answer["keyframes"] = json!(reading.keyframes);
        answer["lost"] = json!(reading.lost);
    }
    wbs_plugin::json_reply(&answer)
}

#[cfg(test)]
mod tests;
