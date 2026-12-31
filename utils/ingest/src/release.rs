// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The way out of the quarantine: a person takes a file in all the same, and the record says who, when, why, and against
//! which reasons (WBSps.ca-Site-building-tools#145).
//!
//! The order is that of an import: the new record in `.wbs-import`, then the file gets its name in the store, then its
//! record, and the old record goes last. So a stop leaves the file in one of the two places, with its record.

use crate::copy::{checksums_of, rename_new, Control, Failure};
use crate::hooks::Hooks;
use crate::index::{read_record, Entry};
use crate::record::{record_path, Override, State};
use crate::store::{now, Outcome, Store};
use uuid::Uuid;

/// The most characters of each text of a permission.
const MOST_CHARACTERS: usize = 1000;

/// Who takes a file out of the quarantine, and why. Both are needed.
#[derive(Clone, Debug, PartialEq)]
pub struct Permission {
    by: String,
    why: String,
}

impl Permission {
    pub fn new(by: &str, why: &str) -> Result<Permission, String> {
        for (name, text) in [("by", by), ("why", why)] {
            if text.trim().is_empty() || text.chars().count() > MOST_CHARACTERS {
                return Err(format!("{name}: a text of at most {MOST_CHARACTERS} characters is needed"));
            }
        }
        Ok(Permission { by: by.trim().into(), why: why.trim().into() })
    }
}

impl Store {
    /// Takes the file with the name `file` out of the quarantine and into the store. The file itself does not change.
    ///
    /// A file with damage that the import found (cut short, no audio, a broken seal) stays: it is not what it says it is.
    pub fn release(&self, file: &str, permission: &Permission, hooks: &Hooks, control: &Control) -> Result<Outcome, Failure> {
        // The name is only compared with those that are there, so it cannot lead to another folder.
        let entry = self.entries().iter().find(|entry| entry.state == State::Quarantined && entry.file == file).cloned();
        let entry = entry.ok_or_else(|| Failure::Refused(format!("{file}: not in the quarantine of this store")))?;
        let from = self.path_of(&entry);
        let mut record = read_record(&record_path(&from)).ok_or_else(|| Failure::Failed(format!("{file}: its record cannot be read")))?;
        let damage = record.headers.severe();
        if !damage.is_empty() {
            return Err(Failure::Refused(format!("{file}: it is damaged and stays in the quarantine: {}", damage.join("; "))));
        }
        if checksums_of(&from, None, control)?.file != record.asset.file_sha256 {
            return Err(Failure::Failed(format!("{file}: it changed since its import")));
        }
        if let Some(there) = self.good_twin(&entry) {
            return Ok(there);
        }
        // As late as possible: nothing is changed before the answer.
        let guard = hooks.guard.as_ref().ok_or_else(|| Failure::Refused(format!("{file}: nobody can tell whether it is under a legal hold")))?;
        guard.may_move(&record, &from).map_err(|reason| Failure::Refused(format!("{file}: it stays where it is: {reason}")))?;
        let reasons = std::mem::take(&mut record.reasons);
        record.overrides.push(Override { unix_seconds: now(), by: permission.by.clone(), why: permission.why.clone(), reasons });
        record.state = State::Imported;
        let path = self.give_name(Uuid::now_v7(), &mut record, |to| rename_new(&from, to))?;
        {
            let mut entries = self.entries();
            entries.retain(|known| known.state != State::Quarantined || known.file != entry.file);
            entries.push(Entry::of(&record, &record.file));
        }
        for follower in &hooks.followers {
            follower.arrived(&record, &path);
        }
        // The file is out. An old record that stays has no file, and the next open leaves it out.
        let _ = std::fs::remove_file(record_path(&from));
        Ok(Outcome::Arrived(Box::new(record), path))
    }

    /// Gives the file in the store with the same audio in the same format. It came in after this one was rejected.
    fn good_twin(&self, rejected: &Entry) -> Option<Outcome> {
        let entries = self.entries();
        let twin = entries.iter().find(|entry| entry.state == State::Imported && entry.audio_sha256.is_some() && entry.audio_sha256 == rejected.audio_sha256 && entry.format == rejected.format)?;
        Some(Outcome::AlreadyThere { uuid: twin.uuid, file: twin.file.clone(), state: twin.state, headers_differ: twin.file_sha256 != rejected.file_sha256 })
    }
}
