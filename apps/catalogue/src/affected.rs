// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! What the bad recordings affect (WardBeckSystems/WBSps.ca-Site-building-tools#150): the quarantine of IMPORT (#144) and the last
//! report of the scrubber (#154), and everything in the catalogue that was made from one of them.
//!
//! Both are asked at each request, over their own routes: a file that came out of the quarantine is not in the next answer. What
//! could not be asked is told, so that an empty list never looks like good news.

use serde_json::{json, Map, Value};
use wbs_asset_catalogue::{Result, Store};
use wbs_plugin::Reply;

/// Asks a route of the Tap. An error says why there is no answer.
pub fn ask(path: &str, query: &str) -> std::result::Result<Value, String> {
    match wbs_plugin::route_get(path, query) {
        None => Err(format!("{path}: it does not run")),
        Some(Err(reason)) => Err(format!("{path}: {reason}")),
        Some(Ok(Reply::Json(status, body))) => {
            let body: Value = serde_json::from_slice(&body).map_err(|error| format!("{path}: {error}"))?;
            if status == 200 { Ok(body) } else { Err(format!("{path}: {}", body["error"].as_str().unwrap_or("it refuses"))) }
        }
        Some(Ok(_)) => Err(format!("{path}: the answer has another form")),
    }
}

/// What is known of the bad recordings.
#[derive(Default)]
struct Faults {
    /// The faults of each asset, by its UUID (Universally Unique Identifier), in the order in which they were found.
    sources: Map<String, Value>,
    /// Faults of files that have no UUID: nothing can be found from them.
    without_identity: Vec<Value>,
    not_known: Vec<String>,
}

impl Faults {
    fn add(&mut self, uuid: &Value, fault: Value) {
        let Some(uuid) = uuid.as_str() else { return self.without_identity.push(fault) };
        if let Some(faults) = self.sources.entry(uuid).or_insert_with(|| json!([])).as_array_mut() {
            faults.push(fault);
        }
    }

    /// Adds the quarantine of every store of IMPORT.
    fn add_quarantine(&mut self) {
        let answer = match ask("/api/import", "quarantine=1") {
            Ok(answer) => answer,
            Err(reason) => return self.not_known.push(reason),
        };
        let Some(files) = answer["quarantine"].as_array() else { return self.not_known.push("/api/import: it does not tell its quarantine".into()) };
        for file in files {
            self.add(&file["uuid"], json!({"fault": "quarantined", "path": file["path"], "reasons": file["reasons"], "good_copies": []}));
        }
        let closed = answer["closed"].as_array().into_iter().flatten().filter_map(Value::as_str);
        self.not_known.extend(closed.map(|store| format!("/api/import: the store {store} is not open")));
    }

    /// Adds the recordings that the scrubber found changed, missing or unreadable.
    fn add_scrub(&mut self) {
        let report = match ask("/api/ledger/scrub", "") {
            Ok(report) => report,
            Err(reason) => return self.not_known.push(reason),
        };
        for problem in report["problems"].as_array().into_iter().flatten() {
            let reasons: Vec<&Value> = Some(&problem["message"]).filter(|message| message.is_string()).into_iter().collect();
            self.add(&problem["asset"], json!({"fault": problem["outcome"], "path": problem["path"], "reasons": reasons, "good_copies": problem["good_copies"]}));
        }
        if report["run"].is_null() {
            self.not_known.push("/api/ledger/scrub: the recordings were not checked yet".into());
        } else if report["run"]["finished"].is_null() {
            self.not_known.push("/api/ledger/scrub: the last check is not finished".into());
        }
        if let Some(reason) = report["error"].as_str() {
            self.not_known.push(format!("/api/ledger/scrub: {reason}"));
        }
        let unread = report["run"]["unread"].as_array().map_or(0, Vec::len);
        if unread > 0 {
            self.not_known.push(format!("/api/ledger/scrub: {unread} folders or sidecars could not be read"));
        }
    }
}

/// Gives the bad recordings and all that they affect: `{sources: [{uuid, faults: [{fault, path, reasons, good_copies}]}],
/// without_identity, not_known, count, complete, affected}`.
pub fn of_every_fault(store: &Store, offset: usize, limit: usize) -> Result<Value> {
    let mut faults = Faults::default();
    faults.add_quarantine();
    faults.add_scrub();
    let uuids: Vec<String> = faults.sources.keys().cloned().collect();
    let mut answer = store.affected(&uuids, offset, limit)?;
    let sources: Vec<Value> = faults.sources.into_iter().map(|(uuid, faults)| json!({"uuid": uuid, "faults": faults})).collect();
    answer["sources"] = json!(sources);
    answer["without_identity"] = json!(faults.without_identity);
    answer["not_known"] = json!(faults.not_known);
    Ok(answer)
}
