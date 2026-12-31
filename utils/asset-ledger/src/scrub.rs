// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The scrubber: it reads the audio of each known file again and compares its checksum with the ones on record.
//!
//! - It only reads recordings. It never repairs one: the report names the good copies, and a person decides.
//! - A pass looks at every file. It reads the audio of those that were not read for `Settings::interval`, the longest ago
//!   first. Each result goes into the ledger, then into the file `scrub.json` of the scrubber.
//! - A pass that is stopped goes on where it was: the files that it read are not read again. The file that it was in the middle
//!   of is read from its start.
//! - A file that is not closed yet has no checksum. Its audio is not read, so a recording that runs is left in peace.
//! - When the ledger cannot be written the pass stops with an error that names the result, and the file is due again.

use crate::entry::{place_of, ActorKind, Entry, Event, Ledger, Outcome};
use crate::error::{Error, Result};
use crate::list::{FileList, KnownFile, Listing, Unread};
use crate::state::{report_of, FileState, Report, Run, State};
use crate::wave::Wave;
use std::collections::BTreeSet;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use uuid::Uuid;

/// The name of the scrubber in the ledger.
const PROGRAM: &str = "asset-scrubber";
/// How often what was done is kept, while all is well. Why: with many short files the file is large and changes often. A crash
/// loses at most this much work, and never a result: the ledger has it.
const KEEP_EVERY: Duration = Duration::from_secs(10);
/// The longest sleep between two looks at `stop`.
const LONGEST_SLEEP: Duration = Duration::from_millis(100);

/// How much the scrubber works.
#[derive(Debug, Clone, PartialEq)]
pub struct Settings {
    /// How long the audio of a file is not read again.
    pub interval: Duration,
    /// The most bytes of audio read in one second. 0: no limit.
    pub bytes_per_second: u64,
}

/// The scrubber of one list of files.
pub struct Scrubber<'ledger> {
    pub ledger: &'ledger Ledger,
    /// Where it keeps what it knows. Not in a folder of recordings.
    pub state_file: PathBuf,
    pub settings: Settings,
}

/// What a look at one file found.
struct Finding {
    outcome: Outcome,
    message: Option<String>,
    asset: Option<Uuid>,
    /// The checksum on record, and the one that was found.
    audio_sha256: Option<String>,
    found_sha256: Option<String>,
    /// The asset that is there in place of this one.
    related: Option<Uuid>,
    /// The bytes of audio that were read to the end. None: the audio was not read.
    read: Option<u64>,
}

/// A pass that runs.
struct Pass<'pass, 'ledger> {
    scrubber: &'pass Scrubber<'ledger>,
    state: State,
    run: Run,
    stop: &'pass dyn Fn() -> bool,
    kept: Instant,
}

impl Scrubber<'_> {
    /// Does a pass, or goes on with the one that was stopped. `all`: a new pass reads every file, not only those whose interval is
    /// over. `stop` is asked many times in a second. Gives the report; its run has no `finished` when it was stopped.
    pub fn run(&self, list: &dyn FileList, all: bool, stop: &dyn Fn() -> bool) -> Result<Report> {
        let _lock = self.only_one()?;
        let mut state = State::read(&self.state_file)?;
        let run = next_run(state.run.take(), all);
        let mut pass = Pass { scrubber: self, state, run, stop, kept: Instant::now() };
        let worked = pass.work(list.list());
        // Also after a failure: what was done is done.
        let kept = pass.keep();
        worked.and(kept)?;
        Ok(report_of(&pass.state))
    }

    /// Takes the lock of the scrubber. Why: during an upgrade the old Tap and the new one run together for a moment.
    fn only_one(&self) -> Result<File> {
        let path = self.state_file.with_extension("lock");
        path.parent().map_or(Ok(()), std::fs::create_dir_all).map_err(|error| Error::storage(&path, &error))?;
        let file = OpenOptions::new().create(true).truncate(false).write(true).open(&path).map_err(|error| Error::storage(&path, &error))?;
        match file.try_lock() {
            Ok(()) => Ok(file),
            Err(TryLockError::WouldBlock) => Err(Error::Busy("another program scrubs".into())),
            Err(TryLockError::Error(error)) => Err(Error::storage(&path, &error)),
        }
    }
}

/// Gives the run that was stopped, or a new one.
fn next_run(last: Option<Run>, all: bool) -> Run {
    match last {
        Some(mut run) if run.finished.is_none() => {
            run.resumed += 1;
            run.all |= all;
            run
        }
        last => Run { number: last.map_or(1, |run| run.number + 1), all, started: wbs_log::timestamp(), ..Run::default() },
    }
}

fn unix_seconds() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default().as_secs()
}

impl Pass<'_, '_> {
    fn keep(&mut self) -> Result<()> {
        self.kept = Instant::now();
        self.state.run = Some(self.run.clone());
        self.state.write(&self.scrubber.state_file)
    }

    fn work(&mut self, mut listing: Listing) -> Result<()> {
        // What was gone in an earlier pass was told then.
        let number = self.run.number;
        self.state.files.retain(|_, file| !file.gone || file.run == number);
        self.run.unread = self.unread_that_matters(std::mem::take(&mut listing.unread));
        self.keep()?;
        self.no_longer_listed(&listing)?;
        if (self.stop)() {
            return Ok(());
        }
        let mut files = listing.files;
        // The longest ago first; never read is 0. The order of the paths decides between equal ones.
        files.sort_by_cached_key(|known| (self.audio_read_at(known), known.path.clone()));
        for known in &files {
            if (self.stop)() {
                return Ok(());
            }
            if self.state.files.get(&known.path).is_some_and(|file| file.run == self.run.number) {
                continue;
            }
            let Some(finding) = self.look(known) else { return Ok(()) };
            self.take(&known.path, finding, false)?;
        }
        self.run.finished = Some(wbs_log::timestamp());
        Ok(())
    }

    fn audio_read_at(&self, known: &KnownFile) -> u64 {
        self.state.files.get(&known.path).map_or(0, |file| file.audio_read_at)
    }

    /// Leaves out the folders that do not exist and never had a file: a bin that nobody recorded to yet.
    fn unread_that_matters(&self, unread: Vec<Unread>) -> Vec<Unread> {
        let had_files = |folder: &Path| self.state.files.keys().any(|path| path.starts_with(folder));
        unread.into_iter().filter(|unread| had_files(&unread.path) || !matches!(unread.path.try_exists(), Ok(false))).collect()
    }

    /// Tells the files that the list had and does not have now: moved, deleted on purpose, or missing.
    ///
    /// A file outside the folders of the list is not missing: somebody chose other folders. It is only told when it moved.
    fn no_longer_listed(&mut self, listing: &Listing) -> Result<()> {
        let files = &listing.files;
        let is_elsewhere = |path: &Path| !listing.folders.iter().any(|folder| path.starts_with(folder));
        let listed: BTreeSet<&Path> = files.iter().map(|known| known.path.as_path()).collect();
        // A disk that is not there takes all its files with it. That is told once, as unread, and not for each file.
        let out_of_reach = |path: &Path| self.run.unread.iter().any(|unread| path.starts_with(&unread.path));
        let gone: Vec<(PathBuf, FileState)> = self.state.files.iter().filter(|(path, file)| !file.gone && !listed.contains(path.as_path()) && !out_of_reach(path)).map(|(path, file)| (path.clone(), file.clone())).collect();
        let mut new_places: Vec<&KnownFile> = files.iter().filter(|known| known.asset.is_some() && !self.state.files.contains_key(&known.path)).collect();
        for (path, file) in gone {
            if (self.stop)() {
                return Ok(());
            }
            let elsewhere = is_elsewhere(&path);
            if elsewhere && !matches!(path.try_exists(), Ok(false)) {
                continue;
            }
            let new_place = new_places.iter().position(|known| known.asset == file.asset).map(|position| new_places.remove(position));
            match (file.asset, new_place) {
                (Some(asset), Some(known)) => self.moved(asset, &path, &known.path, file)?,
                (_, None) if elsewhere => {}
                (Some(asset), None) if self.scrubber.ledger.is_deleted(asset)? => {
                    self.run.deleted += 1;
                    self.state.files.remove(&path);
                }
                (Some(asset), None) if self.scrubber.ledger.is_taken_away(asset, &path)? => {
                    self.state.files.remove(&path);
                }
                (Some(_), None) => {
                    let finding = Finding { message: Some("the file and its record are not there any more".into()), ..Finding::of(Outcome::Missing, file.asset, file.audio_sha256) };
                    self.take(&path, finding, true)?;
                }
                (None, _) => {
                    self.state.files.remove(&path);
                }
            }
        }
        Ok(())
    }

    /// Records a move. The checksum on record goes with the file, and its audio is due: it may have been copied to another disk.
    fn moved(&mut self, asset: Uuid, from: &Path, to: &Path, mut file: FileState) -> Result<()> {
        let mut entry = Entry::new(Event::Moved, asset, ActorKind::Program, PROGRAM);
        entry.place = Some(place_of(to));
        entry.code = Some("found-by-scrub".into());
        self.scrubber.ledger.record(&entry)?;
        (file.audio_read_at, file.run) = (0, 0);
        self.state.files.remove(from);
        self.state.files.insert(to.into(), file);
        Ok(())
    }

    /// Looks at one file. None: it was stopped.
    fn look(&mut self, known: &KnownFile) -> Option<Finding> {
        let remembered = self.state.files.get(&known.path).cloned();
        let mut wave = match Wave::open(&known.path) {
            Ok(wave) => wave,
            Err(error) => {
                let outcome = if error.kind() == ErrorKind::NotFound { Outcome::Missing } else { Outcome::Unreadable };
                let message = Some(error.to_string());
                return Some(Finding { message, ..Finding::of(outcome, known.asset.or(remembered.as_ref().and_then(|file| file.asset)), known.audio_sha256.clone()) });
            }
        };
        let asset = known.asset.or(wave.asset);
        if wave.asset.is_some() && wave.asset != asset {
            let message = Some("the file at this place says that it is another recording".into());
            return Some(Finding { message, related: wave.asset, ..Finding::of(Outcome::Replaced, asset, known.audio_sha256.clone()) });
        }
        let own = remembered.as_ref().filter(|file| file.asset == asset && asset.is_some());
        // The first is the one on record. What the scrubber saw before comes first: nobody writes it but the scrubber.
        let records: Vec<String> = [own.and_then(|file| file.audio_sha256.clone()), known.audio_sha256.clone(), wave.audio_sha256.clone()].into_iter().flatten().collect();
        let outcome = if asset.is_none() { Outcome::WithoutIdentity } else { Outcome::NotSealed };
        let nothing_to_read = Finding::of(outcome, asset, None);
        let Some(on_record) = records.first().filter(|_| asset.is_some()) else { return Some(nothing_to_read) };
        if let Some(file) = own.filter(|file| !self.is_due(file)) {
            // Not a new result: the last one stands.
            return Some(Finding { message: file.message.clone(), ..Finding::of(file.outcome, asset, file.audio_sha256.clone()) });
        }
        let finding = Finding::of(Outcome::Unchanged, asset, Some(on_record.clone()));
        let (mut pace, stop) = (Pace::new(self.scrubber.settings.bytes_per_second), self.stop);
        let read = wave.checksum(|bytes| pace.wait(bytes, stop)).transpose()?;
        self.run.bytes += pace.bytes;
        Some(match read {
            Ok(found) => compared(finding, &records, found, pace.bytes),
            Err(error) => Finding { outcome: Outcome::Unreadable, message: Some(error.to_string()), read: Some(pace.bytes), ..finding },
        })
    }

    /// Tells whether the audio of a file must be read in this pass.
    fn is_due(&self, file: &FileState) -> bool {
        let now = unix_seconds();
        // A time in the future comes from a clock that was wrong.
        self.run.all || file.audio_read_at == 0 || file.audio_read_at > now || now - file.audio_read_at >= self.scrubber.settings.interval.as_secs()
    }

    /// Records a finding in the ledger, then in the state.
    fn take(&mut self, path: &Path, finding: Finding, gone: bool) -> Result<()> {
        let before = self.state.files.get(path);
        // A finding for which nothing was read is written once, not in each pass.
        let is_news = finding.read.is_some() || before.is_none_or(|before| before.outcome != finding.outcome || before.asset != finding.asset || before.entry.is_none());
        let entry = match finding.asset {
            Some(asset) if is_news => Some(self.record(path, asset, &finding)?),
            Some(_) => before.and_then(|before| before.entry),
            None => None,
        };
        let audio_read_at = match finding.read {
            Some(_) => unix_seconds(),
            None if is_news => 0,
            None => before.map_or(0, |before| before.audio_read_at),
        };
        let file = FileState {
            asset: finding.asset,
            audio_sha256: finding.audio_sha256.or_else(|| before.filter(|before| before.asset == finding.asset).and_then(|before| before.audio_sha256.clone())),
            outcome: finding.outcome,
            message: finding.message,
            looked_at: wbs_log::timestamp(),
            audio_read_at,
            run: self.run.number,
            entry,
            gone,
        };
        self.state.files.insert(path.into(), file);
        self.run.looked_at += 1;
        if (is_news && finding.outcome.is_problem()) || self.kept.elapsed() >= KEEP_EVERY {
            self.keep()?;
        }
        Ok(())
    }

    fn record(&self, path: &Path, asset: Uuid, finding: &Finding) -> Result<u64> {
        let mut entry = Entry::new(Event::Checked, asset, ActorKind::Program, PROGRAM);
        entry.outcome = Some(finding.outcome);
        entry.audio_sha256 = finding.audio_sha256.clone();
        entry.found_sha256 = finding.found_sha256.clone();
        entry.related = finding.related;
        entry.place = Some(place_of(path));
        let failed = |error: Error| Error::Storage(format!("{error}. The scrub stops, and this result is not in the ledger: {} is {:?}", path.display(), finding.outcome));
        self.scrubber.ledger.record(&entry).map(|head| head.sequence).map_err(failed)
    }
}

impl Finding {
    /// Gives a finding for which no audio was read.
    fn of(outcome: Outcome, asset: Option<Uuid>, audio_sha256: Option<String>) -> Finding {
        Finding { outcome, message: None, asset, audio_sha256, found_sha256: None, related: None, read: None }
    }
}

/// Compares the checksum of the audio with every one on record.
fn compared(finding: Finding, records: &[String], found: String, bytes: u64) -> Finding {
    let agree = records.iter().filter(|record| **record == found).count();
    let finding = Finding { read: Some(bytes), ..finding };
    if agree == records.len() {
        return finding;
    }
    let (outcome, message) = match agree {
        0 => (Outcome::Changed, "the audio does not have the checksum on record"),
        _ => (Outcome::RecordsDiffer, "the audio agrees with one checksum on record and not with another: the file, its sidecar or the memory of the scrubber was changed"),
    };
    Finding { outcome, message: Some(message.into()), found_sha256: Some(found), ..finding }
}

/// Holds the reading back to a number of bytes for each second.
struct Pace {
    started: Instant,
    bytes: u64,
    bytes_per_second: u64,
}

impl Pace {
    fn new(bytes_per_second: u64) -> Pace {
        Pace { started: Instant::now(), bytes: 0, bytes_per_second }
    }

    /// Counts `bytes`, waits until their time is over, and gives false when `stop` says so.
    fn wait(&mut self, bytes: u64, stop: &dyn Fn() -> bool) -> bool {
        self.bytes += bytes;
        let due = if self.bytes_per_second == 0 { Duration::ZERO } else { Duration::from_secs_f64(self.bytes as f64 / self.bytes_per_second as f64) };
        loop {
            if stop() {
                return false;
            }
            match due.checked_sub(self.started.elapsed()) {
                Some(left) if !left.is_zero() => std::thread::sleep(left.min(LONGEST_SLEEP)),
                _ => return true,
            }
        }
    }
}
