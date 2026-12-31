// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Which file has an address now (WardBeckSystems/WBSps.ca-Site-building-tools#149): `urn:uuid:<UUID>`, which stays when a file
//! is moved, renamed, or read on another computer.
//!
//! It looks in the places that the catalogue has, in the recordings folders of SPROCKETS (with the drives that are connected)
//! and in the stores of IMPORT. Every file is looked at before it is given: a place where another file is now gives nothing. It
//! only reads: a place that is found is not kept.

use crate::affected::ask;
use crate::tiers::Tiers;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use wbs_asset_address::{find, identity_of, Address};
use wbs_asset_catalogue::{Error, Result, Store};
use wbs_storage_tiers::Away;

/// What a look at every place found.
#[derive(Default)]
struct Found {
    files: Vec<Value>,
    quarantined: Vec<Value>,
    /// Places where the file could be, and that are not there now: a drive that is not connected.
    absent: Vec<String>,
    not_asked: Vec<String>,
    /// Places in storage tiers that are not connected.
    away: Vec<Away>,
    tiers: Tiers,
}

impl Found {
    /// Looks at the file at `path`, which `from` named. False: it is not there, or it is another file.
    fn look(&mut self, address: &Address, path: &Path, from: &str) -> bool {
        let Some(identity) = identity_of(path).filter(|identity| identity.address == *address) else { return false };
        let list = if identity.is_quarantined { &mut self.quarantined } else { &mut self.files };
        if !list.iter().any(|file| file["path"] == json!(path)) {
            let mut file = json!({"path": path, "from": from});
            if let Some(tier) = self.tiers.name_of(path) {
                file["tier"] = json!(tier);
            }
            list.push(file);
        }
        true
    }

    fn look_in_catalogue(&mut self, address: &Address, store: Result<Option<impl AsRef<Store>>>) {
        let places = match store {
            Ok(Some(store)) => {
                self.tiers = Tiers::of(store.as_ref());
                store.as_ref().places(address.uuid())
            }
            Ok(None) => return,
            Err(error) => Err(error),
        };
        match places {
            Ok((mut places, _)) => {
                self.tiers.sort(&mut places);
                self.away = self.tiers.away(&places);
                places.retain(|place| !self.away.iter().any(|away| away.path == *place));
                for path in &places {
                    if !self.look(address, path, "catalogue") && !path.exists() {
                        self.absent.push(path.display().to_string());
                    }
                }
            }
            Err(Error::NotFound(_)) => {}
            Err(error) => self.not_asked.push(format!("/api/catalogue: {error}")),
        }
    }

    fn look_in_recordings(&mut self, address: &Address) {
        match ask("/api/sprockets/asset", &format!("uuid={}", address.uuid())) {
            Ok(answer) => {
                for path in answer["files"].as_array().into_iter().flatten().filter_map(|file| file["path"].as_str()) {
                    self.look(address, Path::new(path), "recordings");
                }
                let searched = answer["searched"].as_array().into_iter().flatten().filter_map(Value::as_str);
                self.absent.extend(searched.filter(|folder| !Path::new(folder).is_dir()).map(String::from));
            }
            Err(reason) => self.not_asked.push(reason),
        }
    }

    fn look_in_imports(&mut self, address: &Address) {
        let stores: Vec<PathBuf> = match ask("/api/import", "") {
            Ok(answer) => answer["stores"].as_array().into_iter().flatten().filter_map(|store| store["store"].as_str()).map(PathBuf::from).collect(),
            Err(reason) => return self.not_asked.push(reason),
        };
        let search = find(address, &stores);
        for path in search.files.iter().chain(&search.quarantined) {
            self.look(address, path, "imports");
        }
        self.absent.extend(search.absent.iter().map(|folder| folder.display().to_string()));
    }

    /// Gives the word for what was found, and the reason when no file can be given.
    fn state(&self) -> (&'static str, Option<String>) {
        if !self.files.is_empty() {
            ("found", None)
        } else if !self.quarantined.is_empty() {
            ("quarantined", Some("its file is in the quarantine of IMPORT".into()))
        } else if let Some(text) = Away::text(&self.away) {
            ("away", Some(text))
        } else if !self.not_asked.is_empty() {
            ("unknown", Some(self.not_asked.join("; ")))
        } else if !self.absent.is_empty() {
            ("not found", Some(format!("not there now: {}", self.absent.join(", "))))
        } else {
            ("not found", None)
        }
    }
}

/// Gives where the file of the address `text` is: `{address, uuid, state, files: [{path, from, tier?}], reason, away, absent,
/// not_asked}`. `away`: in a storage tier that is not connected; `reason` then says in which. `text` can be the UUID (Universally Unique Identifier) alone too. `store` is None when there is no database yet.
pub fn resolve(text: &str, store: Result<Option<impl AsRef<Store>>>) -> Result<Value> {
    let address = Address::parse(text).or_else(|| Address::of_uuid(text)).ok_or_else(|| Error::Refused("address is urn:uuid: and the UUID of an asset".into()))?;
    let mut found = Found::default();
    found.look_in_catalogue(&address, store);
    // The two others can take long: they look through folders.
    if found.files.is_empty() {
        found.look_in_recordings(&address);
        found.look_in_imports(&address);
    }
    let (state, reason) = found.state();
    Ok(json!({"address": address.to_string(), "uuid": address.uuid(), "state": state, "files": found.files, "reason": reason, "away": found.away, "absent": found.absent, "not_asked": found.not_asked}))
}
