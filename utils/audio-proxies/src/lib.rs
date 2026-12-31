// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The proxies of finished recordings: peak files at five zoom levels, a waveform picture and a small Opus file to listen
//! to (WardBeckSystems/WBSps.ca-Site-building-tools#147).
//!
//! Why: a page can draw, scrub and audition an hour of sound without the full file.
//!
//! - **A cache.** Everything can be deleted at any time and is made again when somebody asks for it. It lies in a folder of
//!   its own with a size limit. expiry.rs says what goes and what stays; nothing goes by itself until a period is set.
//! - **Never a stale one.** The key is the UUID (Universally Unique Identifier) of the recording and the checksum of its
//!   audio. At each question the source is opened, and its UUID, its stored checksum, its length and the time of its last change must be those that
//!   the proxy was made from. While a proxy is made, all the audio is compared with the checksum.
//! - **The source is only read.** A recording that still grows has no checksum yet, and gets no proxy until it is closed.
//! - **Quiet work.** One thread at the lowest priority, one recording at a time, away from the audio; it can be cancelled.
//!
//! `Proxies` is the whole of it. apps/proxies gives it a route.

pub mod cache;
mod expiry;
pub mod listening;
pub mod pages;
pub mod peaks;
pub mod picture;
pub mod wave;
mod work;

use cache::{Cache, Key, Record};
pub use expiry::{days_of, Guard, Rule};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};
use uuid::Uuid;
use wave::{Source, Witness};
use work::{Failure, Job, Progress, Trouble};

/// Why a recording that is not closed has no proxy.
const NOT_FINISHED: &str = "the recording is not finished: it has no checksum yet";
/// How long a cache that could not be written is left alone, unless somebody asks for the recording again.
const RETRY: Duration = Duration::from_secs(60);
/// The most bytes in one answer with peaks, and with sound.
const MOST_PEAKS: u64 = 8 << 20;
const MOST_SOUND: u64 = 64 << 20;
/// A picture of a page has about this many points; the zoom level that has at least so many is the one given by itself.
const POINTS_OF_A_PAGE: u64 = 1_000;

/// What can be chosen.
#[derive(Clone, Debug)]
pub struct Settings {
    pub folder: PathBuf,
    /// The most bytes that the cache holds.
    pub size_limit: u64,
    /// The free space that stays on the disk of the cache.
    pub free_space: u64,
    /// The bit rate of the listening proxy, in bits for each second.
    pub bit_rate: u32,
    /// After how many days without use a recording goes out of the cache by itself. None: nothing goes by itself, also not to make
    /// room for new proxies.
    pub expire_days: Option<u64>,
}

impl Settings {
    /// Reads the settings from the environment (docs/DEPLOYMENT.md). A value that cannot be used is told in the log, and
    /// the default is taken.
    pub fn from_environment() -> Settings {
        let number = |name: &str, default: u64, allowed: std::ops::RangeInclusive<u64>| match std::env::var(name) {
            Err(_) => default,
            Ok(text) => text.trim().parse().ok().filter(|value| allowed.contains(value)).unwrap_or_else(|| {
                wbs_log::warn("proxies", &format!("{name} is not a number that can be used here: {default} is taken"));
                default
            }),
        };
        Settings {
            folder: std::env::var_os("WBS_PROXY_CACHE_DIR").filter(|folder| !folder.is_empty()).map_or_else(default_folder, PathBuf::from),
            size_limit: number("WBS_PROXY_CACHE_BYTES", 5_000_000_000, 0..=u64::MAX),
            free_space: number("WBS_PROXY_FREE_BYTES", 2_000_000_000, 0..=u64::MAX),
            bit_rate: number("WBS_PROXY_BIT_RATE", 64_000, u64::from(*listening::BIT_RATES.start())..=u64::from(*listening::BIT_RATES.end())) as u32,
            expire_days: Some(number("WBS_PROXY_EXPIRE_DAYS", 0, 0..=36_500)).filter(|days| *days > 0),
        }
    }
}

/// Gives the folder of this system for what a program can make again.
fn default_folder() -> PathBuf {
    let home = || std::env::var_os("HOME").map_or_else(std::env::temp_dir, PathBuf::from);
    if cfg!(windows) {
        std::env::var_os("LOCALAPPDATA").map_or_else(std::env::temp_dir, PathBuf::from).join("Ward-Beck").join("Audio Tap").join("proxies")
    } else if cfg!(target_os = "macos") {
        home().join("Library").join("Caches").join("Ward-Beck Audio Tap").join("proxies")
    } else {
        std::env::var_os("XDG_CACHE_HOME").map(PathBuf::from).filter(|folder| folder.is_absolute()).unwrap_or_else(|| home().join(".cache")).join("ward-beck-audio-tap").join("proxies")
    }
}

/// Finds the files of a recording by its UUID. Why a function that is given: SPROCKETS knows where recordings can be.
pub type Lookup = Box<dyn Fn(Uuid) -> Vec<PathBuf> + Send + Sync>;

/// The answer to a question for something out of the cache.
pub enum Answer<Content> {
    Ready(Content),
    /// It is being made or waits for its turn: the state of the recording.
    Waiting(Value),
    /// No recording with this UUID was found.
    NotFound,
    /// It cannot be made now: the state of the recording, with the reason.
    Failed(Value),
    /// The question itself is wrong.
    Wrong(String),
}

#[derive(Default)]
struct State {
    queue: VecDeque<(Uuid, PathBuf)>,
    running: Option<(Uuid, Arc<Progress>)>,
    working: bool,
    failures: HashMap<Uuid, Failure>,
    /// Where each recording was the last time.
    paths: HashMap<Uuid, PathBuf>,
}

impl State {
    fn is_busy_with(&self, identifier: Uuid) -> bool {
        self.running.as_ref().is_some_and(|(running, _)| *running == identifier) || self.queue.iter().any(|(queued, _)| *queued == identifier)
    }

    /// Tells if a job of this recording would only fail again.
    fn is_given_up(&self, identifier: Uuid, source: &Witness) -> bool {
        self.failures.get(&identifier).is_some_and(|failure| match failure.trouble {
            Trouble::Cancelled => true,
            Trouble::Source(_) => failure.source.as_ref() == Some(source),
            Trouble::Cache(_) => failure.at.elapsed() < RETRY,
        })
    }
}

/// A recording that was found.
struct Found {
    source: Source,
    /// None: the recording is not finished.
    key: Option<Key>,
    /// What the cache has of it as it is now.
    record: Option<Record>,
}

impl Found {
    /// Tells if there is something left to make.
    fn is_wanting(&self, bit_rate: u32) -> bool {
        self.key.is_some() && self.record.as_ref().is_none_or(|record| record.no_listening.is_none() && (!record.parts.contains_key(cache::LISTENING) || record.bit_rate != bit_rate))
    }
}

struct Shared {
    settings: Settings,
    cache: Cache,
    lookup: Lookup,
    guard: Guard,
    state: Mutex<State>,
    /// How many read each recording now.
    readers: Mutex<HashMap<Uuid, usize>>,
    /// Told when a job ends.
    ended: Condvar,
}

impl Shared {
    fn is_read(&self, identifier: Uuid) -> bool {
        self.readers.lock().unwrap_or_else(PoisonError::into_inner).contains_key(&identifier)
    }
}

/// The proxies of all recordings.
#[derive(Clone)]
pub struct Proxies(Arc<Shared>);

impl Proxies {
    /// `guard` is asked before anything of a recording is deleted or replaced.
    pub fn new(settings: Settings, lookup: Lookup, guard: Guard) -> Proxies {
        let cache = Cache::new(settings.folder.clone());
        Proxies(Arc::new(Shared { settings, cache, lookup, guard, state: Mutex::default(), readers: Mutex::default(), ended: Condvar::new() }))
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.0.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Finds recording `identifier`: where it was the last time, else where the cache saw it, else by the lookup.
    fn find(&self, identifier: Uuid) -> Option<Found> {
        let known = self.state().paths.get(&identifier).cloned();
        let recorded = || self.0.cache.contents().into_iter().filter(move |(key, ..)| key.identifier == identifier).filter_map(|(key, ..)| Some(self.0.cache.record(&key)?.source.path));
        let found = self.first_of(identifier, known).or_else(|| self.first_of(identifier, recorded())).or_else(|| self.first_of(identifier, (self.0.lookup)(identifier)))?;
        self.state().paths.insert(identifier, found.source.witness.path.clone());
        Some(found)
    }

    /// Opens the first of `paths` that is recording `identifier`; one whose proxies are there goes first.
    fn first_of(&self, identifier: Uuid, paths: impl IntoIterator<Item = PathBuf>) -> Option<Found> {
        let mut first = None;
        for source in paths.into_iter().filter_map(|path| Source::open(&path).ok()).filter(|source| source.identifier == identifier) {
            let key = source.stored_checksum.clone().map(|checksum| Key { identifier, checksum });
            let record = key.as_ref().and_then(|key| self.0.cache.record(key)).filter(|record| record.is_of(&source));
            let is_there = record.is_some();
            let found = Found { source, key, record };
            if is_there {
                return Some(found);
            }
            first.get_or_insert(found);
        }
        first
    }

    /// Puts a recording in the queue, if there is something to make and no job that has it. `again`: also when it failed.
    fn want(&self, found: &Found, again: bool) {
        let (identifier, witness) = (found.source.identifier, &found.source.witness);
        let mut state = self.state();
        if !found.is_wanting(self.0.settings.bit_rate) || state.is_busy_with(identifier) || (!again && state.is_given_up(identifier, witness)) {
            return;
        }
        state.failures.remove(&identifier);
        state.queue.push_back((identifier, witness.path.clone()));
        if !state.working {
            state.working = true;
            let proxies = self.clone();
            wbs_common::spawn_named("proxies-work", move || proxies.work());
        }
    }

    /// The thread: it does the jobs of the queue in turn, and ends when there are none.
    fn work(&self) {
        work::lower_priority();
        loop {
            let progress = Arc::new(Progress::default());
            let (identifier, path) = {
                let mut state = self.state();
                let Some((identifier, path)) = state.queue.pop_front() else {
                    state.working = false;
                    return;
                };
                state.running = Some((identifier, progress.clone()));
                (identifier, path)
            };
            let job = Job { cache: &self.0.cache, settings: &self.0.settings, progress: &progress, guard: &self.0.guard, is_read: &|identifier| self.0.is_read(identifier) };
            // A fault in one job must not stop the others.
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| job.run(&path))).unwrap_or_else(|_| Err(Trouble::Source("the work stopped with a fault".into())));
            // Before the state is held: every question waits for it.
            let source = result.is_err().then(|| Source::open(&path).ok().map(|source| source.witness)).flatten();
            let mut state = self.state();
            state.running = None;
            if let Err(trouble) = result {
                if trouble != Trouble::Cancelled {
                    wbs_log::warn("proxies", &format!("{identifier}: {}", trouble.text()));
                }
                state.failures.insert(identifier, Failure { trouble, source, at: Instant::now() });
            }
            self.0.ended.notify_all();
        }
    }

    /// Asks for the proxies of the recording at `path`, or of the one with `identifier`. A recorder calls this when it
    /// has closed a file. It gives the state of the recording, and does not wait for the work.
    pub fn make(&self, identifier: Option<Uuid>, path: Option<&Path>) -> Answer<Value> {
        let identifier = match (identifier, path) {
            (Some(identifier), None) => identifier,
            (None, None) => return Answer::Wrong("give the uuid or the path of a recording".into()),
            (identifier, Some(path)) => match Source::open(path) {
                Err(reason) => return Answer::Wrong(reason),
                Ok(source) if identifier.is_some_and(|identifier| identifier != source.identifier) => return Answer::Wrong("the recording at this path has another uuid".into()),
                Ok(source) => {
                    self.state().paths.insert(source.identifier, path.to_path_buf());
                    source.identifier
                }
            },
        };
        let Some(found) = self.find(identifier) else { return Answer::NotFound };
        self.want(&found, true);
        Answer::Ready(self.describe(&found))
    }

    /// Stops the job of a recording. Tells if there was one.
    pub fn cancel(&self, identifier: Uuid) -> bool {
        let mut state = self.state();
        let queued = state.queue.len();
        state.queue.retain(|(other, _)| *other != identifier);
        if state.queue.len() < queued {
            state.failures.insert(identifier, Failure { trouble: Trouble::Cancelled, source: None, at: Instant::now() });
            return true;
        }
        let running = state.running.as_ref().filter(|(running, _)| *running == identifier);
        running.map(|(_, progress)| progress.cancelled.store(true, Ordering::Relaxed)).is_some()
    }

    /// Stops all work.
    fn stop_all(&self) {
        let mut state = self.state();
        state.queue.clear();
        while let Some((_, progress)) = &state.running {
            progress.cancelled.store(true, Ordering::Relaxed);
            state = self.0.ended.wait(state).unwrap_or_else(PoisonError::into_inner);
            state.queue.clear();
        }
        state.failures.clear();
    }

    /// Waits until there is no work, at most `longest`. Tells if there is none. For tests and for tools.
    pub fn wait(&self, longest: Duration) -> bool {
        let state = self.state();
        let (state, _) = self.0.ended.wait_timeout_while(state, longest, |state| state.running.is_some() || !state.queue.is_empty()).unwrap_or_else(PoisonError::into_inner);
        state.running.is_none() && state.queue.is_empty()
    }

    /// Gives the state of the cache and of the work.
    pub fn status(&self) -> Value {
        let contents = self.0.cache.contents();
        let settings = &self.0.settings;
        let state = self.state();
        json!({
            "cache": {"folder": settings.folder.to_string_lossy(), "recordings": contents.len(), "bytes": contents.iter().map(|(_, size, _)| size).sum::<u64>(), "size_limit": settings.size_limit, "expire_days": settings.expire_days},
            "bit_rate": settings.bit_rate,
            "samples_per_point": peaks::LEVELS,
            "running": state.running.as_ref().map(|(identifier, progress)| json!({"uuid": identifier.to_string(), "progress": progress.part_done()})),
            "queue": state.queue.iter().map(|(identifier, _)| identifier.to_string()).collect::<Vec<_>>(),
            "failed": state.failures.iter().map(|(identifier, failure)| json!({"uuid": identifier.to_string(), "reason": failure.trouble.text()})).collect::<Vec<_>>(),
        })
    }

    /// Gives the state of one recording, and asks for what is missing.
    pub fn state_of(&self, identifier: Uuid) -> Option<Value> {
        let found = self.find(identifier)?;
        self.want(&found, false);
        Some(self.describe(&found))
    }

    /// Describes a recording: `state` is ready, running, queued, growing, failed or absent. What is there can be read in every
    /// state: the peaks are ready before the listening proxy is.
    fn describe(&self, found: &Found) -> Value {
        let identifier = found.source.identifier;
        let state = self.state();
        let running = state.running.as_ref().filter(|(running, _)| *running == identifier).map(|(_, progress)| progress);
        let failure = state.failures.get(&identifier).map(|failure| failure.trouble.text());
        let (name, reason) = match (&found.key, running) {
            (None, _) => ("growing", Some(NOT_FINISHED.to_string())),
            (_, Some(_)) => ("running", None),
            _ if state.is_busy_with(identifier) => ("queued", None),
            _ if !found.is_wanting(self.0.settings.bit_rate) => ("ready", None),
            _ if failure.is_some() => ("failed", failure),
            _ => ("absent", None),
        };
        let mut answer = json!({"uuid": identifier.to_string(), "audio_sha256": found.source.stored_checksum, "state": name, "reason": reason, "progress": running.map(|progress| progress.part_done())});
        if let Some(record) = &found.record {
            answer["sample_rate"] = json!(record.sample_rate);
            answer["channels"] = json!(record.channels);
            answer["frames"] = json!(record.frames);
            answer["peaks"] = peaks::LEVELS.iter().map(|level| json!({"samples_per_point": level, "points": peaks::points(record.frames, *level)})).collect();
            answer["picture"] = json!({"bytes": record.parts.get(cache::PICTURE).map(|part| part.length)});
            answer["listening"] = record.parts.get(cache::LISTENING).map_or(Value::Null, |part| json!({"bytes": part.length, "bit_rate": record.bit_rate, "mix": listening::mix_name(record.channels)}));
            answer["no_listening"] = json!(record.no_listening);
        }
        answer
    }

    /// Opens the file `name` of a recording. Damaged: it is thrown away and asked for again, unless it has to stay.
    fn open(&self, identifier: Uuid, name: &str) -> Answer<(File, Record)> {
        let Some(mut found) = self.find(identifier) else { return Answer::NotFound };
        if let (Some(key), Some(record)) = (&found.key, &found.record) {
            if let Some(reason) = record.no_listening.as_ref().filter(|_| name == cache::LISTENING) {
                return Answer::Failed(json!({"uuid": identifier.to_string(), "state": "failed", "reason": reason}));
            }
            if let Some(part) = record.parts.get(name) {
                match self.0.cache.open(key, name, part) {
                    Ok(file) => return Answer::Ready((file, record.clone())),
                    Err(reason) => {
                        if let Err(held) = expiry::may_go(&self.0.guard, identifier) {
                            return Answer::Failed(json!({"uuid": identifier.to_string(), "state": "failed", "reason": format!("{reason}, and it is not made again: {held}")}));
                        }
                        wbs_log::warn("proxies", &format!("{identifier}: {reason}; it is made again"));
                        self.0.cache.delete(key);
                        found.record = None;
                    }
                }
            }
        }
        self.want(&found, false);
        let state = self.describe(&found);
        if matches!(state["state"].as_str(), Some("queued" | "running")) { Answer::Waiting(state) } else { Answer::Failed(state) }
    }

    /// Opens the file `name` and gives what `read` takes from it.
    fn read(&self, identifier: Uuid, name: &str, read: impl FnOnce(File, &Record) -> Result<Vec<u8>, String>) -> Answer<Vec<u8>> {
        let _reading = self.reading(identifier);
        match self.open(identifier, name) {
            Answer::Ready((file, record)) => read(file, &record).map_or_else(Answer::Wrong, Answer::Ready),
            Answer::Waiting(state) => Answer::Waiting(state),
            Answer::Failed(state) => Answer::Failed(state),
            Answer::NotFound => Answer::NotFound,
            Answer::Wrong(reason) => Answer::Wrong(reason),
        }
    }

    /// Gives `count` points from point `from` on as a peak file (peaks.rs), at the zoom level `samples_per_point`. None: the
    /// coarsest level that fills a page, and all points. One answer has at most MOST_PEAKS bytes: its header says how
    /// many points it holds.
    pub fn peaks(&self, identifier: Uuid, samples_per_point: Option<u32>, from: u64, count: Option<u64>) -> Answer<Vec<u8>> {
        if samples_per_point.is_some_and(|level| !peaks::LEVELS.contains(&level)) {
            return Answer::Wrong(format!("samples_per_point is one of {:?}", peaks::LEVELS));
        }
        let level_for = |frames: u64| peaks::LEVELS.into_iter().rev().find(|level| peaks::points(frames, *level) >= POINTS_OF_A_PAGE).unwrap_or(peaks::LEVELS[0]);
        let level = match samples_per_point {
            Some(level) => level,
            None => match self.open(identifier, cache::PICTURE) {
                Answer::Ready((_, record)) => level_for(record.frames),
                // The next question gives the reason.
                _ => peaks::LEVELS[0],
            },
        };
        self.read(identifier, &cache::peaks_name(level), |mut file, record| {
            let point = peaks::point_size(record.channels);
            let left = peaks::points(record.frames, level).saturating_sub(from);
            let count = count.unwrap_or(left).min(left).min(MOST_PEAKS / point);
            let mut bytes = peaks::header(record.sample_rate, level, count, record.channels).to_vec();
            let start = peaks::HEADER_SIZE + from.min(peaks::points(record.frames, level)) * point;
            file.seek(SeekFrom::Start(start)).and_then(|_| file.take(count * point).read_to_end(&mut bytes)).map_err(|error| error.to_string())?;
            Ok(bytes)
        })
    }

    /// Gives the waveform picture, a PNG (Portable Network Graphics) file.
    pub fn picture(&self, identifier: Uuid) -> Answer<Vec<u8>> {
        self.read(identifier, cache::PICTURE, |file, _| all_of(file))
    }

    /// Gives the listening proxy, an Ogg Opus file: all of it, or `seconds` seconds from second `from` on.
    pub fn listening(&self, identifier: Uuid, from: u64, seconds: Option<u64>) -> Answer<Vec<u8>> {
        self.read(identifier, cache::LISTENING, |mut file, _| {
            if from == 0 && seconds.is_none() {
                return all_of(file);
            }
            let start = from.saturating_mul(pages::TIME_RATE);
            let end = seconds.map_or(u64::MAX, |seconds| start.saturating_add(seconds.saturating_mul(pages::TIME_RATE)));
            pages::part(&mut file, start, end, MOST_SOUND as usize).map_err(|error| error.to_string())?.ok_or_else(|| TOO_LONG.into())
        })
    }
}

/// Why a whole proxy is not given.
const TOO_LONG: &str = "too much sound for one answer: ask for a part with from and seconds";

/// Reads all of a file, when one answer can hold it.
fn all_of(mut file: File) -> Result<Vec<u8>, String> {
    if file.metadata().map_err(|error| error.to_string())?.len() > MOST_SOUND {
        return Err(TOO_LONG.into());
    }
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes).map_err(|error| error.to_string())?;
    Ok(bytes)
}

#[cfg(test)]
mod tests;
