// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! One job: what was asked, how far it is, and what became of each file.

use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::Arc;
use wbs_ingest::{Control, Failure, Outcome, State};

/// The most results of good files that one job keeps, and the most of all the others. The counts have every file. Why: a card can
/// have a million files, and the status gives all results each time.
const MOST_RESULTS: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Phase {
    Waiting,
    Running,
    Done,
    Stopped,
}

/// The number of files by what became of them.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub(crate) struct Counts {
    pub imported: usize,
    pub quarantined: usize,
    pub already_there: usize,
    pub failed: usize,
}

/// A request that is in the queue, at work or finished.
pub(crate) struct Job {
    pub number: u64,
    pub store: PathBuf,
    pub phase: Phase,
    /// None: the folder is not read yet.
    pub files: Option<usize>,
    pub counts: Counts,
    results: Vec<Value>,
    /// The file at work, and its bytes.
    pub current: Option<(String, u64)>,
    pub control: Arc<Control>,
}

impl Job {
    pub fn new(number: u64, store: PathBuf) -> Job {
        Job { number, store, phase: Phase::Waiting, files: None, counts: Counts::default(), results: Vec::new(), current: None, control: Arc::default() }
    }

    /// Notes what became of the file `source`.
    pub fn note(&mut self, source: &str, outcome: &Result<Outcome, Failure>) {
        let (count, result) = match outcome {
            Ok(Outcome::Arrived(record, path)) => {
                let is_good = record.state == State::Imported;
                let count = if is_good { &mut self.counts.imported } else { &mut self.counts.quarantined };
                (count, json!({"source": source, "outcome": record.state, "uuid": record.asset.uuid, "file": path.to_string_lossy(), "reasons": record.reasons, "warnings": record.warnings, "overrides": record.overrides, "findings": record.headers.findings}))
            }
            Ok(Outcome::AlreadyThere { uuid, file, state, headers_differ }) => {
                (&mut self.counts.already_there, json!({"source": source, "outcome": "already_there", "uuid": uuid, "file": file, "state": state, "headers_differ": headers_differ}))
            }
            Err(failure) => {
                let outcome = match failure {
                    Failure::Refused(_) => "refused",
                    Failure::Stopped => "stopped",
                    Failure::Failed(_) => "failed",
                };
                (&mut self.counts.failed, json!({"source": source, "outcome": outcome, "error": failure.to_string()}))
            }
        };
        *count += 1;
        let is_good = |result: &Value| result["outcome"] == json!("imported");
        if self.results.iter().filter(|kept| is_good(kept) == is_good(&result)).count() < MOST_RESULTS {
            self.results.push(result);
        }
    }

    /// Gives the job for the status.
    pub fn json(&self) -> Value {
        let current = self.current.as_ref().map(|(file, bytes)| {
            // Each byte is copied and then read back.
            json!({"source": file, "bytes": bytes, "bytes_done": self.control.bytes_done.load(Ordering::Relaxed) / 2})
        });
        json!({"job": self.number, "store": path_text(&self.store), "state": self.phase, "files": self.files, "counts": self.counts, "current": current, "results": self.results})
    }

    /// Gives the outcome and the error of each file that has a result, by its source.
    pub fn outcomes(&self) -> std::collections::HashMap<String, (String, String)> {
        let text = |result: &Value, name: &str| result[name].as_str().unwrap_or_default().to_string();
        self.results.iter().map(|result| (text(result, "source"), (text(result, "outcome"), text(result, "error")))).collect()
    }

    pub fn is_stopped(&self) -> bool {
        self.control.stop.load(Ordering::Relaxed)
    }
}

pub(crate) fn path_text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}
