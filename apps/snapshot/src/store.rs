// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The snapshots, the recall safes and the cue list, and their file: snapshots.json beside the log.
//!
//! Why a separate file: the shape of what is kept and its save and restore are one job.

use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// The highest snapshot number.
pub const HIGHEST_NUMBER: u64 = 999;

/// One stored snapshot.
#[derive(Clone, Debug, Default)]
pub struct Snapshot {
    pub name: String,
    /// the time of the store, in milliseconds since 1970
    pub saved_at: u64,
    /// parameter path → value
    pub values: BTreeMap<String, Value>,
    /// the routed destinations of the router: {"out" | "ins_ch" | "ins_sg" | "ins_pre_eq" | "ins_post": number, "inputs": [flow]}
    pub router: Vec<Value>,
    /// the A and B settings of the equalisers, as GET /api/racks/pairs gives them: rack id → {path, in_use, A, B}.
    /// Empty in a snapshot from before (XTM (Ward-Beck XTM console) issue 445): its recall writes the setting in use.
    pub pairs: BTreeMap<String, Value>,
    /// what the page that stored it keeps of its own (its monitor and meter routes); the Tap does not read it
    pub page: Value,
    /// the parts that a recall of this snapshot writes; empty = all
    pub parts: BTreeSet<String>,
}

/// What a recall never writes, whatever snapshot it is.
#[derive(Clone, Debug, Default)]
pub struct Safe {
    /// whole parts of the console (scope::PARTS)
    pub parts: BTreeSet<String>,
    /// parameter paths, or the start of paths up to a "/" ("faders/3" is all of strip 3)
    pub paths: BTreeSet<String>,
}

impl Safe {
    /// Tells if `path` is under a safe path.
    pub fn holds(&self, path: &str) -> bool {
        self.paths.iter().any(|safe| path == safe || path.strip_prefix(safe.as_str()).is_some_and(|rest| rest.starts_with('/')))
    }
}

/// One step of the cue list.
#[derive(Clone, Debug, PartialEq)]
pub struct Cue {
    pub snapshot: u64,
    pub fade_seconds: f64,
}

/// All that is kept.
#[derive(Clone, Debug, Default)]
pub struct Book {
    pub snapshots: BTreeMap<u64, Snapshot>,
    pub safe: Safe,
    pub cues: Vec<Cue>,
    /// the cue that was fired last (from 0); None before the first GO
    pub cursor: Option<usize>,
}

/// Gives the strings of a JSON (JavaScript Object Notation) list.
pub fn strings(value: &Value) -> BTreeSet<String> {
    value.as_array().into_iter().flatten().filter_map(Value::as_str).map(String::from).collect()
}

/// Gives the cues of a JSON list of {snapshot, fade_seconds}. An entry with no snapshot number is refused.
pub fn cues(value: &Value) -> Result<Vec<Cue>, String> {
    value
        .as_array()
        .ok_or("list: a list of {snapshot, fade_seconds}")?
        .iter()
        .map(|entry| {
            let snapshot = entry["snapshot"].as_u64().ok_or("each cue needs a snapshot number")?;
            Ok(Cue { snapshot, fade_seconds: entry["fade_seconds"].as_f64().unwrap_or(0.0) })
        })
        .collect()
}

/// Gives the values of a snapshot with input 1 picked on each strip of the console whose source it holds without a
/// pick: a snapshot from before the second input of a strip (XTM (Ward-Beck XTM console) #429).
///
/// Why: the source that such a snapshot names is input 1. A recall onto a strip that hears input 2 now must make that
/// source heard.
fn with_the_first_input_picked(mut values: BTreeMap<String, Value>) -> BTreeMap<String, Value> {
    let picks: Vec<String> = values
        .keys()
        .filter_map(|path| path.strip_prefix("faders/")?.strip_suffix("/input"))
        .filter(|strip| !strip.is_empty() && strip.chars().all(|character| character.is_ascii_digit()))
        .map(|strip| format!("faders/{strip}/input_pick"))
        .collect();
    for pick in picks {
        values.entry(pick).or_insert_with(|| json!("1"));
    }
    values
}

impl Book {
    /// Gives the book as JSON, as the file keeps it.
    pub fn json(&self) -> Value {
        let snapshots: Map<String, Value> = self
            .snapshots
            .iter()
            .map(|(number, snapshot)| {
                let mut kept = json!({"name": snapshot.name, "saved_at": snapshot.saved_at, "values": snapshot.values, "router": snapshot.router, "page": snapshot.page, "parts": snapshot.parts});
                // (with no pair the entry is as an older Tap writes it)
                if !snapshot.pairs.is_empty() {
                    kept["pairs"] = json!(snapshot.pairs);
                }
                (number.to_string(), kept)
            })
            .collect();
        json!({
            "snapshots": snapshots,
            "safe": {"parts": self.safe.parts, "paths": self.safe.paths},
            "cues": self.cues.iter().map(|cue| json!({"snapshot": cue.snapshot, "fade_seconds": cue.fade_seconds})).collect::<Vec<_>>(),
            "cursor": self.cursor,
        })
    }

    /// Reads a book from the JSON of the file. What is missing or wrong stays empty.
    pub fn from_json(saved: &Value) -> Book {
        let snapshots = saved["snapshots"]
            .as_object()
            .into_iter()
            .flatten()
            .filter_map(|(number, entry)| {
                let snapshot = Snapshot {
                    name: entry["name"].as_str().unwrap_or("").to_string(),
                    saved_at: entry["saved_at"].as_u64().unwrap_or(0),
                    values: with_the_first_input_picked(entry["values"].as_object().into_iter().flatten().map(|(path, value)| (path.clone(), value.clone())).collect()),
                    router: entry["router"].as_array().cloned().unwrap_or_default(),
                    pairs: entry["pairs"].as_object().into_iter().flatten().map(|(id, pair)| (id.clone(), pair.clone())).collect(),
                    page: entry["page"].clone(),
                    parts: strings(&entry["parts"]),
                };
                Some((number.parse().ok()?, snapshot))
            })
            .collect();
        Book {
            snapshots,
            safe: Safe { parts: strings(&saved["safe"]["parts"]), paths: strings(&saved["safe"]["paths"]) },
            cues: cues(&saved["cues"]).unwrap_or_default(),
            cursor: saved["cursor"].as_u64().map(|cursor| cursor as usize),
        }
    }
}

/// Gives the path of snapshots.json, beside the log. Why: the snapshots stay after a restart.
fn file() -> PathBuf {
    wbs_log::log_path().with_file_name("snapshots.json")
}

/// Writes the book: to a new file first, then in place of the old one, so that a stop cannot leave half a file.
pub fn save(book: &Book) -> Result<(), String> {
    let target = file();
    let fresh = target.with_extension("json.new");
    std::fs::write(&fresh, book.json().to_string()).and_then(|_| std::fs::rename(&fresh, &target)).map_err(|failure| format!("snapshots.json not saved: {failure}"))
}

/// Reads the book from the file; an empty book when there is none.
pub fn restore() -> Book {
    std::fs::read_to_string(file()).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()).map(|saved| Book::from_json(&saved)).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_book_goes_through_its_file_form() {
        let mut book = Book::default();
        let snapshot = Snapshot { name: "OPEN".into(), saved_at: 7, values: [("faders/1/level".to_string(), json!(-6.0))].into(), router: vec![json!({"out": 1, "inputs": ["a"]})], page: json!({"x": 1}), parts: ["faders".to_string()].into(), ..Snapshot::default() };
        book.snapshots.insert(3, snapshot.clone());
        // a snapshot from before has no pairs, and its entry has no such key; one with a pair keeps both settings
        assert!(book.json()["snapshots"]["3"].get("pairs").is_none());
        let pair = json!({"path": "racks/m462b-11", "in_use": "B", "A": {"lf_gain_db": 3.0}, "B": {"lf_gain_db": -2.0}});
        book.snapshots.insert(4, Snapshot { pairs: [("M462B.11".to_string(), pair.clone())].into(), ..snapshot });
        assert_eq!(Book::from_json(&book.json()).snapshots[&4].pairs["M462B.11"], pair);
        book.safe.paths.insert("faders/3".into());
        book.cues = vec![Cue { snapshot: 3, fade_seconds: 2.5 }];
        book.cursor = Some(0);
        assert_eq!(Book::from_json(&book.json()).json(), book.json());
    }

    /// A book from before the second input of a strip: each strip whose source it holds gets input 1 picked. A snapshot
    /// with a pick keeps it, and the sub-groups and the second inputs get none.
    #[test]
    fn an_older_book_picks_the_first_input() {
        let saved = json!({"snapshots": {
            "1": {"name": "OLD", "values": {"faders/3/input": "wbs-mic-a", "faders/3/level": -6.0, "faders/group/1/input": "wbs-mix"}},
            "2": {"name": "NEW", "values": {"faders/3/input": "wbs-mic-a", "faders/3/input_pick": "2", "faders/3/second/input": "wbs-mic-b"}},
        }});
        let book = Book::from_json(&saved);
        let old: Vec<&str> = book.snapshots[&1].values.keys().map(String::as_str).collect();
        assert_eq!(old, ["faders/3/input", "faders/3/input_pick", "faders/3/level", "faders/group/1/input"]);
        assert_eq!(book.snapshots[&1].values["faders/3/input_pick"], json!("1"));
        assert_eq!(book.snapshots[&2].values["faders/3/input_pick"], json!("2"));
        assert_eq!(book.snapshots[&2].values.len(), 3);
    }

    #[test]
    fn a_safe_path_holds_what_is_under_it_and_no_more() {
        let safe = Safe { paths: ["faders/3".to_string()].into(), ..Safe::default() };
        assert!(safe.holds("faders/3/level") && safe.holds("faders/3"));
        assert!(!safe.holds("faders/30/level"));
    }
}
