// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The looks into the folders, and the measurements, one after the other.
//!
//! Nobody tells the Tap that a file is finished. The last thing that SPROCKETS and IMPORT write is the checksum of its audio in
//! the record beside it (`<name>.wav.json`), as the scrubber of the asset ledger reads it. So each look takes the files that
//! are new or changed, and those with a checksum are finished.

use crate::finished::Told;
use crate::pause::Watch;
use crate::queue::{seconds, Outcome, Queue, Recording, Stamp};
use std::collections::BTreeMap;
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{Condvar, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant, SystemTime};
use wbs_asset_ledger::{recording_folders, ChangedList, KnownFile, Wave};
use wbs_audio_profile::{lower_this_thread, profile_file_in_turns, read_profile, store_profile, Options, Profile, Step};

/// The time from one look to the next. A look reads only the names and times of the files that did not change.
pub(crate) const BETWEEN_LOOKS: Duration = Duration::from_secs(60);

/// The time after a profile could not be stored: a disk that is full stays full for a while.
const AFTER_TROUBLE: Duration = Duration::from_secs(600);

/// What follows a measurement.
#[derive(Debug, PartialEq)]
pub(crate) enum After {
    Next,
    /// Nothing waits.
    Nothing,
    /// The profile could not be stored.
    Trouble,
}

/// The queue, and where the profiles go.
pub(crate) struct Keeper {
    queue: Mutex<Queue>,
    woken: Condvar,
    profiles: PathBuf,
}

/// Gives the folders with recordings: those of SPROCKETS and the stores of IMPORT.
pub(crate) fn folders() -> Vec<PathBuf> {
    let stores = std::env::var_os("WBS_IMPORT_STORES").unwrap_or_default();
    let mut folders = recording_folders();
    folders.extend(std::env::split_paths(&stores).filter(|folder| !folder.as_os_str().is_empty()));
    folders
}

/// Gives the time of the last change of the sidecar of `path`, in seconds since 1970. 0: there is none.
fn sidecar_time(path: &Path) -> u64 {
    let sidecar = PathBuf::from(format!("{}.json", path.display()));
    sidecar.metadata().and_then(|metadata| metadata.modified()).map_or(0, seconds)
}

impl Keeper {
    pub fn new(state_file: &Path, profiles: &Path, now: SystemTime) -> Keeper {
        Keeper { queue: Mutex::new(Queue::open(state_file, now)), woken: Condvar::new(), profiles: profiles.into() }
    }

    pub fn queue(&self) -> MutexGuard<'_, Queue> {
        self.queue.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Wakes the thread. Why: somebody asked for a measurement.
    pub fn wake(&self) {
        self.queue().is_woken = true;
        self.woken.notify_one();
    }

    fn is_measured(&self, audio_sha256: &str) -> bool {
        // A damaged profile counts as none: it is made again.
        read_profile(&self.profiles, audio_sha256).ok().flatten().is_some_and(|profile| profile.is_current())
    }

    /// Reads what a file says of itself. None: it is gone again.
    fn recording(&self, file: KnownFile) -> Option<Recording> {
        let KnownFile { path, mut asset, mut audio_sha256 } = file;
        let stamp = Stamp::of(&path).ok()?;
        if asset.is_none() || audio_sha256.is_none() {
            // A file that is no WAVE file has neither. It is not finished, and a measurement on request tells why it fails.
            if let Ok(wave) = Wave::open(&path) {
                asset = asset.or(wave.asset);
                audio_sha256 = audio_sha256.or(wave.audio_sha256);
            }
        }
        let checksum = audio_sha256.clone().or_else(|| self.queue().found(&path, stamp));
        let is_measured = checksum.is_some_and(|checksum| self.is_measured(&checksum));
        let finished_at = path.metadata().and_then(|metadata| metadata.modified()).map_or(0, seconds).max(sidecar_time(&path));
        Some(Recording { path, asset, audio_sha256, stamp, finished_at, is_measured })
    }

    /// Looks for new and changed recordings in `folders`.
    pub fn look(&self, list: &mut ChangedList, folders: Vec<PathBuf>) {
        // A folder of SPROCKETS that was not made yet is no error.
        let listing = list.look(folders.into_iter().filter(|folder| folder.exists()).collect());
        let recordings = listing.files.into_iter().filter_map(|file| self.recording(file)).collect();
        let unread: BTreeMap<PathBuf, String> = listing.unread.into_iter().map(|unread| (unread.path, unread.reason)).collect();
        self.queue().learn(recordings, unread, |path| list.has(path));
    }

    /// Tells the catalogue and the proxies of each recording that the looks found finished, the oldest first. It ends at the first
    /// one that a part could not take now: the next look tries again.
    pub fn tell_finished(&self, tell: &dyn Fn(&Recording) -> Told) {
        loop {
            // The lock is let go before a part is asked: it can take its time.
            let next = self.queue().next_to_tell();
            let Some(recording) = next else { return };
            if tell(&recording) == Told::Later {
                return;
            }
            self.queue().told(&recording);
        }
    }

    /// Measures the first recording of the queue.
    pub fn measure_next(&self, next: &mut dyn FnMut() -> Step) -> After {
        let Some((job, recording)) = self.queue().next() else { return After::Nothing };
        let stamp = Stamp::of(&job.path).ok();
        // A file that the looks did not find since the start is read as it is.
        let on_record = recording.map_or_else(|| Wave::open(&job.path).ok().and_then(|wave| wave.audio_sha256), |recording| recording.audio_sha256);
        let outcome = match &on_record {
            // A copy of a recording that was measured, or one that the command line program measured.
            Some(checksum) if self.is_measured(checksum) => Outcome::Stored(checksum.clone()),
            _ => self.measure(&job.path, stamp, on_record.as_deref(), next),
        };
        let after = if outcome == Outcome::NotStored { After::Trouble } else { After::Next };
        let measured = job.uuid.filter(|_| matches!(outcome, Outcome::Stored(_)));
        self.queue().finish(&job, stamp, on_record, outcome);
        // After the lock of the queue is let go: the catalogue can take its time.
        if let Some(asset) = measured {
            crate::finished::tell_measured(asset);
        }
        after
    }

    fn measure(&self, path: &Path, stamp: Option<Stamp>, on_record: Option<&str>, next: &mut dyn FnMut() -> Step) -> Outcome {
        // A damaged file that stops the measurement must not stop the thread.
        let measured = catch_unwind(AssertUnwindSafe(|| profile_file_in_turns(path, &Options::default(), next)));
        match measured.unwrap_or_else(|_| Err("the measurement failed inside".into())) {
            Ok(None) => Outcome::Stopped,
            Err(reason) => Outcome::Failed(reason),
            Ok(Some(_)) if Stamp::of(path).ok() != stamp => Outcome::Failed("the file changed while it was measured".into()),
            Ok(Some(profile)) => self.store(&profile, on_record),
        }
    }

    /// Stores a profile when it is of the audio that is on record.
    fn store(&self, profile: &Profile, on_record: Option<&str>) -> Outcome {
        if on_record.is_some_and(|checksum| !checksum.eq_ignore_ascii_case(&profile.audio_sha256)) {
            let damage: String = profile.damage.iter().map(|damage| format!("; {damage}")).collect();
            return Outcome::Failed(format!("its audio is not the audio that was finished: another checksum{damage}"));
        }
        match store_profile(&self.profiles, profile) {
            Ok(_) => Outcome::Stored(profile.audio_sha256.clone()),
            Err(reason) => {
                // The recording has no fault. It is measured again later.
                self.queue().trouble(reason);
                Outcome::NotStored
            }
        }
    }

    /// Tells what the measurement does now, and keeps the reason for the route.
    fn step(&self, watch: &mut Watch) -> Step {
        if wbs_common::is_shutting_down() {
            return Step::Stop;
        }
        let reason = watch.reason();
        let mut queue = self.queue();
        let is_waiting = reason.is_some();
        queue.paused = reason;
        match (queue.is_running_wanted(), is_waiting) {
            (false, _) => Step::Stop,
            (true, true) => Step::Wait,
            (true, false) => Step::GoOn,
        }
    }

    /// Works for ever: a look after each `between_looks`, also inside a long measurement and while one waits for the end of a take, and the
    /// queue between the looks.
    pub fn run(&self, between_looks: Duration, mut watch: Watch) {
        lower_this_thread();
        let mut list = ChangedList::default();
        // The Tap is busy enough when it starts.
        self.rest(between_looks);
        self.look(&mut list, folders());
        let mut looked_at = Instant::now();
        let mut look_when_due = || {
            if looked_at.elapsed() >= between_looks {
                self.look(&mut list, folders());
                looked_at = Instant::now();
            }
        };
        while !wbs_common::is_shutting_down() {
            look_when_due();
            // Not while a take is recorded: the proxies begin their work at once.
            if watch.reason().is_none() {
                self.tell_finished(&crate::finished::tell);
            }
            let after = self.measure_next(&mut || {
                look_when_due();
                self.step(&mut watch)
            });
            match after {
                After::Next => {}
                After::Nothing => self.rest(between_looks),
                After::Trouble => self.rest(AFTER_TROUBLE),
            }
        }
    }

    /// Waits until somebody asks, at most `longest`.
    fn rest(&self, longest: Duration) {
        let waited = self.woken.wait_timeout_while(self.queue(), longest, |queue| !queue.is_woken);
        waited.unwrap_or_else(PoisonError::into_inner).0.is_woken = false;
    }
}
