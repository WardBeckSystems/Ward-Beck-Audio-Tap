// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! One move after the other: the copy, the checks, the place in the catalogue, and then the old copy.
//!
//! A move that was interrupted starts again from what is on the disks. Before the catalogue has the copy, that is: a set of files
//! under its own name that has the checksums of the old files is taken as it is, and everything else is copied again.

use crate::belongings::{self, Belonging, Belongings};
use crate::reading::{Summing, Sums};
use crate::shelf::{Original, Shelf};
use crate::whereabouts::{away, fastest_first, Away};
use std::cell::Cell;
use std::fs::{File, TryLockError};
use std::io::Read;
use std::path::PathBuf;
use wbs_asset_catalogue::{Error, MoveState, MovedFile, Question, Result, StorageMove, StorageTier, Store};

/// The size of one read.
const PIECE: usize = 1 << 20;
/// The bytes between two looks whether the move was cancelled.
const LOOK_EVERY: u64 = 64 << 20;
/// The most sets of one asset in one tier. More than one: its sidecars or the metadata of an export changed between two moves.
const MOST_SETS: usize = 50;
/// The most old moves that are looked at for what they left.
const MOST_LEFTOVERS: u32 = 50;

/// Tells whether a file may be taken away. An error is the reason why not, and not to know is one too.
pub type Guard<'mover> = &'mover dyn Fn(&Question) -> std::result::Result<(), String>;

/// How far a move is. The routes show it, and the tests stop a move at each of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Step {
    Begun,
    /// So many bytes more were read or written.
    Bytes(u64),
    FileCopied,
    FileChecked,
    /// The files have their place in the tier.
    Placed,
    /// The catalogue has the place.
    Kept,
    /// The old copy may go, and the catalogue knows it.
    RemovalBegun,
    FileRemoved,
    Ended,
}

/// What became of a move.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Moved {
    pub storage_move: StorageMove,
    /// The old places that are gone.
    pub removed: Vec<PathBuf>,
}

/// Does the moves of one catalogue.
pub struct Mover<'mover> {
    pub store: &'mover Store,
    /// The file that keeps a second program from moving at the same time. It is beside the database.
    pub lock: PathBuf,
    pub guard: Guard<'mover>,
    pub shelf_of: &'mover dyn Fn(&StorageTier) -> Box<dyn Shelf>,
    /// Asked at each piece. True: the move stops, and goes on at the next start.
    pub stop: &'mover dyn Fn() -> bool,
    pub watch: &'mover dyn Fn(Step),
}

/// Why a move did not go on.
#[derive(Debug)]
pub(crate) enum Halt {
    /// The program ends.
    Stopped,
    Error(Error),
}

impl From<Error> for Halt {
    fn from(error: Error) -> Halt {
        Halt::Error(error)
    }
}

fn storage(reason: impl Into<String>) -> Error {
    Error::Storage(reason.into())
}

impl Mover<'_> {
    /// Does the next move. None: there is none, another program is at it, or this one was stopped. An error of the catalogue leaves the
    /// move as it is, to be tried again.
    pub fn run_next(&self) -> Result<Option<Moved>> {
        if self.store.next_storage_move()?.is_none() {
            return Ok(None);
        }
        let Some(_lock) = self.take_lock()? else { return Ok(None) };
        // Asked again: another program can have done it before the lock was free.
        let Some(moving) = self.store.next_storage_move()? else { return Ok(None) };
        self.clear_leftovers()?;
        let mut removed = Vec::new();
        let result = self.run(&moving, &mut removed);
        match result {
            Ok(()) => {}
            Err(Halt::Stopped) => return Ok(None),
            // The database, and not the move: nothing is known to be wrong with it.
            Err(Halt::Error(error @ (Error::Busy | Error::Damaged(_) | Error::Newer(_)))) => return Err(error),
            Err(Halt::Error(error)) => self.fail(&moving, &error)?,
        }
        (self.watch)(Step::Ended);
        Ok(Some(Moved { storage_move: self.store.storage_move(&moving.identifier)?, removed }))
    }

    fn take_lock(&self) -> Result<Option<File>> {
        let failed = |error: std::io::Error| storage(format!("{}: {error}", self.lock.display()));
        let file = File::options().create(true).truncate(false).write(true).open(&self.lock).map_err(failed)?;
        match file.try_lock() {
            Ok(()) => Ok(Some(file)),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(failed(error)),
        }
    }

    /// Takes away unfinished copies of moves that ended without one: a tier can have been away at that time.
    fn clear_leftovers(&self) -> Result<()> {
        let tiers = self.store.storage_tiers()?;
        for ended in self.store.storage_moves(MOST_LEFTOVERS)? {
            if [MoveState::Failed, MoveState::Refused, MoveState::Cancelled].contains(&ended.state) {
                if let Some(shelf) = tiers.iter().find(|tier| tier.identifier == ended.tier).map(self.shelf_of).filter(|shelf| shelf.check_connected().is_ok()) {
                    shelf.discard(&ended.identifier);
                }
            }
        }
        Ok(())
    }

    fn fail(&self, moving: &StorageMove, error: &Error) -> Result<()> {
        let state = if matches!(error, Error::Refused(_) | Error::NotFound(_)) { MoveState::Refused } else { MoveState::Failed };
        match self.store.fail_storage_move(&moving.identifier, state, &error.to_string()) {
            // It was cancelled in the meantime.
            Err(Error::Conflict(_)) => Ok(()),
            result => result,
        }
    }

    fn run(&self, moving: &StorageMove, removed: &mut Vec<PathBuf>) -> std::result::Result<(), Halt> {
        let tier = self.store.storage_tiers()?.into_iter().find(|tier| tier.identifier == moving.tier).ok_or_else(|| storage("the tier is not there any more"))?;
        let shelf = (self.shelf_of)(&tier);
        let copied = if [MoveState::Queued, MoveState::Copying].contains(&moving.state) {
            let result = self.copy(moving, &tier, shelf.as_ref());
            // What is not finished goes, unless the next start goes on with it at once.
            shelf.discard(&moving.identifier);
            result?
        } else {
            // A stop right after the copy can have left its folder.
            shelf.discard(&moving.identifier);
            moving.clone()
        };
        self.old_copy(&copied, shelf.as_ref(), removed)
    }

    // ── the copy ─────────────────────────────────────────────────────────────────────────────────────────────────────

    /// Finds the old copy: the fastest place outside the tier that has the finished recording.
    pub(crate) fn source(&self, asset: &str, tier: &StorageTier) -> Result<Belongings> {
        let (mut places, checksum) = self.store.places(asset)?;
        let tiers = self.store.storage_tiers()?;
        places.retain(|place| !place.starts_with(&tier.folder));
        fastest_first(&mut places, &tiers);
        let away = away(&places, &tiers);
        let mut first_reason = None;
        for place in places.iter().filter(|place| !away.iter().any(|away| away.path == **place)) {
            match belongings::look(place, asset) {
                Ok(found) if checksum.is_some() && found.facts.audio_sha256 != checksum => {
                    first_reason = first_reason.or(Some(Error::Refused(format!("{}: its audio is not that of the catalogue", place.display()))));
                }
                Ok(found) => return Ok(found),
                Err(error) => first_reason = first_reason.or(Some(error)),
            }
        }
        let reason = Away::text(&away).map(|text| storage(format!("{asset}: {text}"))).or(first_reason);
        Err(reason.unwrap_or_else(|| Error::NotFound(format!("{asset}: the catalogue has no other place with a file of it"))))
    }

    fn copy(&self, moving: &StorageMove, tier: &StorageTier, shelf: &dyn Shelf) -> std::result::Result<StorageMove, Halt> {
        shelf.check_connected()?;
        let source = self.source(&moving.asset, tier)?;
        self.store.begin_storage_copy(&moving.identifier, &source.files[0].path)?;
        (self.watch)(Step::Begun);
        // Read only when there is a set to compare with, or by the copy.
        let mut sums: Option<Vec<Sums>> = None;
        let mut number = 1;
        let set = loop {
            let set = if number == 1 { moving.asset.clone() } else { format!("{}-{number}", moving.asset) };
            if number > MOST_SETS {
                return Err(storage(format!("the tier {} has {MOST_SETS} sets of this asset already", tier.name)).into());
            }
            if let Some(names) = shelf.names(&set)? {
                let known = match sums.take() {
                    Some(known) => known,
                    None => self.read_source(moving, &source)?,
                };
                let is_same = self.is_same(moving, shelf, &set, names, &source, &known)?;
                sums = Some(known);
                if is_same {
                    break set;
                }
                number += 1;
                continue;
            }
            let copied = self.copy_files(moving, shelf, &source)?;
            sums = Some(copied);
            if shelf.finish(&moving.identifier, &set)? {
                break set;
            }
        };
        (self.watch)(Step::Placed);
        // The disk can be gone since then.
        shelf.check_connected()?;
        if shelf.names(&set)?.is_none() {
            return Err(storage(format!("the copy is not in the tier {} any more", tier.name)).into());
        }
        let moved = |(file, sums): (&Belonging, Sums)| MovedFile { name: file.name.clone(), bytes: sums.bytes, sha256: sums.sha256, stamp: file.stamp.clone(), goes: file.goes };
        let files: Vec<MovedFile> = source.files.iter().zip(sums.unwrap_or_default()).map(moved).collect();
        let kept = self.store.keep_storage_copy(&moving.identifier, &shelf.path_of(&set, &files[0].name), &files)?;
        (self.watch)(Step::Kept);
        Ok(kept)
    }

    /// Reads with `work` through a checksum. A stop and a cancelled move end it.
    pub(crate) fn summed<Good>(&self, moving: &StorageMove, content: impl Read, audio: Option<(u64, u64)>, work: impl FnOnce(&mut dyn Read) -> Result<Good>) -> std::result::Result<Sums, Halt> {
        let halted: Cell<Option<Halt>> = Cell::new(None);
        let since = Cell::new(0u64);
        let go_on = |count: u64| {
            (self.watch)(Step::Bytes(count));
            since.set(since.get() + count);
            let halt = if (self.stop)() {
                Some(Halt::Stopped)
            } else if since.get() >= LOOK_EVERY {
                since.set(0);
                match self.store.storage_move(&moving.identifier) {
                    Ok(now) if now.state == MoveState::Cancelled => Some(Halt::Error(Error::Conflict("the move was cancelled".into()))),
                    _ => None,
                }
            } else {
                None
            };
            let Some(halt) = halt else { return Ok(()) };
            halted.set(Some(halt));
            Err(std::io::Error::other("the move ends here"))
        };
        let mut summing = Summing::new(content, audio, &go_on);
        let result = work(&mut summing);
        if let Some(halt) = halted.take() {
            return Err(halt);
        }
        result?;
        Ok(summing.sums())
    }

    /// Reads all of it and gives its checksums.
    pub(crate) fn read_all(&self, moving: &StorageMove, name: &str, content: impl Read, audio: Option<(u64, u64)>) -> std::result::Result<Sums, Halt> {
        self.summed(moving, content, audio, |reader| {
            let mut piece = vec![0; PIECE];
            while reader.read(&mut piece).map_err(|error| storage(format!("{name} cannot be read: {error}")))? > 0 {}
            Ok(())
        })
    }

    fn check_source(source: &Belongings, place: usize, sums: &Sums) -> Result<()> {
        let file = &source.files[place];
        if sums.bytes != file.bytes || !file.is_unchanged() {
            return Err(storage(format!("{}: it changed while it was read", file.path.display())));
        }
        if place == 0 && source.facts.audio.is_some() && sums.audio != source.facts.audio_sha256 {
            return Err(Error::Refused(format!("{}: its audio does not have its checksum: it is damaged, and is not copied", file.path.display())));
        }
        Ok(())
    }

    fn read_source(&self, moving: &StorageMove, source: &Belongings) -> std::result::Result<Vec<Sums>, Halt> {
        let mut all = Vec::new();
        for (place, file) in source.files.iter().enumerate() {
            let content = File::open(&file.path).map_err(|error| belongings::unreadable(&file.path, error))?;
            let sums = self.read_all(moving, &file.name, content, source.facts.audio.filter(|_| place == 0))?;
            Mover::check_source(source, place, &sums)?;
            all.push(sums);
        }
        Ok(all)
    }

    /// Tells whether a set in the tier has exactly the files of the old copy.
    fn is_same(&self, moving: &StorageMove, shelf: &dyn Shelf, set: &str, mut names: Vec<String>, source: &Belongings, known: &[Sums]) -> std::result::Result<bool, Halt> {
        let mut expected: Vec<&String> = source.files.iter().map(|file| &file.name).collect();
        expected.sort();
        names.sort();
        if expected != names.iter().collect::<Vec<_>>() {
            return Ok(false);
        }
        for (place, (file, known)) in source.files.iter().zip(known).enumerate() {
            let found = self.read_all(moving, &file.name, shelf.read(set, &file.name)?, source.facts.audio.filter(|_| place == 0))?;
            if found != *known {
                return Ok(false);
            }
        }
        Ok(true)
    }

    /// Copies every file into the place of the move, and reads each one back from the disk.
    fn copy_files(&self, moving: &StorageMove, shelf: &dyn Shelf, source: &Belongings) -> std::result::Result<Vec<Sums>, Halt> {
        shelf.check_room(source.bytes())?;
        shelf.begin(&moving.identifier)?;
        let mut all = Vec::new();
        for (place, file) in source.files.iter().enumerate() {
            let audio = source.facts.audio.filter(|_| place == 0);
            let content = File::open(&file.path).map_err(|error| belongings::unreadable(&file.path, error))?;
            let original = Original { is_read_only: file.is_read_only, changed: file.changed };
            let sums = self.summed(moving, content, audio, |reader| shelf.put(&moving.identifier, &file.name, reader, original))?;
            Mover::check_source(source, place, &sums)?;
            (self.watch)(Step::FileCopied);
            let found = self.read_all(moving, &file.name, shelf.read_back(&moving.identifier, &file.name)?, audio)?;
            if found != sums {
                return Err(storage(format!("{}: the copy that was read back from the disk is not the same", file.name)).into());
            }
            (self.watch)(Step::FileChecked);
            all.push(sums);
        }
        Ok(all)
    }
}
