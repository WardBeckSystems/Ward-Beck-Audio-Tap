// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What waits for its measurement, what failed, and what is known of the recordings.
//!
//! A recording is measured by itself when it was finished after the first start of this plugin. Older ones only when somebody
//! asks: there can be thousands. What waits, what failed and the time of the first start are in a file, for the next start.

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashSet};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};
use uuid::Uuid;

/// The most entries of each list that one GET gives.
const MOST_LISTED: usize = 1000;
/// The most finished recordings that wait to be told to the catalogue and the proxies. The next look brings the rest.
const MOST_TO_TELL: usize = 10_000;

/// Gives a time in whole seconds since 1970.
pub(crate) fn seconds(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map_or(0, |since| since.as_secs())
}

/// What tells that a file is still the one that was read: its length, and the time of its last change in nanoseconds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Stamp {
    length: u64,
    modified: u64,
}

impl Stamp {
    pub fn of(path: &Path) -> std::io::Result<Stamp> {
        let metadata = path.metadata()?;
        let modified = metadata.modified()?.duration_since(UNIX_EPOCH).map_or(0, |since| since.as_nanos() as u64);
        Ok(Stamp { length: metadata.len(), modified })
    }
}

/// A recording, as the last look found it.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Recording {
    pub path: PathBuf,
    pub asset: Option<Uuid>,
    /// The checksum that was put on record when the file was finished. None: it is not finished, or another machine made it.
    pub audio_sha256: Option<String>,
    pub stamp: Stamp,
    /// The time of the last change of the file or of its sidecar, in seconds since 1970.
    pub finished_at: u64,
    /// True: a profile of this version of the engine is stored for its audio.
    pub is_measured: bool,
}

/// One recording that waits.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(crate) struct Job {
    pub path: PathBuf,
    pub uuid: Option<Uuid>,
    /// True: a person asked for it.
    pub asked: bool,
}

/// One recording that could not be measured.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Failed {
    path: PathBuf,
    uuid: Option<Uuid>,
    reason: String,
    /// When, in seconds since 1970.
    at: u64,
    /// The file as it was, and its checksum on record. It is not tried again by itself while both are the same.
    stamp: Option<Stamp>,
    audio_sha256: Option<String>,
}

/// The audio of a file that has no checksum on record, as the measurement found it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Found {
    stamp: Stamp,
    audio_sha256: String,
}

/// What the file of the queue has.
#[derive(Debug, Serialize, Deserialize)]
struct Saved {
    /// The first start, in seconds since 1970. A recording that was finished before it is an old one.
    automatic_since: u64,
    waiting: Vec<Job>,
    failed: Vec<Failed>,
    found: BTreeMap<PathBuf, Found>,
    /// The time when the newest recording that the catalogue and the proxies were told of was finished, in seconds since 1970.
    /// A queue from before this value has none: then it is the first start.
    #[serde(default)]
    told_until: u64,
}

/// How a measurement ended.
#[derive(Debug, PartialEq)]
pub(crate) enum Outcome {
    /// With the checksum of the audio that was measured.
    Stored(String),
    Failed(String),
    /// The Tap ends, or nobody wants it any more.
    Stopped,
    /// The disk refused the profile: the recording waits on.
    NotStored,
}

pub(crate) struct Queue {
    file: PathBuf,
    saved: Saved,
    known: BTreeMap<PathBuf, Recording>,
    /// The recording that is measured now. It is also the one in `waiting`, so that a stop of the Tap does not lose it.
    running: Option<PathBuf>,
    /// The folders and sidecars that the last looks could not read.
    unread: BTreeMap<PathBuf, String>,
    /// Why the queue could not be written, or a profile could not be stored.
    pub error: Option<String>,
    /// The finished recordings that the catalogue and the proxies were not told of yet (finished.rs), the oldest first.
    to_tell: Vec<Recording>,
    /// Why nothing is measured now, though something waits.
    pub paused: Option<String>,
    /// True: somebody asked for something, and the thread did not see it yet.
    pub is_woken: bool,
}

impl Queue {
    /// Reads the queue from `file`. A damaged file is put aside, not lost.
    pub fn open(file: &Path, now: SystemTime) -> Queue {
        let read = std::fs::read_to_string(file).map_err(|error| (error.kind() == ErrorKind::NotFound, error.to_string()));
        let mut error = None;
        let saved = read.and_then(|text| serde_json::from_str(&text).map_err(|reason| (false, reason.to_string()))).unwrap_or_else(|(is_new, reason)| {
            if !is_new {
                let aside = file.with_extension(format!("damaged-{}.json", seconds(now)));
                let kept = std::fs::rename(file, &aside).map_or_else(|error| format!("it could not be put aside: {error}"), |()| format!("it is now {}", aside.display()));
                error = Some(format!("{}: {reason}; {kept}. Recordings from before now are measured when somebody asks", file.display()));
            }
            Saved { automatic_since: seconds(now), waiting: Vec::new(), failed: Vec::new(), found: BTreeMap::new(), told_until: 0 }
        });
        let mut queue = Queue { file: file.into(), saved, known: BTreeMap::new(), running: None, unread: BTreeMap::new(), error, to_tell: Vec::new(), paused: None, is_woken: false };
        if let Some(reason) = &queue.error {
            wbs_log::error("audio-profiles", reason);
        }
        queue.save();
        queue
    }

    /// Writes the queue beside its file and renames it, so that a stop never leaves half of it.
    fn save(&mut self) {
        let beside = self.file.with_extension("json.new");
        let written = serde_json::to_string(&self.saved).map_err(std::io::Error::other).and_then(|text| {
            self.file.parent().map_or(Ok(()), std::fs::create_dir_all)?;
            std::fs::write(&beside, text)?;
            std::fs::rename(&beside, &self.file)
        });
        if let Err(error) = written {
            self.trouble(format!("{}: {error}", self.file.display()));
        }
    }

    /// Keeps an error for the route, and logs it when it is a new one.
    pub fn trouble(&mut self, reason: String) {
        if self.error.as_ref() != Some(&reason) {
            wbs_log::error("audio-profiles", &reason);
        }
        self.error = Some(reason);
    }

    fn waits(&self, path: &Path) -> bool {
        self.saved.waiting.iter().any(|job| job.path == path)
    }

    fn failure(&self, path: &Path) -> Option<&Failed> {
        self.saved.failed.iter().find(|failed| failed.path == path)
    }

    /// Gives the checksum of the audio when the file did not change since it was found.
    pub fn found(&self, path: &Path, stamp: Stamp) -> Option<String> {
        self.saved.found.get(path).filter(|found| found.stamp == stamp).map(|found| found.audio_sha256.clone())
    }

    /// Takes the new and changed recordings of a look, and those that `is_there` does not find are forgotten.
    pub fn learn(&mut self, recordings: Vec<Recording>, unread: BTreeMap<PathBuf, String>, is_there: impl Fn(&Path) -> bool) {
        self.known.retain(|path, _| is_there(path));
        self.saved.found.retain(|path, _| is_there(path));
        // Each look tells again of a folder that cannot be read, but of a sidecar only when it changed.
        self.unread.retain(|path, _| path.is_file());
        for recording in &recordings {
            self.unread.remove(&PathBuf::from(format!("{}.json", recording.path.display())));
        }
        self.unread.extend(unread);
        let mut is_changed = false;
        for recording in recordings {
            self.note_finished(&recording);
            is_changed |= self.take(&recording);
            self.known.insert(recording.path.clone(), recording);
        }
        if is_changed {
            self.save();
        }
    }

    /// Keeps a new or changed recording for the catalogue and the proxies when it is finished, and was so after the first start
    /// and not before the last one that they were told of. The last one is told once more after a restart, which changes nothing.
    fn note_finished(&mut self, recording: &Recording) {
        let since = self.saved.automatic_since.max(self.saved.told_until);
        if recording.audio_sha256.is_none() || recording.finished_at < since || self.to_tell.len() >= MOST_TO_TELL {
            return;
        }
        self.to_tell.retain(|known| known.path != recording.path);
        let place = self.to_tell.partition_point(|known| known.finished_at <= recording.finished_at);
        self.to_tell.insert(place, recording.clone());
    }

    /// Gives the oldest finished recording that the catalogue and the proxies were not told of.
    pub fn next_to_tell(&self) -> Option<Recording> {
        self.to_tell.first().cloned()
    }

    /// Notes that the catalogue and the proxies have this recording now.
    pub fn told(&mut self, recording: &Recording) {
        self.to_tell.retain(|known| known.path != recording.path);
        if recording.finished_at > self.saved.told_until {
            self.saved.told_until = recording.finished_at;
            self.save();
        }
    }

    /// Puts a new or changed recording in the queue when it is one to measure. Tells if the queue changed.
    fn take(&mut self, recording: &Recording) -> bool {
        let path = &recording.path;
        let is_same_failure = |failed: &Failed| failed.stamp == Some(recording.stamp) && failed.audio_sha256 == recording.audio_sha256;
        if self.waits(path) || self.failure(path).is_some_and(|failed| is_same_failure(failed) && !recording.is_measured) {
            return false;
        }
        let count = self.saved.failed.len();
        self.saved.failed.retain(|failed| failed.path != *path);
        let is_wanted = !recording.is_measured && recording.audio_sha256.is_some() && recording.finished_at >= self.saved.automatic_since;
        if is_wanted {
            self.saved.waiting.push(Job { path: path.clone(), uuid: recording.asset, asked: false });
        }
        is_wanted || self.saved.failed.len() != count
    }

    /// Tells if this recording is from before the first start and was never measured.
    fn is_old(&self, recording: &Recording) -> bool {
        recording.audio_sha256.is_some() && !recording.is_measured && !self.waits(&recording.path) && self.failure(&recording.path).is_none()
    }

    /// Puts the recordings that `is_asked` finds in the queue, behind those that a person asked for before and in front of the
    /// others. Gives how many were found, how many of them are in the queue now, and how many need no measurement.
    fn ask(&mut self, is_asked: impl Fn(&Queue, &Recording) -> bool) -> (usize, usize, usize) {
        let asked: Vec<Recording> = self.known.values().filter(|recording| is_asked(self, recording)).cloned().collect();
        let mut jobs = Vec::new();
        for recording in asked.iter().filter(|recording| !recording.is_measured) {
            self.saved.failed.retain(|failed| failed.path != recording.path);
            if self.running.as_ref() != Some(&recording.path) {
                self.saved.waiting.retain(|job| job.path != recording.path);
                jobs.push(Job { path: recording.path.clone(), uuid: recording.asset, asked: true });
            }
        }
        let queued = asked.iter().filter(|recording| !recording.is_measured).count();
        let place = self.saved.waiting.iter().take_while(|job| job.asked || self.running.as_ref() == Some(&job.path)).count();
        self.saved.waiting.splice(place..place, jobs);
        self.save();
        (asked.len(), queued, asked.len() - queued)
    }

    /// Asks for one recording. None: it is in no known folder.
    pub fn ask_for(&mut self, is_asked: impl Fn(&Recording) -> bool) -> Option<Value> {
        let (found, queued, measured) = self.ask(|_, recording| is_asked(recording));
        (found > 0).then(|| json!({"queued": queued, "measured": measured}))
    }

    /// Asks for all the old recordings.
    pub fn ask_for_old(&mut self) -> Value {
        json!({"queued": self.ask(Queue::is_old).1})
    }

    /// Takes back what a person asked for.
    pub fn stop(&mut self) -> Value {
        let count = self.saved.waiting.len();
        self.saved.waiting.retain(|job| !job.asked);
        self.save();
        json!({"removed": count - self.saved.waiting.len()})
    }

    /// Gives the next recording to measure, and what is known of it.
    pub fn next(&mut self) -> Option<(Job, Option<Recording>)> {
        let job = self.saved.waiting.first()?.clone();
        self.running = Some(job.path.clone());
        let recording = self.known.get(&job.path).cloned();
        Some((job, recording))
    }

    pub fn has_work(&self) -> bool {
        !self.saved.waiting.is_empty()
    }

    /// Tells if the recording that is measured is still wanted.
    pub fn is_running_wanted(&self) -> bool {
        self.running.as_ref().is_some_and(|path| self.waits(path))
    }

    /// Ends the measurement of `job`. `stamp` and `audio_sha256` are those of the file before it, None when it is gone.
    pub fn finish(&mut self, job: &Job, stamp: Option<Stamp>, audio_sha256: Option<String>, outcome: Outcome) {
        self.running = None;
        self.paused = None;
        match outcome {
            Outcome::Stopped | Outcome::NotStored => return,
            // It was finished, or finished again, while it was read: it stays in the queue as it is now.
            Outcome::Failed(_) if self.known.get(&job.path).is_some_and(|recording| Some(recording.stamp) != stamp && recording.audio_sha256.is_some()) => return,
            Outcome::Stored(measured) => {
                self.error = None;
                if let Some(recording) = self.known.get_mut(&job.path) {
                    recording.is_measured = true;
                }
                if let (None, Some(stamp)) = (&audio_sha256, stamp) {
                    self.saved.found.insert(job.path.clone(), Found { stamp, audio_sha256: measured });
                }
            }
            Outcome::Failed(reason) => {
                wbs_log::warn("audio-profiles", &format!("{}: {reason}", job.path.display()));
                self.saved.failed.retain(|failed| failed.path != job.path);
                self.saved.failed.push(Failed { path: job.path.clone(), uuid: job.uuid, reason, at: seconds(SystemTime::now()), stamp, audio_sha256 });
            }
        }
        self.saved.waiting.retain(|waiting| waiting.path != job.path);
        self.save();
    }

    /// Gives the paths that wait, and those that failed.
    fn paths(&self) -> [HashSet<&Path>; 2] {
        [self.saved.waiting.iter().map(|job| job.path.as_path()).collect(), self.saved.failed.iter().map(|failed| failed.path.as_path()).collect()]
    }

    fn state_of(&self, recording: &Recording, [waiting, failed]: &[HashSet<&Path>; 2]) -> &'static str {
        let path = recording.path.as_path();
        if self.running.as_deref() == Some(path) {
            "measuring"
        } else if waiting.contains(path) {
            "waiting"
        } else if failed.contains(path) {
            "failed"
        } else if recording.is_measured {
            "measured"
        } else if recording.audio_sha256.is_none() {
            "unfinished"
        } else {
            "old"
        }
    }

    /// Gives the state in numbers, with no path in it: every control protocol reads it.
    pub fn status(&self) -> Value {
        let mut counts: BTreeMap<&str, usize> = BTreeMap::new();
        let paths = self.paths();
        for recording in self.known.values() {
            *counts.entry(self.state_of(recording, &paths)).or_default() += 1;
        }
        let count = |state: &str| counts.get(state).copied().unwrap_or(0);
        let is_running = self.running.is_some();
        let state = match (self.has_work(), &self.paused, is_running) {
            (false, _, _) => "idle",
            (true, Some(_), _) => "paused",
            (true, None, true) => "measuring",
            (true, None, false) => "waiting",
        };
        json!({
            "state": state, "paused": self.paused, "running": is_running, "waiting": self.saved.waiting.len() - usize::from(self.is_running_wanted()),
            "failed": self.saved.failed.len(), "old": count("old"), "unfinished": count("unfinished"), "measured": count("measured"),
            "to_tell": self.to_tell.len(), "unread": self.unread.len(), "error": self.error.as_ref().map(|_| "GET /api/audio-profiles?list=1 tells it"), "automatic_since": self.saved.automatic_since,
        })
    }

    /// Gives the lists, with the paths.
    pub fn lists(&self) -> Value {
        let (running, waiting): (Vec<&Job>, Vec<&Job>) = self.saved.waiting.iter().partition(|job| self.running.as_ref() == Some(&job.path));
        let failed = self.saved.failed.iter().rev().take(MOST_LISTED).map(|failed| json!({"path": failed.path, "uuid": failed.uuid, "reason": failed.reason, "at": failed.at}));
        let unread = self.unread.iter().take(MOST_LISTED).map(|(path, reason)| json!({"path": path, "reason": reason}));
        json!({
            "running": running.first(), "waiting": waiting.iter().take(MOST_LISTED).collect::<Vec<_>>(), "failed": failed.collect::<Vec<_>>(),
            "unread": unread.collect::<Vec<_>>(), "error": self.error,
        })
    }

    /// Gives each file of the recording `asset`. None: it is in no known folder.
    pub fn files_of(&self, asset: Uuid) -> Option<Value> {
        let paths = self.paths();
        let of_asset = self.known.values().filter(|recording| recording.asset == Some(asset));
        let files: Vec<Value> = of_asset.map(|recording| json!({"path": recording.path, "state": self.state_of(recording, &paths), "reason": self.failure(&recording.path).map(|failed| &failed.reason)})).collect();
        (!files.is_empty()).then(|| json!({"files": files}))
    }
}
