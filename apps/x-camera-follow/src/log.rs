// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The shot and talker log: each entry with timecode, the last ones in memory and all in a file.
//!
//! The file: `camera-follow-log.jsonl` beside the Tap's log, one JSON (JavaScript Object Notation) object a line. Why: an
//! edit decision list and the asset lineage can be made from it later. Past `FILE_LIMIT` it becomes
//! `camera-follow-log.1.jsonl` (the one before that is gone).
//!
//! The timecode is the house timecode, as SPROCKETS records it: the time of day in UTC (Coordinated Universal Time),
//! 100 frames a second. `unix_seconds` gives the same moment for any other frame rate.

use serde_json::{json, Map, Value};
use std::collections::VecDeque;
use std::io::Write as _;
use std::path::PathBuf;

/// The entries that the API (Application Programming Interface) gives.
const KEPT: usize = 500;
const FILE_LIMIT: u64 = 8 * 1024 * 1024;

pub fn timecode(unix_seconds: f64) -> String {
    let hundredths = (unix_seconds * 100.0).floor() as u64 % 8_640_000;
    let seconds = hundredths / 100;
    format!("{:02}:{:02}:{:02}.{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60, hundredths % 100)
}

#[derive(Default)]
pub struct Log {
    entries: VecDeque<Value>,
    /// None: no file (the tests)
    pub file: Option<PathBuf>,
}

impl Log {
    /// Adds an entry: `event` and the other keys of `facts`.
    pub fn add(&mut self, unix_seconds: f64, event: &str, facts: Value) {
        let mut entry = Map::new();
        entry.insert("timecode".into(), json!(timecode(unix_seconds)));
        entry.insert("unix_seconds".into(), json!((unix_seconds * 1000.0).round() / 1000.0));
        entry.insert("event".into(), json!(event));
        entry.extend(facts.as_object().cloned().unwrap_or_default());
        let entry = Value::Object(entry);
        if let Some(file) = &self.file {
            if let Err(error) = append(file, &entry) {
                wbs_log::warn("camera-follow", &format!("the shot log is not written: {error}"));
            }
        }
        self.entries.push_back(entry);
        while self.entries.len() > KEPT {
            self.entries.pop_front();
        }
    }

    /// The entries, the newest last.
    pub fn json(&self) -> Value {
        json!({"entries": self.entries, "file": self.file.as_ref().map(|file| file.display().to_string())})
    }
}

fn append(file: &PathBuf, entry: &Value) -> std::io::Result<()> {
    if std::fs::metadata(file).is_ok_and(|facts| facts.len() > FILE_LIMIT) {
        std::fs::rename(file, file.with_extension("1.jsonl"))?;
    }
    writeln!(std::fs::OpenOptions::new().create(true).append(true).open(file)?, "{entry}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn entries_have_timecode_and_reach_the_file() {
        assert_eq!(timecode(86_400.0 * 3.0 + 3_661.257), "01:01:01.25");
        let file = std::env::temp_dir().join(format!("camera-follow-log-test-{}.jsonl", std::process::id()));
        let mut log = Log { file: Some(file.clone()), ..Log::default() };
        log.add(0.0, "shot", json!({"input": 3}));
        for _ in 0..KEPT {
            log.add(1.0, "talk_start", json!({}));
        }
        let lines = std::fs::read_to_string(&file).unwrap();
        std::fs::remove_file(&file).unwrap();
        let first: Value = serde_json::from_str(lines.lines().next().unwrap()).unwrap();
        assert_eq!((first["event"].as_str(), first["input"].as_u64(), first["timecode"].as_str()), (Some("shot"), Some(3), Some("00:00:00.00")));
        assert_eq!(lines.lines().count(), KEPT + 1);
        assert_eq!(log.json()["entries"].as_array().unwrap().len(), KEPT);
    }
}
