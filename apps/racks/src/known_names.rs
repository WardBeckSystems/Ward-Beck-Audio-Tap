// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The last names of the flows that the Tap saw, kept in `flow-names.json` beside the log (XTM (Ward-Beck XTM console)
//! issue WardBeckSystems/XTM.WBSps.ca#444).
//!
//! Why: a module keeps only the id of its source. When the source is away after a restart of the Tap, no list has
//! its name, and a picker could show only `SOURCE GONE`. `GET /api/racks/flows` gives the kept names of the flows
//! that are not in the list now, as `away`: `[{"id": "d72362ef-…", "label": "STUDIO B"}]`.
//!
//! - The last `NAMES_MAXIMUM` names are kept; the name that was seen longest ago leaves first.
//! - The file is written only when a name is new or changed, never at each look.
//! - Nothing here changes a pick or opens a flow.

use serde_json::{json, Value};
use std::sync::Mutex;

/// How many names are kept. Why: flows with a new id at each start (a program that sends sound) must not fill the file.
pub const NAMES_MAXIMUM: usize = 500;

/// The names in the order of the last look: the name seen longest ago is first.
#[derive(Default, Debug, PartialEq)]
pub struct KnownNames {
    names: Vec<(String, String)>,
}

impl KnownNames {
    /// Reads the content of `flow-names.json`. A damaged file gives no names.
    pub fn restored(saved: &Value) -> KnownNames {
        let names = saved["names"].as_array().into_iter().flatten().filter_map(|entry| Some((entry["id"].as_str()?.to_string(), entry["label"].as_str()?.to_string()))).take(NAMES_MAXIMUM).collect();
        KnownNames { names }
    }

    /// Gives the content of the file.
    pub fn saved(&self) -> Value {
        json!({"names": self.names.iter().map(|(id, label)| json!({"id": id, "label": label})).collect::<Vec<_>>()})
    }

    /// Notes the flows that are in the list now (id and label). True: a name is new or changed, so the file must be
    /// written. A label that is empty or the id itself is no name.
    pub fn note(&mut self, present: &[(String, String)]) -> bool {
        let mut changed = false;
        for (id, label) in present {
            if label.is_empty() || label == id {
                continue;
            }
            match self.names.iter().position(|(known, _)| known == id) {
                Some(place) if self.names[place].1 == *label => {}
                Some(place) => {
                    self.names.remove(place);
                    self.names.push((id.clone(), label.clone()));
                    changed = true;
                }
                None => {
                    self.names.push((id.clone(), label.clone()));
                    changed = true;
                }
            }
        }
        if self.names.len() > NAMES_MAXIMUM {
            // the flows that are present now are never dropped before the ones that are away
            let over = self.names.len() - NAMES_MAXIMUM;
            let mut dropped = 0;
            self.names.retain(|(id, _)| dropped >= over || present.iter().any(|(here, _)| here == id) || { dropped += 1; false });
            self.names.truncate(NAMES_MAXIMUM);
        }
        changed
    }

    /// Gives the kept names of the flows that are not in the list now.
    pub fn away(&self, present: &[(String, String)]) -> Vec<Value> {
        self.names.iter().filter(|(id, _)| !present.iter().any(|(here, _)| here == id)).map(|(id, label)| json!({"id": id, "label": label})).collect()
    }
}

/// `flow-names.json` beside the log.
fn path() -> std::path::PathBuf {
    wbs_log::log_path().with_file_name("flow-names.json")
}

/// The names of this process, read from the file at the first use.
static NAMES: Mutex<Option<KnownNames>> = Mutex::new(None);

/// Notes the flows of the list of now, writes the file when a name changed, and gives `away`.
///
/// Why: `flows()` calls it with each list that it gives, so the names are current with no thread of their own.
pub fn away_of(flows: &[Value]) -> Vec<Value> {
    let present: Vec<(String, String)> = flows.iter().map(|flow| (flow["id"].as_str().unwrap_or_default().to_string(), flow["label"].as_str().unwrap_or_default().to_string())).collect();
    let mut guard = NAMES.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let names = guard.get_or_insert_with(|| {
        let saved = std::fs::read_to_string(path()).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()).unwrap_or(Value::Null);
        KnownNames::restored(&saved)
    });
    if names.note(&present) && std::fs::write(path(), names.saved().to_string()).is_err() {
        wbs_log::warn("racks", "flow-names.json could not be written");
    }
    names.away(&present)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn flow(id: &str, label: &str) -> (String, String) {
        (id.to_string(), label.to_string())
    }

    /// A flow goes and returns: its name is in `away` only while it is gone, and the file is written only on a change.
    #[test]
    fn a_flow_goes_and_returns() {
        let mut names = KnownNames::default();
        let both = [flow("wbs-rx3", "RX 3"), flow("d72362ef", "STUDIO B")];
        assert!(names.note(&both), "new names are written");
        assert!(!names.note(&both), "the same list writes nothing");
        assert!(names.away(&both).is_empty());
        let one = [flow("wbs-rx3", "RX 3")];
        assert!(!names.note(&one), "a flow that goes changes no name");
        assert_eq!(names.away(&one), vec![json!({"id": "d72362ef", "label": "STUDIO B"})]);
        assert!(names.away(&both).is_empty(), "it returned");
        // a new name of the same flow is kept; an empty label or the id itself is no name
        assert!(names.note(&[flow("d72362ef", "STUDIO C")]));
        assert!(!names.note(&[flow("d72362ef", ""), flow("wbs-raw", "wbs-raw")]));
        assert_eq!(names.away(&[]), vec![json!({"id": "wbs-rx3", "label": "RX 3"}), json!({"id": "d72362ef", "label": "STUDIO C"})]);
    }

    /// A restart: the names come back from the file. A damaged file gives none.
    #[test]
    fn a_restart_keeps_the_names() {
        let mut names = KnownNames::default();
        names.note(&[flow("d72362ef", "STUDIO B")]);
        let again = KnownNames::restored(&names.saved());
        assert_eq!(again, names);
        assert_eq!(again.away(&[]), vec![json!({"id": "d72362ef", "label": "STUDIO B"})]);
        assert_eq!(KnownNames::restored(&json!("damaged")), KnownNames::default());
        assert_eq!(KnownNames::restored(&json!({"names": [{"id": 7}, {"id": "ok", "label": "OK"}]})).away(&[]).len(), 1);
    }

    /// The limit: the name seen longest ago leaves first, and a flow that is present now stays.
    #[test]
    fn the_limit_drops_the_oldest_name_that_is_away() {
        let mut names = KnownNames::default();
        names.note(&[flow("present-old", "PRESENT")]);
        for number in 0..NAMES_MAXIMUM {
            names.note(&[flow("present-old", "PRESENT"), flow(&format!("gone-{number}"), &format!("GONE {number}"))]);
        }
        let away = names.away(&[flow("present-old", "PRESENT")]);
        assert_eq!(away.len(), NAMES_MAXIMUM - 1);
        assert_eq!(away[0]["id"], "gone-1", "gone-0 was seen longest ago and left");
        assert_eq!(names.saved()["names"].as_array().map(Vec::len), Some(NAMES_MAXIMUM));
        assert!(names.away(&[]).iter().any(|entry| entry["id"] == "present-old"), "the flow that is present stayed");
    }
}
