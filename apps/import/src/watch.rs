// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The watch folder: each audio file that somebody puts into it is imported by itself
//! (WardBeckSystems/WBSps.ca-Site-building-tools#144).
//!
//! - **Set where the Tap is started**, as the other folders of IMPORT: `WBS_IMPORT_WATCH` is a list of folders, each inside a folder
//!   of `WBS_IMPORT_SOURCES`. `WBS_IMPORT_WATCH_STORE` is the store that the files go into; it can be left out when there is one
//!   store. Without `WBS_IMPORT_WATCH` nothing is watched.
//! - **Only a file that stopped growing.** A file is taken when its length and the time of its last change stayed the same for
//!   `WBS_IMPORT_WATCH_SETTLE_SECONDS` (30). The import itself checks once more that the file did not change under the copy.
//! - **The file in the watch folder stays.** IMPORT only reads its sources. What was taken is remembered by its path, its length and
//!   its time in `import-watch.json` beside the log, so it is not read again after a restart. A file that changed is taken again.
//! - **A refused file goes to the quarantine of the store with its reasons**, as in every import. A file that could not be read at
//!   all is tried again after ten minutes, and the status tells why.
//! - It is the queue of the imports that does the work: one file at a time, on the thread of the imports, at the lowest priority.
//!   The watch only looks at names, lengths and times. No audio thread is involved.

use crate::desk::Desk;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use wbs_ingest::{waves_in, Allowed};

/// The names of the settings.
const FOLDERS: &str = "WBS_IMPORT_WATCH";
const STORE: &str = "WBS_IMPORT_WATCH_STORE";
const SETTLE_SECONDS: &str = "WBS_IMPORT_WATCH_SETTLE_SECONDS";
/// How long a file has to stay the same when the owner did not say it, and the limits of what can be said.
const SETTLE: u64 = 30;
const SETTLE_LIMITS: std::ops::RangeInclusive<u64> = 1..=86_400;
/// The time between two looks.
pub(crate) const BETWEEN_LOOKS: Duration = Duration::from_secs(5);
/// The time before a file that could not be imported is tried again.
const TRY_AGAIN: Duration = Duration::from_secs(600);
/// The most files of one job. Why: a job keeps the result of each of them, up to a limit.
const MOST_AT_A_TIME: usize = 200;
/// The results that mean that the file is in the store or in its quarantine now.
const TAKEN: [&str; 3] = ["imported", "quarantined", "already_there"];

/// What the owner set.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Watch {
    pub folders: Vec<PathBuf>,
    pub store: PathBuf,
    pub settle: Duration,
}

impl Watch {
    /// Reads the settings of the start. None: nothing is watched. An error: a setting that cannot be used, and then nothing is watched.
    pub fn from_environment(allowed: &Allowed) -> Result<Option<Watch>, String> {
        let folders: Vec<PathBuf> = std::env::var_os(FOLDERS).map(|list| std::env::split_paths(&list).filter(|folder| !folder.as_os_str().is_empty()).collect()).unwrap_or_default();
        let store = std::env::var_os(STORE).filter(|store| !store.is_empty()).map(PathBuf::from);
        let settle = std::env::var(SETTLE_SECONDS).ok();
        Watch::of(allowed, folders, store, settle.as_deref())
    }

    /// Checks the settings against the allowed folders.
    pub fn of(allowed: &Allowed, folders: Vec<PathBuf>, store: Option<PathBuf>, settle: Option<&str>) -> Result<Option<Watch>, String> {
        if folders.is_empty() {
            return Ok(None);
        }
        if let Some(folder) = folders.iter().find(|folder| !allowed.sources().iter().any(|source| folder.starts_with(source))) {
            return Err(format!("{FOLDERS}: {} is not inside a folder of WBS_IMPORT_SOURCES", folder.display()));
        }
        let store = match (store, allowed.stores()) {
            (Some(store), stores) if stores.contains(&store) => store,
            (Some(store), _) => return Err(format!("{STORE}: {} is not a folder of WBS_IMPORT_STORES", store.display())),
            (None, [only]) => only.clone(),
            (None, _) => return Err(format!("{STORE}: say which store the watched files go into")),
        };
        let seconds = match settle.map(|text| text.trim().parse::<u64>()) {
            None => SETTLE,
            Some(Ok(seconds)) if SETTLE_LIMITS.contains(&seconds) => seconds,
            Some(_) => return Err(format!("{SETTLE_SECONDS}: a whole number of seconds from {} to {}", SETTLE_LIMITS.start(), SETTLE_LIMITS.end())),
        };
        Ok(Some(Watch { folders, store, settle: Duration::from_secs(seconds) }))
    }
}

/// What tells that a file is still the one that was looked at: its length, and the time of its last change in nanoseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Stamp {
    bytes: u64,
    modified_nanoseconds: u64,
}

impl Stamp {
    fn of(path: &Path) -> Option<Stamp> {
        let metadata = path.metadata().ok()?;
        let modified = metadata.modified().ok()?.duration_since(UNIX_EPOCH).map_or(0, |since| since.as_nanos() as u64);
        Some(Stamp { bytes: metadata.len(), modified_nanoseconds: modified })
    }
}

/// A file that was taken: as it was, what became of it, and when.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Taken {
    #[serde(flatten)]
    stamp: Stamp,
    outcome: String,
    unix_seconds: u64,
}

/// The file beside the log.
#[derive(Debug, Default, Serialize, Deserialize)]
struct Memory {
    taken: BTreeMap<PathBuf, Taken>,
}

/// The watch while it runs.
pub(crate) struct Watcher {
    watch: Watch,
    memory_file: PathBuf,
    memory: Memory,
    /// The files that are not taken yet: as the last look found each, and since when it is so.
    growing: HashMap<PathBuf, (Stamp, Instant)>,
    /// The job that imports now, with its files as they were when it was asked for.
    job: Option<(u64, Vec<(PathBuf, Stamp)>)>,
    /// The files that could not be imported: why, and when each is tried again.
    failed: HashMap<PathBuf, (String, Instant)>,
    /// Why the last look could not read a folder, or keep its memory.
    error: Option<String>,
}

impl Watcher {
    /// Makes the watch, with what `memory_file` remembers. A memory that cannot be read is put aside: the files are then looked at
    /// again, and those that are in the store are found there by their checksums.
    pub fn new(watch: Watch, memory_file: &Path) -> Watcher {
        let memory = match std::fs::read_to_string(memory_file) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|error| {
                let aside = memory_file.with_extension("damaged.json");
                let _ = std::fs::rename(memory_file, &aside);
                wbs_log::warn("import", &format!("{}: {error}; it is now {}", memory_file.display(), aside.display()));
                Memory::default()
            }),
            Err(_) => Memory::default(),
        };
        Watcher { watch, memory_file: memory_file.into(), memory, growing: HashMap::new(), job: None, failed: HashMap::new(), error: None }
    }

    /// Writes the memory beside its file and renames it, so that a stop never leaves half of it.
    fn save(&mut self) {
        let beside = self.memory_file.with_extension("json.new");
        let written = serde_json::to_string(&self.memory).map_err(std::io::Error::other).and_then(|text| {
            std::fs::write(&beside, text)?;
            std::fs::rename(&beside, &self.memory_file)
        });
        if let Err(error) = written {
            self.trouble(format!("{}: {error}", self.memory_file.display()));
        }
    }

    /// Keeps a reason for the status, and logs it when it is a new one.
    fn trouble(&mut self, reason: String) {
        if self.error.as_ref() != Some(&reason) {
            wbs_log::warn("import", &format!("the watch folder: {reason}"));
        }
        self.error = Some(reason);
    }

    /// Notes what became of the files of the job that ended. False: the job still runs.
    fn settle_job(&mut self, desk: &Desk, now: Instant) -> bool {
        let Some((number, files)) = self.job.take() else { return true };
        let Some(outcomes) = desk.ended(number) else {
            self.job = Some((number, files));
            return false;
        };
        let at = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs());
        for (path, stamp) in files {
            let outcome = outcomes.get(path.to_string_lossy().as_ref());
            match outcome.filter(|(outcome, _)| TAKEN.contains(&outcome.as_str())) {
                Some((outcome, _)) => {
                    self.failed.remove(&path);
                    self.memory.taken.insert(path, Taken { stamp, outcome: outcome.clone(), unix_seconds: at });
                }
                None => {
                    let reason = outcome.map_or_else(|| "the import was stopped before this file".to_string(), |(outcome, error)| format!("{outcome}: {error}"));
                    self.failed.insert(path, (reason, now + TRY_AGAIN));
                }
            }
        }
        self.save();
        true
    }

    /// Looks into the watch folders, and asks for the import of the files that stopped growing. `now` is the moment of the look.
    pub fn look(&mut self, desk: &Desk, allowed: &Allowed, now: Instant) {
        if !self.settle_job(desk, now) {
            return;
        }
        let (mut there, mut ready, mut is_complete) = (HashSet::new(), Vec::new(), true);
        for folder in self.watch.folders.clone() {
            match waves_in(allowed, &folder) {
                Ok(files) => files.into_iter().for_each(|path| self.look_at(path, now, &mut there, &mut ready)),
                Err(failure) => {
                    is_complete = false;
                    self.trouble(failure.to_string());
                }
            }
        }
        self.growing.retain(|path, _| there.contains(path));
        self.failed.retain(|path, _| there.contains(path));
        if is_complete {
            self.error = None;
            // A file that left the watch folder is forgotten: one that comes back with its name is a new file.
            let count = self.memory.taken.len();
            self.memory.taken.retain(|path, _| there.contains(path));
            if self.memory.taken.len() != count {
                self.save();
            }
        }
        ready.truncate(MOST_AT_A_TIME);
        if ready.is_empty() {
            return;
        }
        match desk.add_files(&self.watch.store, ready.iter().map(|(path, _)| path.clone()).collect()) {
            Ok(number) => {
                wbs_log::information("import", &format!("the watch folder: {} files go into job {number}", ready.len()));
                self.growing.retain(|path, _| !ready.iter().any(|(taken, _)| taken == path));
                self.job = Some((number, ready));
            }
            Err(reason) => self.trouble(reason),
        }
    }

    /// Looks at one file: it is ready when it is not taken as it is, and stayed the same for long enough.
    fn look_at(&mut self, path: PathBuf, now: Instant, there: &mut HashSet<PathBuf>, ready: &mut Vec<(PathBuf, Stamp)>) {
        there.insert(path.clone());
        let Some(stamp) = Stamp::of(&path) else { return };
        if self.memory.taken.get(&path).is_some_and(|taken| taken.stamp == stamp) || self.failed.get(&path).is_some_and(|(_, again)| now < *again) {
            return;
        }
        match self.growing.get(&path) {
            Some((before, since)) if *before == stamp => {
                if now.duration_since(*since) >= self.watch.settle {
                    ready.push((path, stamp));
                }
            }
            _ => {
                self.growing.insert(path, (stamp, now));
            }
        }
    }

    /// Gives the watch for the status: `{folders, store, settle_seconds, waiting, importing, taken, failed: [{path, reason}], error}`.
    pub fn status(&self) -> Value {
        let failed: Vec<Value> = self.failed.iter().take(100).map(|(path, (reason, _))| json!({"path": path, "reason": reason})).collect();
        json!({
            "folders": self.watch.folders, "store": self.watch.store, "settle_seconds": self.watch.settle.as_secs(),
            "waiting": self.growing.len(), "importing": self.job.as_ref().map_or(0, |(_, files)| files.len()), "taken": self.memory.taken.len(),
            "failed": failed, "error": self.error,
        })
    }
}
