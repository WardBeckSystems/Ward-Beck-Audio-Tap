// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What follows an import: the other parts of asset management are told of each file that is in a store now
//! (docs/PAM-DESIGN.md, section 8).
//!
//! - **The asset catalogue** registers the file (`POST /api/catalogue/unregistered`), so that it is an asset
//!   (WardBeckSystems/WBSps.ca-Site-building-tools#144).
//! - **The proxies** queue its peak files, its picture and its listening proxy (`POST /api/proxies`, #147). They make them on a
//!   thread of their own at the lowest priority, inside the limits of their cache.
//! - **The asset ledger** gets an `override` entry when a person took the file out of the quarantine (#145). The record beside the file
//!   has who and why; the ledger has that it happened, in a chain that shows when a line of it is changed.
//! - The loudness profile needs no word from here: apps/audio-profiles looks into the stores by itself.
//!
//! A part that does not run, or that refuses, fails no import: it is told in the log. A file in the quarantine is told to nobody.
//! Each plugin is asked through its route, never through its crate.

use serde_json::{json, Value};
use std::path::Path;
use std::sync::OnceLock;
use wbs_asset_ledger::{place_of, ActorKind, Entry, Event, Ledger};
use wbs_ingest::{Follower, Record, State};
use wbs_plugin::Reply;

/// The name of this program in the ledger, and the code of the check that a person overrode.
const PROGRAM: &str = "import";
const GATE_CHECKS: &str = "gate-checks";
/// The routes of the two parts.
const CATALOGUE: &str = "/api/catalogue/unregistered";
const PROXIES: &str = "/api/proxies";

/// Tells the catalogue, the proxies and the ledger of each new file.
pub(crate) struct Tell;

/// Gives the ledger that every part of the Tap writes into.
fn ledger() -> &'static Ledger {
    static LEDGER: OnceLock<Ledger> = OnceLock::new();
    LEDGER.get_or_init(|| Ledger::new(&wbs_log::log_path().with_file_name("asset-ledger")))
}

/// Gives the entry for a file that a person took out of the quarantine. It has no name and no reason: those are in the record.
pub(crate) fn override_entry(record: &Record, file: &Path) -> Entry {
    let audio_sha256 = record.asset.audio_sha256.as_ref().map(|checksum| checksum.to_ascii_lowercase());
    Entry { code: Some(GATE_CHECKS.into()), place: Some(place_of(file)), audio_sha256, ..Entry::new(Event::Override, record.asset.uuid, ActorKind::Person, PROGRAM) }
}

/// Sends a request to another plugin. None: it went well. Else why not.
fn ask(route: &str, body: &Value) -> Option<String> {
    match wbs_plugin::route_post(route, &body.to_string()) {
        None => Some("that part of the Tap does not run".into()),
        Some(Err(reason)) => Some(reason),
        // 202: the proxies have it in their queue.
        Some(Ok(Reply::Json(200 | 202, _))) => None,
        Some(Ok(Reply::Json(status, answer))) => {
            let answer: Value = serde_json::from_slice(&answer).unwrap_or_default();
            Some(answer["error"].as_str().or_else(|| answer["reason"].as_str()).map_or_else(|| format!("status {status}"), String::from))
        }
        Some(Ok(_)) => Some("the answer has another form".into()),
    }
}

impl Follower for Tell {
    fn arrived(&self, record: &Record, file: &Path) {
        if record.state != State::Imported {
            return;
        }
        let uuid = record.asset.uuid;
        // The last override is the one that brought the file here: a file that came in directly has none.
        if !record.overrides.is_empty() {
            if let Err(error) = ledger().record(&override_entry(record, file)) {
                wbs_log::warn("import", &format!("the asset ledger did not take the override of {uuid}: {error}"));
            }
        }
        if let Some(reason) = ask(CATALOGUE, &json!({"path": file})) {
            wbs_log::information("import", &format!("{uuid} is not registered in the catalogue: {reason}"));
        }
        if let Some(reason) = ask(PROXIES, &json!({"path": file})) {
            wbs_log::information("import", &format!("{uuid} has no proxies yet: {reason}"));
        }
    }
}
