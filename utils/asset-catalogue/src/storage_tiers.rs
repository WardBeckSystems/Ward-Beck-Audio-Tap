// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The storage tiers in the database (WardBeckSystems/WBSps.ca-Site-building-tools#148): the tiers, the rule for each state, and
//! the moves with how far each one is. The files are moved by the crate wbs-storage-tiers.
//!
//! The state of a move is written before the step that it is about, so that a program that starts after a crash knows what can have
//! happened on the disks.

use crate::error::{refused, Error, Result};
use crate::holds::{reason_against, Question};
use crate::shared::check_text;
use crate::store::{role_of, uuid_of, Store, NOW};
use crate::types::lifecycle::State;
use crate::wave::WaveFile;
use crate::write_back::queue_asset;
use rusqlite::{OptionalExtension, Row, Transaction};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use uuid::Uuid;

pub(crate) const MIGRATIONS: &[&str] = &[include_str!("../migrations/storage_tiers/1.sql")];
/// The states of a move that waits or runs, as SQL (Structured Query Language) has them.
const ACTIVE: &str = "('queued', 'copying', 'copied', 'removing')";
const TIER_COLUMNS: &str = "identifier, name, speed, folder, always_there, most_full_percent";
const MOVE_COLUMNS: &str = "identifier, asset_uuid, tier_identifier, purpose, state, from_path, to_path, files, message, old_copy, asked_at, changed_at";

/// Makes a list of words that are the same in the database and on the routes.
macro_rules! words {
    ($(#[$about:meta])* $name:ident { $($(#[$about_one:meta])* $variant:ident = $word:literal,)* }) => {
        $(#[$about])*
        #[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name { $($(#[$about_one])* $variant,)* }

        impl $name {
            pub fn name(self) -> &'static str {
                match self { $($name::$variant => $word,)* }
            }

            fn of(word: &str) -> rusqlite::Result<$name> {
                match word { $($word => Ok($name::$variant),)* _ => Err(rusqlite::Error::InvalidQuery) }
            }
        }
    };
}

words! {
    /// How soon a file of the tier can be used. The order is that in which a file is looked for.
    Speed {
        Hot = "hot",
        Warm = "warm",
        Cold = "cold",
    }
}

words! {
    /// Why a move was asked for.
    Purpose {
        Request = "request",
        /// The rule for the state of the asset.
        Lifecycle = "lifecycle",
        /// Back to a hot tier. The copy in the slow tier always stays.
        Recall = "recall",
    }
}

words! {
    MoveState {
        Queued = "queued",
        Copying = "copying",
        /// The checked copy is in the catalogue. The old one is still there.
        Copied = "copied",
        /// The old copy is being taken away: some of its files can be gone.
        Removing = "removing",
        Done = "done",
        Failed = "failed",
        Refused = "refused",
        Cancelled = "cancelled",
    }
}

/// A place for recordings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StorageTier {
    /// The UUID (Universally Unique Identifier) in the mark in its folder.
    pub identifier: String,
    pub name: String,
    pub speed: Speed,
    pub folder: PathBuf,
    pub always_there: bool,
    /// How full a move may make the disk. None: no limit.
    pub most_full_percent: Option<u8>,
}

/// A file that was copied and checked.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MovedFile {
    pub name: String,
    pub bytes: u64,
    pub sha256: String,
    /// What tells this state of the old file from a later one.
    pub stamp: String,
    /// False: it belongs to another recording too, and stays when the old copy goes.
    pub goes: bool,
}

/// One move of one asset. The recording is the first of `files`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StorageMove {
    pub identifier: String,
    pub asset: String,
    pub tier: String,
    pub purpose: Purpose,
    pub state: MoveState,
    pub from: Option<String>,
    pub to: Option<String>,
    pub files: Vec<MovedFile>,
    pub message: Option<String>,
    pub old_copy: Option<String>,
    pub asked_at: String,
    pub changed_at: String,
}

/// What a file says of itself that a move has to know.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordingFacts {
    pub uuid: Option<String>,
    /// The asset that it was made from.
    pub source: Option<String>,
    /// The checksum of its audio. None: it is not finished.
    pub audio_sha256: Option<String>,
    /// Where the audio starts and how many bytes it has. None: a FLAC (Free Lossless Audio Codec) file, whose checksum is that of the
    /// decoded audio.
    pub audio: Option<(u64, u64)>,
}

impl RecordingFacts {
    /// Reads the headers of a WAVE file (also RF64 and BW64) or a FLAC file.
    pub fn read(path: &Path) -> Result<RecordingFacts> {
        let file = WaveFile::read(path)?;
        let audio = file.audio_place();
        if audio.is_none() && !file.is_flac() {
            return refused(format!("{}: there is no audio in the file", path.display()));
        }
        Ok(RecordingFacts { uuid: file.uuid, source: file.source, audio_sha256: file.audio_sha256, audio })
    }
}

fn tier_in(row: &Row) -> rusqlite::Result<StorageTier> {
    Ok(StorageTier {
        identifier: row.get(0)?,
        name: row.get(1)?,
        speed: Speed::of(&row.get::<_, String>(2)?)?,
        folder: PathBuf::from(row.get::<_, String>(3)?),
        always_there: row.get(4)?,
        most_full_percent: row.get(5)?,
    })
}

fn move_in(row: &Row) -> rusqlite::Result<StorageMove> {
    Ok(StorageMove {
        identifier: row.get(0)?,
        asset: row.get(1)?,
        tier: row.get(2)?,
        purpose: Purpose::of(&row.get::<_, String>(3)?)?,
        state: MoveState::of(&row.get::<_, String>(4)?)?,
        from: row.get(5)?,
        to: row.get(6)?,
        files: serde_json::from_str(&row.get::<_, String>(7)?).map_err(|_| rusqlite::Error::InvalidQuery)?,
        message: row.get(8)?,
        old_copy: row.get(9)?,
        asked_at: row.get(10)?,
        changed_at: row.get(11)?,
    })
}

fn tiers(transaction: &Transaction) -> Result<Vec<StorageTier>> {
    let mut statement = transaction.prepare(&format!("SELECT {TIER_COLUMNS} FROM storage_tier ORDER BY CASE speed WHEN 'hot' THEN 0 WHEN 'warm' THEN 1 ELSE 2 END, name"))?;
    let tiers = statement.query_map([], tier_in)?;
    Ok(tiers.collect::<rusqlite::Result<_>>()?)
}

fn tier_named(transaction: &Transaction, name: &str) -> Result<StorageTier> {
    tiers(transaction)?.into_iter().find(|tier| tier.name == name).ok_or_else(|| Error::NotFound(format!("{name}: no such storage tier")))
}

fn text_of(path: &Path) -> Result<&str> {
    path.to_str().ok_or_else(|| Error::Refused(format!("{}: the name is not Unicode text", path.display())))
}

/// Gives how many files the catalogue has under the folder.
fn files_under(transaction: &Transaction, folder: &Path) -> Result<i64> {
    let start = format!("{}{MAIN_SEPARATOR}", text_of(folder)?.trim_end_matches(MAIN_SEPARATOR));
    Ok(transaction.query_row("SELECT count(*) FROM asset_file WHERE substr(path, 1, length(?1)) = ?1", [start], |row| row.get(0))?)
}

fn move_with(transaction: &Transaction, identifier: &str) -> Result<StorageMove> {
    let found = transaction.query_row(&format!("SELECT {MOVE_COLUMNS} FROM storage_move WHERE identifier = ?1"), [identifier], move_in).optional()?;
    found.ok_or_else(|| Error::NotFound(format!("{identifier}: no such move")))
}

/// Fails when the asset has another move that waits or runs.
fn check_alone(transaction: &Transaction, asset: &str) -> Result<()> {
    let active: i64 = transaction.query_row(&format!("SELECT count(*) FROM storage_move WHERE asset_uuid = ?1 AND state IN {ACTIVE}"), [asset], |row| row.get(0))?;
    if active == 0 { Ok(()) } else { Err(Error::Conflict(format!("{asset}: a move of this asset waits or runs already"))) }
}

/// Puts the move from one of the states `before` into another one. Somebody who was faster is a conflict.
fn step(transaction: &Transaction, identifier: &str, before: &[MoveState], after: MoveState) -> Result<StorageMove> {
    let now = move_with(transaction, identifier)?;
    if !before.contains(&now.state) {
        return Err(Error::Conflict(format!("the move is {}", now.state.name())));
    }
    transaction.execute(&format!("UPDATE storage_move SET state = ?2, message = NULL, changed_at = {NOW} WHERE identifier = ?1"), (identifier, after.name()))?;
    Ok(now)
}

/// Keeps the place of a checked copy.
fn keep_place(transaction: &Transaction, asset: &str, path: &str) -> Result<()> {
    transaction.execute("DELETE FROM asset_file WHERE path = ?1 AND asset_uuid <> ?2", (path, asset))?;
    transaction.execute(&format!("INSERT INTO asset_file (path, asset_uuid, seen_at) VALUES (?1, ?2, {NOW}) ON CONFLICT (path) DO UPDATE SET seen_at = excluded.seen_at"), (path, asset))?;
    Ok(())
}

impl Store {
    /// Gives the tiers, the fastest first.
    pub fn storage_tiers(&self) -> Result<Vec<StorageTier>> {
        self.read(tiers)
    }

    /// Makes a tier, or changes the one with this identifier. The folder of a tier with files in it stays.
    pub fn set_storage_tier(&self, tier: &StorageTier) -> Result<()> {
        check_text("name", &tier.name).map_err(Error::Refused)?;
        let folder = text_of(&tier.folder)?;
        if !tier.folder.is_absolute() {
            return refused("folder is a whole path");
        }
        if tier.most_full_percent.is_some_and(|percent| !(1..=100).contains(&percent)) {
            return refused("most_full_percent is 1 to 100, or null for no limit");
        }
        let identifier = uuid_of(&tier.identifier)?;
        self.write(|transaction| {
            for other in tiers(transaction)? {
                if other.identifier == identifier {
                    if other.folder != tier.folder && files_under(transaction, &other.folder)? > 0 {
                        return refused(format!("the tier {} has files in {}: its folder stays", other.name, other.folder.display()));
                    }
                } else if other.name == tier.name {
                    return refused(format!("{}: another tier has this name", tier.name));
                } else if other.folder.starts_with(&tier.folder) || tier.folder.starts_with(&other.folder) {
                    return refused(format!("{folder} and the folder of the tier {} are one inside the other", other.name));
                }
            }
            let sql = "INSERT INTO storage_tier (identifier, name, speed, folder, always_there, most_full_percent) VALUES (?1, ?2, ?3, ?4, ?5, ?6)
                ON CONFLICT (identifier) DO UPDATE SET name = excluded.name, speed = excluded.speed, folder = excluded.folder, always_there = excluded.always_there, most_full_percent = excluded.most_full_percent";
            transaction.execute(sql, (&identifier, &tier.name, tier.speed.name(), folder, tier.always_there, tier.most_full_percent))?;
            Ok(())
        })
    }

    /// Forgets a tier and its rules. Its files stay on the disk and in the catalogue. Gives how many the catalogue has there.
    pub fn remove_storage_tier(&self, name: &str) -> Result<i64> {
        self.write(|transaction| {
            let tier = tier_named(transaction, name)?;
            let active: i64 = transaction.query_row(&format!("SELECT count(*) FROM storage_move WHERE tier_identifier = ?1 AND state IN {ACTIVE}"), [&tier.identifier], |row| row.get(0))?;
            if active > 0 {
                return Err(Error::Conflict(format!("{active} moves to the tier {name} wait or run")));
            }
            transaction.execute("DELETE FROM storage_tier WHERE identifier = ?1", [&tier.identifier])?;
            files_under(transaction, &tier.folder)
        })
    }

    /// Gives how many files the catalogue has in the tier.
    pub fn files_in_tier(&self, tier: &StorageTier) -> Result<i64> {
        self.read(|transaction| files_under(transaction, &tier.folder))
    }

    /// Gives the tier for each state that has one.
    pub fn storage_tier_rules(&self) -> Result<Vec<(State, StorageTier)>> {
        self.read(|transaction| {
            let mut statement = transaction.prepare("SELECT state, tier_identifier FROM storage_tier_rule ORDER BY state")?;
            let rows: Vec<(String, String)> = statement.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?.collect::<rusqlite::Result<_>>()?;
            let tiers = tiers(transaction)?;
            let known = |(state, tier): (String, String)| Some((State::of(&state)?, tiers.iter().find(|known| known.identifier == tier)?.clone()));
            Ok(rows.into_iter().filter_map(known).collect())
        })
    }

    /// Says to which tier the assets in a state go. None: they stay where they are. Nothing moves by this.
    pub fn set_storage_tier_rule(&self, state: State, tier: Option<&str>) -> Result<()> {
        self.write(|transaction| {
            transaction.execute("DELETE FROM storage_tier_rule WHERE state = ?1", [state.name()])?;
            if let Some(name) = tier {
                transaction.execute("INSERT INTO storage_tier_rule VALUES (?1, ?2)", (state.name(), tier_named(transaction, name)?.identifier))?;
            }
            Ok(())
        })
    }

    /// Tells whether the old copy goes after a move. It stays until a person says otherwise.
    pub fn takes_old_away(&self) -> Result<bool> {
        self.read(|transaction| Ok(transaction.query_row("SELECT takes_old_away FROM storage_tier_setting", [], |row| row.get(0)).optional()?.unwrap_or(false)))
    }

    pub fn set_takes_old_away(&self, takes: bool) -> Result<()> {
        self.write(|transaction| {
            transaction.execute("INSERT INTO storage_tier_setting VALUES (1, ?1) ON CONFLICT (only_one) DO UPDATE SET takes_old_away = excluded.takes_old_away", [takes])?;
            Ok(())
        })
    }

    /// Gives the places of the asset, and the checksum of its audio when the catalogue has it.
    pub fn places(&self, uuid: &str) -> Result<(Vec<PathBuf>, Option<String>)> {
        let uuid = uuid_of(uuid)?;
        self.read(|transaction| {
            role_of(transaction, &uuid)?;
            let mut statement = transaction.prepare("SELECT path FROM asset_file WHERE asset_uuid = ?1 ORDER BY path")?;
            let places = statement.query_map([&uuid], |row| Ok(PathBuf::from(row.get::<_, String>(0)?)))?.collect::<rusqlite::Result<_>>()?;
            Ok((places, transaction.query_row("SELECT audio_sha256 FROM asset WHERE uuid = ?1", [&uuid], |row| row.get(0))?))
        })
    }

    /// Gives the assets that are in the state now, each with the time since when, the longest first.
    pub fn assets_in_state(&self, state: State) -> Result<Vec<(String, String)>> {
        self.read(|transaction| {
            let sql = "SELECT asset_uuid, changed_at FROM lifecycle_change JOIN entry USING (entry_id) WHERE state = ?1
                AND number = (SELECT max(number) FROM lifecycle_change AS later JOIN entry AS its ON its.entry_id = later.entry_id WHERE its.asset_uuid = entry.asset_uuid)
                ORDER BY changed_at, asset_uuid";
            let mut statement = transaction.prepare(sql)?;
            let assets = statement.query_map([state.name()], |row| Ok((row.get(0)?, row.get(1)?)))?;
            Ok(assets.collect::<rusqlite::Result<_>>()?)
        })
    }

    // ── the moves ────────────────────────────────────────────────────────────────────────────────────────────────────

    /// Puts a move into the queue.
    pub fn queue_storage_move(&self, asset: &str, tier: &str, purpose: Purpose) -> Result<StorageMove> {
        let asset = uuid_of(asset)?;
        self.write(|transaction| {
            role_of(transaction, &asset)?;
            let tier = tier_named(transaction, tier)?;
            check_alone(transaction, &asset)?;
            let identifier = Uuid::now_v7().to_string();
            let sql = format!("INSERT INTO storage_move (identifier, asset_uuid, tier_identifier, purpose, state, asked_at, changed_at) VALUES (?1, ?2, ?3, ?4, 'queued', {NOW}, {NOW})");
            transaction.execute(&sql, (&identifier, &asset, &tier.identifier, purpose.name()))?;
            move_with(transaction, &identifier)
        })
    }

    /// Gives the move that is next: one that was interrupted, or else the one that waits the longest.
    pub fn next_storage_move(&self) -> Result<Option<StorageMove>> {
        let sql = format!("SELECT {MOVE_COLUMNS} FROM storage_move WHERE state IN {ACTIVE} ORDER BY state = 'queued', asked_at, identifier LIMIT 1");
        self.read(|transaction| Ok(transaction.query_row(&sql, [], move_in).optional()?))
    }

    pub fn storage_move(&self, identifier: &str) -> Result<StorageMove> {
        self.read(|transaction| move_with(transaction, identifier))
    }

    /// Gives the moves, the newest first.
    pub fn storage_moves(&self, limit: u32) -> Result<Vec<StorageMove>> {
        self.read(|transaction| {
            let mut statement = transaction.prepare(&format!("SELECT {MOVE_COLUMNS} FROM storage_move ORDER BY asked_at DESC, identifier DESC LIMIT ?1"))?;
            let moves = statement.query_map([limit], move_in)?;
            Ok(moves.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Says that the copy from this place begins, or begins again.
    pub fn begin_storage_copy(&self, identifier: &str, from: &Path) -> Result<()> {
        let from = text_of(from)?;
        self.write(|transaction| {
            step(transaction, identifier, &[MoveState::Queued, MoveState::Copying], MoveState::Copying)?;
            transaction.execute("UPDATE storage_move SET from_path = ?2 WHERE identifier = ?1", (identifier, from))?;
            Ok(())
        })
    }

    /// Puts the checked copy into the catalogue, and the move into the state `copied`, together. A move that was cancelled in the
    /// meantime is a conflict, and nothing is kept.
    pub fn keep_storage_copy(&self, identifier: &str, to: &Path, files: &[MovedFile]) -> Result<StorageMove> {
        let to = text_of(to)?;
        let files = serde_json::to_string(files).map_err(|error| Error::Storage(error.to_string()))?;
        self.write(|transaction| {
            let asset = step(transaction, identifier, &[MoveState::Copying], MoveState::Copied)?.asset;
            keep_place(transaction, &asset, to)?;
            transaction.execute("UPDATE storage_move SET to_path = ?2, files = ?3 WHERE identifier = ?1", (identifier, to, files))?;
            move_with(transaction, identifier)
        })
    }

    /// Says that the old copy is taken away from now on. It is written before the first file goes.
    pub fn begin_storage_removal(&self, identifier: &str) -> Result<()> {
        self.write(|transaction| step(transaction, identifier, &[MoveState::Copied, MoveState::Removing], MoveState::Removing).map(|_| ()))
    }

    /// Does `remove` when no legal hold covers the file and old copies are still to go. Both are asked in one transaction with it,
    /// so that no hold can be placed between the answer and the removal.
    pub fn take_away(&self, question: &Question, remove: impl FnOnce() -> Result<()>) -> Result<()> {
        self.write(|transaction| {
            if let Some(reason) = reason_against(transaction, question)? {
                return refused(reason);
            }
            let takes: Option<bool> = transaction.query_row("SELECT takes_old_away FROM storage_tier_setting", [], |row| row.get(0)).optional()?;
            if takes != Some(true) {
                return refused("taking old copies away was switched off");
            }
            remove()
        })
    }

    /// Ends the move after the recording at the old place is gone: the catalogue forgets the place, and the export profile that it
    /// had goes to the new one. `old_copy` tells what stayed there all the same.
    pub fn end_storage_removal(&self, identifier: &str, old_copy: &str) -> Result<()> {
        self.write(|transaction| {
            let done = step(transaction, identifier, &[MoveState::Removing], MoveState::Done)?;
            let (Some(from), Some(to)) = (&done.from, &done.to) else { return Err(Error::Storage(format!("the move {identifier} has no places"))) };
            let profile: Option<String> = transaction.query_row("SELECT profile FROM asset_file WHERE path = ?1", [from], |row| row.get(0)).optional()?.flatten();
            transaction.execute("DELETE FROM asset_file WHERE path = ?1 AND asset_uuid = ?2", (from, &done.asset))?;
            if let Some(profile) = profile {
                transaction.execute("UPDATE asset_file SET profile = coalesce(profile, ?2) WHERE path = ?1", (to, profile))?;
                queue_asset(transaction, &done.asset)?;
            }
            // An edit during the move can have come after the copy of the sidecar (#163).
            crate::sidecar::queue_asset(transaction, &done.asset)?;
            transaction.execute("UPDATE storage_move SET old_copy = ?2 WHERE identifier = ?1", (identifier, old_copy))?;
            Ok(())
        })
    }

    /// Ends the move with the old copy at its place, and says why it is there.
    pub fn end_storage_move(&self, identifier: &str, old_copy: &str) -> Result<()> {
        self.write(|transaction| {
            step(transaction, identifier, &[MoveState::Copied, MoveState::Removing], MoveState::Done)?;
            transaction.execute("UPDATE storage_move SET old_copy = ?2 WHERE identifier = ?1", (identifier, old_copy))?;
            Ok(())
        })
    }

    /// Ends a move of which nothing came into the catalogue: `failed` (it can be asked for again) or `refused`.
    pub fn fail_storage_move(&self, identifier: &str, state: MoveState, message: &str) -> Result<()> {
        self.write(|transaction| {
            step(transaction, identifier, &[MoveState::Queued, MoveState::Copying], state)?;
            transaction.execute("UPDATE storage_move SET message = ?2 WHERE identifier = ?1", (identifier, message))?;
            Ok(())
        })
    }

    /// Cancels a move whose copy is not in the catalogue yet. After that there is nothing to cancel.
    pub fn cancel_storage_move(&self, identifier: &str) -> Result<StorageMove> {
        self.write(|transaction| {
            step(transaction, identifier, &[MoveState::Queued, MoveState::Copying], MoveState::Cancelled)?;
            move_with(transaction, identifier)
        })
    }

    /// Puts a move that failed or was cancelled into the queue again.
    pub fn retry_storage_move(&self, identifier: &str) -> Result<StorageMove> {
        self.write(|transaction| {
            let asset = move_with(transaction, identifier)?.asset;
            check_alone(transaction, &asset)?;
            step(transaction, identifier, &[MoveState::Failed, MoveState::Refused, MoveState::Cancelled], MoveState::Queued)?;
            move_with(transaction, identifier)
        })
    }
}

#[cfg(test)]
#[path = "storage_tiers_tests.rs"]
mod tests;
