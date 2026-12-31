// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Reads a journal file back: its start, its events after a number, and its keyframes.
//!
//! Why a separate file: journal.rs writes the journal; this is the reading for GET /api/journal.

use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use serde_json::Value;

use super::MOST_EVENTS;

/// What one reading of a journal gives.
#[derive(Default)]
pub(super) struct Reading {
    /// The header: when the journal was opened.
    pub(super) opened: Value,
    /// The state at the start (keyframe 1), by route.
    pub(super) state: Value,
    /// The lines of the later keyframes, without their state.
    pub(super) keyframes: Vec<Value>,
    /// How many commands the `lost` lines count.
    pub(super) lost: u64,
    /// The events after the number asked, at most MOST_EVENTS.
    pub(super) events: Vec<Value>,
}

/// Puts the routes of one keyframe line into `state`.
fn add_state(state: &mut Value, more: Value) {
    match (state.as_object_mut(), more) {
        (Some(routes), Value::Object(more)) => routes.extend(more),
        (_, more) => *state = more,
    }
}

/// Gives a keyframe line without its state, None for any other line. Why: a state is some megabytes, a long take has many,
/// and a page reads the journal again and again.
fn keyframe_head(line: &str) -> Option<Value> {
    // `type` comes before every field that holds free text (`line`), so its first place is the right one.
    let kind = line.find(r#""type":"#)?;
    line[kind..].strip_prefix(r#""type":"keyframe""#)?;
    let end = line.find(r#","state":"#)?;
    serde_json::from_str(&format!("{}}}", &line[..end])).ok()
}

/// Gives the number of a keyframe line. A journal of an older Tap has only the start, with no number.
fn keyframe_number(head: &Value) -> u64 {
    head["number"].as_u64().unwrap_or(1)
}

/// Gives each line of the journal at `path`.
fn lines_of(path: &Path) -> impl Iterator<Item = String> {
    File::open(path).ok().into_iter().flat_map(|file| BufReader::new(file).lines().map_while(Result::ok))
}

/// Reads the journal at `path`: its events after number `after`. The numbers start again when a journal was continued,
/// so only the lines after the last header count.
pub(super) fn read_after(path: &Path, after: u64) -> Reading {
    let mut reading = Reading::default();
    for line in lines_of(path) {
        if let Some(head) = keyframe_head(&line) {
            if keyframe_number(&head) > 1 {
                reading.keyframes.push(head);
                continue;
            }
        }
        let Ok(mut line) = serde_json::from_str::<Value>(&line) else { continue };
        match line["type"].as_str() {
            Some("header") => reading = Reading { opened: line, ..Reading::default() },
            Some("keyframe") => add_state(&mut reading.state, line["state"].take()),
            Some("lost") => reading.lost += line["count"].as_u64().unwrap_or(0),
            Some("event") if line["n"].as_u64().unwrap_or(0) > after && reading.events.len() < MOST_EVENTS => reading.events.push(line),
            _ => {}
        }
    }
    reading
}

/// Reads the lines of keyframe `number` of the journal at `path`, after its last header.
pub(super) fn read_keyframe(path: &Path, number: u64) -> Vec<Value> {
    let mut found = Vec::new();
    for line in lines_of(path) {
        match keyframe_head(&line) {
            Some(head) if keyframe_number(&head) == number => found.extend(serde_json::from_str::<Value>(&line).ok()),
            Some(_) => {}
            None if serde_json::from_str::<Value>(&line).is_ok_and(|line| line["type"] == "header") => found.clear(),
            None => {}
        }
    }
    found
}
