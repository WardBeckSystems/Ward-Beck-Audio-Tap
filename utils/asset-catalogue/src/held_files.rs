// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The files of the held assets (WardBeckSystems/WBSps.ca-Site-building-tools#153): are they still where they were?
//!
//! The Tap cannot stop another program, or a person with a file manager, from deleting a file in a folder of the user. It can
//! only see it afterwards. So the places are kept from the first look on, apart from the places of the catalogue, and each look
//! compares them. It reads the identity in each file, and changes nothing on the disk. Audio that was changed inside a file is
//! found by the scrubber of the asset ledger (#154), which reads all of it.

use crate::error::{Error, Result};
use crate::holds::every_covered;
use crate::store::{Store, NOW};
use crate::wave::WaveFile;
use rusqlite::Transaction;
use serde::Serialize;
use serde_json::{json, Value};
use std::path::Path;

/// What a look at a place found.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Place {
    There,
    /// The folder is there and the file is not.
    Missing,
    /// The folder is not there: a drive that is not connected, or a folder that was deleted or renamed.
    FolderAbsent,
    /// The file of another asset is there.
    Replaced,
    /// The disk or the permissions refuse it, or it is not an audio file any more.
    Unreadable,
}

impl Place {
    pub fn name(self) -> &'static str {
        match self {
            Place::There => "there",
            Place::Missing => "missing",
            Place::FolderAbsent => "folder_absent",
            Place::Replaced => "replaced",
            Place::Unreadable => "unreadable",
        }
    }

    /// Looks at the place where a file of `asset` was.
    fn look(path: &Path, asset: &str) -> Place {
        match path.metadata() {
            Ok(metadata) if metadata.is_file() => match WaveFile::read(path) {
                Ok(file) if file.uuid.as_deref() == Some(asset) => Place::There,
                Ok(_) => Place::Replaced,
                Err(_) => Place::Unreadable,
            },
            Ok(_) => Place::Replaced,
            Err(error) if [std::io::ErrorKind::NotFound, std::io::ErrorKind::NotADirectory].contains(&error.kind()) => {
                if path.parent().is_some_and(Path::is_dir) { Place::Missing } else { Place::FolderAbsent }
            }
            Err(_) => Place::Unreadable,
        }
    }
}

/// A place where something else was found than at the look before.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Difference {
    pub asset: String,
    pub path: String,
    /// None: this was the first look.
    pub before: Option<String>,
    pub now: Place,
}

/// Notes where the catalogue saw the files of every held asset, and gives all the places that are known: (asset, path, outcome).
pub(crate) fn note_places(transaction: &Transaction) -> Result<Vec<(String, String, Option<String>)>> {
    let (covered, _) = every_covered(transaction)?;
    let mut places = Vec::new();
    for asset in covered {
        transaction.execute(&format!("INSERT INTO held_file (asset_uuid, path, noted_at) SELECT asset_uuid, path, {NOW} FROM asset_file WHERE asset_uuid = ?1 ON CONFLICT DO NOTHING"), [&asset])?;
        let mut statement = transaction.prepare("SELECT path, outcome FROM held_file WHERE asset_uuid = ?1 ORDER BY path")?;
        for row in statement.query_map([&asset], |row| Ok((row.get(0)?, row.get(1)?)))? {
            let (path, outcome) = row?;
            places.push((asset.clone(), path, outcome));
        }
    }
    Ok(places)
}

impl Store {
    /// Looks at every place where a file of a held asset was. Gives what is not as it was at the last look. It reads the start of
    /// each file, so call it from a thread of its own.
    pub fn check_held_files(&self) -> Result<Vec<Difference>> {
        // The disk is read outside the transaction: a slow drive must not stop the edits.
        let places = self.write(note_places)?;
        let looked: Vec<_> = places.into_iter().map(|(asset, path, before)| Difference { now: Place::look(Path::new(&path), &asset), asset, path, before }).collect();
        self.write(|transaction| {
            for place in &looked {
                let sql = format!("UPDATE held_file SET since = iif(outcome IS ?3, since, {NOW}), outcome = ?3, checked_at = {NOW} WHERE asset_uuid = ?1 AND path = ?2");
                transaction.execute(&sql, (&place.asset, &place.path, place.now.name()))?;
            }
            Ok(())
        })?;
        Ok(looked.into_iter().filter(|place| place.before.as_deref() != Some(place.now.name())).collect())
    }

    /// Gives the files of the held assets as the last look found them: `{assets, without_file, files: [{uuid, path, outcome, since,
    /// checked_at}], complete}`. `files` has only what is not there. `without_file`: the held assets of which no known place has the
    /// file now, or of which no place was ever known.
    pub fn held_files(&self) -> Result<Value> {
        self.read(|transaction| {
            let (covered, complete) = every_covered(transaction)?;
            let mut covered: Vec<String> = covered.into_iter().collect();
            covered.sort_unstable();
            let (mut files, mut without_file) = (Vec::new(), Vec::new());
            for asset in &covered {
                let mut statement = transaction.prepare("SELECT path, outcome, since, checked_at FROM held_file WHERE asset_uuid = ?1 ORDER BY path")?;
                let places = statement.query_map([asset], |row| Ok(json!({"uuid": asset, "path": row.get::<_, String>(0)?, "outcome": row.get::<_, Option<String>>(1)?, "since": row.get::<_, Option<String>>(2)?, "checked_at": row.get::<_, Option<String>>(3)?})))?;
                let places: Vec<Value> = places.collect::<rusqlite::Result<_>>().map_err(Error::from)?;
                if !places.iter().any(|place| place["outcome"] == "there") {
                    without_file.push(asset);
                }
                files.extend(places.iter().filter(|place| place["outcome"] != "there").cloned());
            }
            Ok(json!({"assets": covered.len(), "without_file": without_file, "files": files, "complete": complete}))
        })
    }
}

#[cfg(test)]
#[path = "held_files_tests.rs"]
mod tests;
