// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The places of the files: which ones the catalogue has, and how a file gets one whose UUID (Universally Unique Identifier) is not
//! in the file but in the record beside it (WardBeckSystems/WBSps.ca-Site-building-tools#141).

use crate::error::{refused, Error, Result};
use crate::store::{uuid_of, Registered, Store, NOW};
use rusqlite::OptionalExtension;
use serde_json::Value;
use std::collections::HashSet;

/// A file whose identity is known from the record of its import.
#[derive(Clone, Debug)]
pub struct FilePlace<'text> {
    /// The real path, with no link in it.
    pub path: &'text str,
    pub uuid: &'text str,
    /// The checksum of the audio, SHA-256 (Secure Hash Algorithm, 256 bits). None: the record has none.
    pub audio_sha256: Option<&'text str>,
}

impl Store {
    /// Gives every path at which the catalogue has seen a file.
    pub fn every_place(&self) -> Result<HashSet<String>> {
        self.read(|transaction| {
            let mut statement = transaction.prepare("SELECT path FROM asset_file")?;
            let paths = statement.query_map([], |row| row.get(0))?;
            Ok(paths.collect::<rusqlite::Result<_>>()?)
        })
    }

    /// Tells whether the catalogue has the asset, at any place or at none.
    pub fn has_asset(&self, uuid: &str) -> Result<bool> {
        let uuid = uuid_of(uuid)?;
        self.read(|transaction| Ok(transaction.query_row("SELECT count(*) FROM asset WHERE uuid = ?1", [uuid], |row| row.get::<_, i64>(0))? > 0))
    }

    /// Registers a file by the UUID in its record, and gives the asset. The same file again changes nothing. A place that another
    /// asset has is refused: `register_file` can read which file is there now, and this cannot.
    pub fn register_place(&self, place: &FilePlace) -> Result<Value> {
        self.register_place_told(place).map(|(asset, _)| asset)
    }

    /// Does the work of `register_place`, and tells what of it the catalogue did not have before, for the asset ledger.
    pub fn register_place_told(&self, place: &FilePlace) -> Result<(Value, Registered)> {
        let uuid = uuid_of(place.uuid)?;
        let told = self.write(|transaction| {
            let sql = format!("INSERT INTO asset (uuid, role, audio_sha256, registered_at, changed_at) VALUES (?1, 'archived', ?2, {NOW}, {NOW}) ON CONFLICT DO NOTHING");
            let is_new_asset = transaction.execute(&sql, (&uuid, place.audio_sha256))? == 1;
            let known: Option<String> = transaction.query_row("SELECT audio_sha256 FROM asset WHERE uuid = ?1", [&uuid], |row| row.get(0))?;
            if known.is_some() && place.audio_sha256.is_some() && known.as_deref() != place.audio_sha256 {
                return Err(Error::Conflict(format!("{}: another file with this UUID has other audio", place.path)));
            }
            transaction.execute("UPDATE asset SET audio_sha256 = coalesce(audio_sha256, ?2) WHERE uuid = ?1", (&uuid, place.audio_sha256))?;
            let holder: Option<String> = transaction.query_row("SELECT asset_uuid FROM asset_file WHERE path = ?1", [place.path], |row| row.get(0)).optional()?;
            if holder.as_ref().is_some_and(|holder| *holder != uuid) {
                return refused(format!("{}: the catalogue has another asset at this place", place.path));
            }
            transaction.execute(&format!("INSERT INTO asset_file (path, asset_uuid, seen_at) VALUES (?1, ?2, {NOW}) ON CONFLICT (path) DO UPDATE SET seen_at = excluded.seen_at"), (place.path, &uuid))?;
            Ok(Registered { is_new_asset, is_new_place: holder.is_none(), is_sealed_now: is_new_asset && place.audio_sha256.is_some(), ..Registered::default() })
        })?;
        Ok((self.asset(&uuid)?, told))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIRST: &str = "019b7141-0000-7000-8000-000000000001";
    const SECOND: &str = "019b7141-0000-7000-8000-000000000002";

    #[test]
    fn a_place_is_registered_one_time_and_never_for_two_assets() {
        let folder = std::env::temp_dir().join(format!("wbs-places-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let store = Store::open(&folder.join("catalogue.sqlite")).unwrap();
        let place = FilePlace { path: "/music/horn.mp3", uuid: FIRST, audio_sha256: None };
        assert!(store.every_place().unwrap().is_empty() && !store.has_asset(FIRST).unwrap());
        let asset = store.register_place(&place).unwrap();
        assert_eq!((&asset["uuid"], &asset["role"], &asset["revision"]), (&FIRST.into(), &"archived".into(), &0.into()));
        assert_eq!(asset["files"][0]["path"], "/music/horn.mp3");
        assert_eq!(store.register_place(&place).unwrap()["revision"], 0);
        assert!(store.every_place().unwrap().contains("/music/horn.mp3") && store.has_asset(FIRST).unwrap());
        // The refusal leaves nothing of the second asset.
        assert!(matches!(store.register_place(&FilePlace { uuid: SECOND, ..place.clone() }), Err(Error::Refused(_))));
        assert!(!store.has_asset(SECOND).unwrap());
        store.register_place(&FilePlace { path: "/music/horn.wav", audio_sha256: Some("aa"), ..place.clone() }).unwrap();
        assert!(matches!(store.register_place(&FilePlace { path: "/other.wav", audio_sha256: Some("bb"), ..place }), Err(Error::Conflict(_))));
        assert_eq!(store.every_place().unwrap().len(), 2);
        drop(store);
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
