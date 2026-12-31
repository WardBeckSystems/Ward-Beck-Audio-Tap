// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What follows an import: the other parts of asset management are told of each file that is in a store now
//! (docs/PAM-DESIGN.md, section 8).
//!
//! - **The asset catalogue** registers the file (`POST /api/catalogue/unregistered`), so that it is an asset
//!   (WardBeckSystems/WBSps.ca-Site-building-tools#144).
//! - **The proxies** queue its peak files, its picture and its listening proxy (`POST /api/proxies`, #147). They make them on a
//!   thread of their own at the lowest priority, inside the limits of their cache.
//! - The asset ledger is not written here: trail.rs writes each file that came in and each override (#145, #154).
//! - The loudness profile needs no word from here: apps/audio-profiles looks into the stores by itself.
//!
//! A part that does not run, or that refuses, fails no import: it is told in the log. A file in the quarantine is told to nobody.
//! Each plugin is asked through its route, never through its crate.

use serde_json::{json, Value};
use std::path::Path;
use wbs_ingest::{Follower, Record, State};
use wbs_plugin::Reply;

/// The routes of the two parts.
const CATALOGUE: &str = "/api/catalogue/unregistered";
const PROXIES: &str = "/api/proxies";

/// Tells the catalogue and the proxies of each new file.
pub(crate) struct Tell;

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
        if let Some(reason) = ask(CATALOGUE, &json!({"path": file})) {
            wbs_log::information("import", &format!("{uuid} is not registered in the catalogue: {reason}"));
        }
        if let Some(reason) = ask(PROXIES, &json!({"path": file})) {
            wbs_log::information("import", &format!("{uuid} has no proxies yet: {reason}"));
        }
    }
}
