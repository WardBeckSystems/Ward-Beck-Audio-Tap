// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The question before a file is deleted, moved or replaced: does a legal hold cover it?
//! (WardBeckSystems/WBSps.ca-Site-building-tools#153)
//!
//! The holds are in the asset catalogue, which is in another process of the Tap: the question goes through the host
//! (`GET /api/catalogue?held=`). **No answer means no**: when the catalogue does not run, cannot be read or answers in another form,
//! the file stays.
//!
//! Every part of the Tap that deletes, moves or replaces a file of a recording asks here first. tests/every_path.rs has the
//! list of all the places that do so, and fails when there is a new one.
//!
//! Between the answer and the deletion a hold can be placed: ask just before, and again for each file.
//!
//! It waits for another process: never call it on an audio thread.

use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use wbs_plugin::Reply;

/// The most assets in one question.
const MOST_ASKED: usize = 100;
/// The word for a file that does not say which asset it is.
const UNKNOWN: &str = "unknown";

/// Why a file has to stay.
pub type Reason = String;

/// What is known of a file.
#[derive(Clone, Copy, Debug, Default)]
pub struct File<'file> {
    /// The UUID (Universally Unique Identifier) of its asset. None: it has none, or it cannot be read. While there is any hold,
    /// such a file stays.
    pub uuid: Option<&'file str>,
    /// The UUID of what the file names as its source.
    pub source: Option<&'file str>,
    pub path: Option<&'file Path>,
}

/// Writes a text so that it can be a value in the query of an address.
fn escaped(text: &[u8]) -> String {
    text.iter().map(|byte| if byte.is_ascii_alphanumeric() || b"-_.~/".contains(byte) { char::from(*byte).to_string() } else { format!("%{byte:02X}") }).collect()
}

/// Asks the catalogue. Gives its answers.
fn answers(query: &str) -> Result<Vec<Value>, Reason> {
    let not_known = |reason: &str| format!("nobody can tell whether it is under a legal hold: {reason}");
    match wbs_plugin::route_get("/api/catalogue", query) {
        None => Err(not_known("the asset catalogue does not run")),
        Some(Err(reason)) => Err(not_known(&format!("the asset catalogue does not answer: {reason}"))),
        Some(Ok(Reply::Json(status, body))) => {
            let body: Value = serde_json::from_slice(&body).unwrap_or_default();
            match body["answers"].as_array() {
                Some(answers) if status == 200 => Ok(answers.clone()),
                _ => Err(not_known(&format!("the asset catalogue: {}", body["error"].as_str().unwrap_or("its answer has another form")))),
            }
        }
        Some(Ok(_)) => Err(not_known("the answer of the asset catalogue has another form")),
    }
}

/// Reads the answer for one asset. Only a plain yes is a yes.
fn read(answers: &[Value], asset: &str) -> Result<(), Reason> {
    let answer = answers.iter().find(|answer| answer["asset"].as_str().is_some_and(|named| named.eq_ignore_ascii_case(asset)));
    let answer = answer.ok_or("nobody can tell whether it is under a legal hold: the asset catalogue did not answer for it")?;
    match (&answer["may_go"], answer["reason"].as_str()) {
        (Value::Bool(true), None) => Ok(()),
        (_, reason) => Err(reason.unwrap_or("it is under a legal hold").into()),
    }
}

/// Tells whether the file may be deleted, moved or replaced. An error is the reason why not.
pub fn may_go(file: &File) -> Result<(), Reason> {
    let asset = file.uuid.unwrap_or(UNKNOWN);
    let mut query = format!("held={}", escaped(asset.as_bytes()));
    if let Some(source) = file.source {
        query.push_str(&format!("&source={}", escaped(source.as_bytes())));
    }
    if let Some(path) = file.path {
        // A name that is no Unicode text cannot be in the catalogue.
        query.push_str(&format!("&path={}", escaped(path.to_string_lossy().as_bytes())));
    }
    read(&answers(&query)?, asset)
}

/// Does the work of `may_go` for many assets, by their UUIDs.
pub fn which_may_go(assets: &[String]) -> HashMap<String, Result<(), Reason>> {
    let mut results = HashMap::new();
    for part in assets.chunks(MOST_ASKED) {
        let list: Vec<String> = part.iter().map(|asset| escaped(asset.as_bytes())).collect();
        let answers = answers(&format!("held={}", list.join(",")));
        for asset in part {
            results.insert(asset.clone(), answers.as_ref().map_err(Clone::clone).and_then(|answers| read(answers, asset)));
        }
    }
    results
}

#[cfg(test)]
mod tests;
