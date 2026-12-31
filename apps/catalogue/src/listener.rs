// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The thread that listens to finished recordings: their tempo and key, and the trial of the search by likeness
//! (WardBeckSystems/WBSps.ca-Site-building-tools#151). The work is in utils/music-analysis.
//!
//! ```text
//! GET  /api/catalogue/music              {running, waiting, done, failed, last_failure}: the state of the thread
//! GET  /api/catalogue/music?uuid=…       {heard}: {tempo, key, seconds, is_whole, …} with confidences or reasons; null: not yet
//! POST /api/catalogue/music {"listen": uuid} | {"listen_all": true} | {"stop": true}
//! GET  /api/catalogue/alike?uuid=…       {alike: [{uuid, likeness, alike_in, differ_in, audition}]}; &limit=
//! POST /api/catalogue/alike {"listen": uuid} | {"listen_all": true}
//! ```
//!
//! - Nothing is listened to until somebody asks. The thread is made at the first request, has the lowest priority, and
//!   reads one file at a time. The process of the catalogue has no audio in it.
//! - What was heard never takes the place of what a person declared (utils/asset-catalogue, types/music.rs).
//! - **The trial is off** unless `WBS_LIKENESS_TRIAL=1`. Its numbers are in a file of their own, likeness.jsonl beside the
//!   database: delete that file, and nothing of the trial is left.

use crate::{file, number, store};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, VecDeque};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Condvar, Mutex, MutexGuard, Once, PoisonError};
use wbs_asset_catalogue::types::music::{HeardKey, HeardMusic, HeardTempo, Mode};
use wbs_asset_catalogue::{Error, Result};
use wbs_music_analysis::similarity::{self, Likeness};
use wbs_plugin::reply::query_value;

/// The most seconds of one recording that are listened to. Why: a recording of a whole day would take the disk for an hour.
const MOST_SECONDS: u32 = 600;
/// The most recordings that wait. `listen_all` can be asked again for the rest.
const MOST_WAITING: u32 = 100_000;

/// What to listen for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Task {
    Music,
    Likeness,
}

/// The work of the thread.
struct Work {
    waiting: VecDeque<(Task, String)>,
    running: Option<String>,
    /// True: the running recording is to be left.
    is_stopped: bool,
    done: u64,
    failed: u64,
    last_failure: Option<Value>,
}

static WORK: Mutex<Work> = Mutex::new(Work { waiting: VecDeque::new(), running: None, is_stopped: false, done: 0, failed: 0, last_failure: None });
static WOKEN: Condvar = Condvar::new();

fn work() -> MutexGuard<'static, Work> {
    WORK.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Gives the state of the thread.
fn state() -> Value {
    let work = work();
    json!({"running": work.running, "waiting": work.waiting.len(), "done": work.done, "failed": work.failed, "last_failure": work.last_failure})
}

/// Tells the running task to end when it should.
fn should_stop() -> bool {
    wbs_common::is_shutting_down() || work().is_stopped
}

/// Listens to one recording for its tempo and its key.
fn hear_music(uuid: &str) -> Result<()> {
    let store = store()?;
    // A file that is not there now is not kept as a failure: its drive can come back.
    let path = store.file_of(uuid)?;
    let heard = wbs_music_analysis::analyse(&path, MOST_SECONDS, &should_stop);
    if should_stop() {
        return Err(Error::Refused("stopped".into()));
    }
    let heard = heard.map(|music| HeardMusic {
        seconds: music.heard.seconds,
        is_whole: music.heard.is_whole,
        tempo: music.tempo.map(|tempo| HeardTempo { beats_per_minute: tempo.beats_per_minute, confidence: tempo.confidence }),
        key: music.key.map(|key| HeardKey { note: key.tonic, mode: if key.is_minor { Mode::Minor } else { Mode::Major }, confidence: key.confidence }),
    });
    store.keep_heard_music(uuid, wbs_music_analysis::VERSION, &heard)?;
    heard.map(drop).map_err(Error::Refused)
}

/// Works for ever.
fn run() {
    wbs_music_analysis::lower_this_thread();
    loop {
        let (task, uuid) = {
            let mut work = WOKEN.wait_while(work(), |work| work.waiting.is_empty()).unwrap_or_else(PoisonError::into_inner);
            let Some(next) = work.waiting.pop_front() else { continue };
            work.running = Some(next.1.clone());
            work.is_stopped = false;
            next
        };
        // A damaged file must not end the thread.
        let result = wbs_common::guard(|| match task {
            Task::Music => hear_music(&uuid),
            Task::Likeness => hear_likeness(&uuid),
        });
        let result = result.unwrap_or_else(|| Err(Error::Refused("the program failed on this file".into())));
        let mut work = work();
        work.running = None;
        match result {
            Ok(()) => work.done += 1,
            Err(_) if work.is_stopped => {}
            Err(error) => {
                work.failed += 1;
                work.last_failure = Some(json!({"uuid": uuid, "reason": error.to_string()}));
            }
        }
    }
}

/// Puts recordings at the end of the queue. One that waits already is not put there again.
fn put(task: Task, uuids: Vec<String>) -> Value {
    static STARTED: Once = Once::new();
    STARTED.call_once(|| {
        wbs_common::spawn_named("catalogue-listen", run);
    });
    let mut work = work();
    let known: std::collections::HashSet<String> = work.waiting.iter().filter(|(waiting, _)| *waiting == task).map(|(_, uuid)| uuid.clone()).collect();
    work.waiting.extend(uuids.into_iter().filter(|uuid| !known.contains(uuid)).map(|uuid| (task, uuid)));
    drop(work);
    WOKEN.notify_one();
    state()
}

/// The body of a POST.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    listen: Option<String>,
    #[serde(default)]
    listen_all: bool,
    #[serde(default)]
    stop: bool,
}

/// Does POST /api/catalogue/music and /api/catalogue/alike.
pub fn act(task: Task, fields: Map<String, Value>) -> Result<Value> {
    if task == Task::Likeness {
        check_trial()?;
    }
    let request: Request = serde_json::from_value(Value::Object(fields)).map_err(|error| Error::Refused(error.to_string()))?;
    match (request.listen, request.listen_all, request.stop) {
        (Some(uuid), false, false) => {
            // The question tells at once that there is no such asset, and gives the UUID (Universally Unique Identifier) in its one form.
            let uuid = store()?.audition(&uuid)?.uuid;
            Ok(put(task, vec![uuid]))
        }
        (None, true, false) => {
            let uuids = match task {
                Task::Music => store()?.not_heard(wbs_music_analysis::VERSION, MOST_WAITING)?,
                Task::Likeness => {
                    let known = numbers()?;
                    store()?.with_file(MOST_WAITING)?.into_iter().filter(|uuid| !known.contains_key(uuid)).collect()
                }
            };
            Ok(put(task, uuids))
        }
        (None, false, true) => {
            let mut work = work();
            work.waiting.clear();
            work.is_stopped = true;
            drop(work);
            Ok(state())
        }
        _ => Err(Error::Refused("one of listen (a uuid), listen_all and stop".into())),
    }
}

/// Answers GET /api/catalogue/music.
pub fn read(query: &str) -> Result<Value> {
    match query_value(query, "uuid") {
        Some(uuid) => Ok(json!({"heard": store()?.heard_music(&uuid)?})),
        None => Ok(state()),
    }
}

// ── the trial ────────────────────────────────────────────────────────────────────────────────────────────────────────

/// Refuses when the trial is off.
fn check_trial() -> Result<()> {
    if std::env::var("WBS_LIKENESS_TRIAL").is_ok_and(|value| value == "1") {
        return Ok(());
    }
    Err(Error::NotFound("the search by likeness is a trial and is off: start the Tap with WBS_LIKENESS_TRIAL=1".into()))
}

/// One line of likeness.jsonl.
#[derive(Serialize, Deserialize)]
struct Line {
    uuid: String,
    version: u32,
    numbers: [f32; similarity::COUNT],
}

/// The numbers of each recording.
type Numbers = HashMap<String, Likeness>;
static NUMBERS: Mutex<Option<Numbers>> = Mutex::new(None);

fn numbers_file() -> PathBuf {
    file().with_file_name("likeness.jsonl")
}

/// Gives the numbers, read from their file at the first call. A line that was cut short or is of another version is passed over.
fn loaded() -> Result<MutexGuard<'static, Option<Numbers>>> {
    let mut numbers = NUMBERS.lock().unwrap_or_else(PoisonError::into_inner);
    if numbers.is_none() {
        let text = match std::fs::read_to_string(numbers_file()) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            result => result.map_err(|error| Error::Storage(format!("{}: {error}", numbers_file().display())))?,
        };
        let lines = text.lines().filter_map(|line| serde_json::from_str::<Line>(line).ok()).filter(|line| line.version == similarity::VERSION);
        *numbers = Some(lines.map(|line| (line.uuid, Likeness(line.numbers))).collect());
    }
    Ok(numbers)
}

fn numbers() -> Result<Numbers> {
    Ok(loaded()?.clone().unwrap_or_default())
}

/// Listens to one recording for the trial.
fn hear_likeness(uuid: &str) -> Result<()> {
    let path = store()?.file_of(uuid)?;
    let (likeness, _) = similarity::likeness_of(&path, MOST_SECONDS, &should_stop).map_err(Error::Refused)?;
    let mut numbers = loaded()?;
    let line = json!(Line { uuid: uuid.into(), version: similarity::VERSION, numbers: likeness.0 });
    let mut lines = std::fs::OpenOptions::new().create(true).append(true).open(numbers_file()).map_err(|error| Error::Storage(error.to_string()))?;
    // The line end is first too: a line that a power failure cut does not spoil this one.
    lines.write_all(format!("\n{line}\n").as_bytes()).map_err(|error| Error::Storage(error.to_string()))?;
    numbers.get_or_insert_default().insert(uuid.into(), likeness);
    Ok(())
}

/// Answers GET /api/catalogue/alike: the recordings that sound most like the one that is asked for.
pub fn alike(query: &str) -> Result<Value> {
    check_trial()?;
    let uuid = query_value(query, "uuid").ok_or_else(|| Error::Refused("uuid is the UUID of an asset".into()))?;
    let store = store()?;
    let uuid = store.audition(&uuid)?.uuid;
    let mut numbers = numbers()?;
    let Some(asked) = numbers.remove(&uuid) else { return Err(Error::NotFound(format!("{uuid}: not listened to yet: POST {{\"listen\": \"{uuid}\"}}"))) };
    let mut found: Vec<_> = numbers.iter().map(|(other, likeness)| (asked.compare(likeness), other)).collect();
    found.sort_by(|one, other| other.0.likeness.total_cmp(&one.0.likeness).then_with(|| one.1.cmp(other.1)));
    // An asset that is no longer in the catalogue is passed over.
    let shown = found.into_iter().filter_map(|(comparison, other)| {
        let audition = store.audition(other).ok()?;
        Some(json!({"uuid": other, "likeness": comparison.likeness, "alike_in": comparison.alike_in, "differ_in": comparison.differ_in, "audition": audition}))
    });
    Ok(json!({"uuid": uuid, "is_trial": true, "alike": shown.take(number(query, "limit", 20)?.min(200) as usize).collect::<Vec<_>>()}))
}

#[cfg(test)]
#[path = "listener_tests.rs"]
pub(crate) mod tests;
