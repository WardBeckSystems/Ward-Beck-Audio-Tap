// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What the import writes into the asset ledger (WardBeckSystems/WBSps.ca-Site-building-tools#154): each file that came into a
//! store or its quarantine, and each file that a person took out of the quarantine.
//!
//! The ledger takes no name and no reason: who took a file out, and why, stays in the record beside the file. An entry that the
//! ledger refuses is told in the log, and the import is done all the same.

use std::path::Path;
use wbs_asset_ledger::{place_of, ActorKind, Entry, Event};
use wbs_ingest::{Follower, Record, State};

/// The name of this program in the ledger.
const PROGRAM: &str = "import";

/// Writes the entries.
pub struct Trail;

impl Follower for Trail {
    fn arrived(&self, record: &Record, file: &Path) {
        // A file that has an override was in the quarantine, and is in the ledger from then.
        let (event, code) = match (record.overrides.is_empty(), record.state) {
            (false, _) => (Event::Override, "quarantine"),
            (true, State::Imported) => (Event::Ingested, "imported"),
            (true, State::Quarantined) => (Event::Ingested, "quarantined"),
        };
        let entry = Entry { code: Some(code.into()), audio_sha256: record.asset.audio_sha256.clone(), place: Some(place_of(file)), ..Entry::new(event, record.asset.uuid, ActorKind::Person, PROGRAM) };
        if let Err(error) = wbs_asset_ledger::shared().record(&entry) {
            wbs_log::warn("import", &format!("the asset ledger did not take {code} of {}: {error}", record.asset.uuid));
        }
    }
}
