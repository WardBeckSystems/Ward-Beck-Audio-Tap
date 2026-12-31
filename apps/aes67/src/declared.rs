// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The declared identity of a source (name, microphone, performer) and its lines in the SDP (Session Description
//! Protocol) of a transmitter.
//!
//! Why a separate file: what a person declared is personal data, and one place must say when it goes on the network.
//! control.rs takes the declarations (POST /api/aes67 {"declare": …}); information.rs asks for the lines.
//!
//! The rules:
//! - Nothing is declared by default, and with no declaration the SDP does not change by one byte.
//! - A declaration is a statement. Nothing here signs or verifies it.
//! - A flow names every declared source that feeds it (wbs_plugin::path::upstream_with: racks and mixes), also the
//!   sources that a receiver heard in the SDP of its stream, so that a receive-and-resend keeps them.
//! - The declarations stay in memory only: a restart forgets them, and the console declares again.
//!
//! The lines, at the session level: `a=x-wbs-declared:{"name":…,"microphone":…,"performer":…}`, one for each source.
//! `manifest` (an https address of a C2PA (Coalition for Content Provenance and Authenticity) manifest store) and
//! `manifest_sha256` (the SHA-256 (Secure Hash Algorithm, 256 bit) of that file) may stand beside them.
//! `a=x-wbs-declared-more:<count>` says how many sources are not listed.

use serde_json::{Map, Value};
use std::collections::HashMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The start of the line of one declared source.
pub(crate) const LINE: &str = "a=x-wbs-declared:";
/// The start of the line that counts the sources that are not listed.
pub(crate) const MORE_LINE: &str = "a=x-wbs-declared-more:";
/// The most sources that one SDP lists. Why: an SDP must stay small.
const MAXIMUM_SOURCES: usize = 16;
/// The most characters of a name, a microphone or a performer.
const MAXIMUM_TEXT: usize = 64;
/// The most characters of a manifest address.
const MAXIMUM_ADDRESS: usize = 200;
/// The keys of a declaration, in the order of the line.
const KEYS: [&str; 5] = ["name", "microphone", "performer", "manifest", "manifest_sha256"];

/// One declared source: the keys of `KEYS` that have a value.
pub(crate) type Declaration = Map<String, Value>;

/// Gives the declarations of the MXL (Media eXchange Layer) flows. Why: one table for the whole process.
fn table() -> &'static Mutex<HashMap<String, Declaration>> {
    static TABLE: OnceLock<Mutex<HashMap<String, Declaration>>> = OnceLock::new();
    TABLE.get_or_init(Default::default)
}

/// Gives the clean value of `key`, or None when it is empty or not allowed.
fn clean(key: &str, value: &Value) -> Option<String> {
    let text: String = value.as_str()?.chars().map(|character| if character.is_control() { ' ' } else { character }).collect();
    let text = text.trim();
    let allowed = match key {
        "manifest" => text.starts_with("https://") && text.len() <= MAXIMUM_ADDRESS && !text.contains(' '),
        "manifest_sha256" => text.len() == 64 && text.chars().all(|character| character.is_ascii_hexdigit()),
        _ => !text.is_empty(),
    };
    let maximum = if key == "manifest" { MAXIMUM_ADDRESS } else { MAXIMUM_TEXT };
    allowed.then(|| text.chars().take(maximum).collect())
}

/// Reads one declaration: only the known keys with allowed values. A manifest address and its hash go together.
///
/// Why: the console and the network give declarations; a line must hold nothing else (never a claim of its own that
/// it is verified).
fn read(value: &Value) -> Declaration {
    let mut declaration = Declaration::new();
    for key in KEYS {
        if let Some(text) = clean(key, &value[key]) {
            declaration.insert(key.into(), Value::String(text));
        }
    }
    if !(declaration.contains_key("manifest") && declaration.contains_key("manifest_sha256")) {
        declaration.remove("manifest");
        declaration.remove("manifest_sha256");
    }
    declaration
}

/// Takes `{flow: {name, microphone, performer, manifest, manifest_sha256}}`. An empty object takes the declaration
/// off. A key or a value that is not allowed is an error, and then nothing changes.
pub(crate) fn declare(entries: &Value) -> Result<(), String> {
    let entries = entries.as_object().ok_or("declare: {flow: {name, microphone, performer}}")?;
    let mut changes = Vec::new();
    for (flow, entry) in entries {
        let object = entry.as_object().ok_or("declare: each flow takes an object")?;
        let declaration = read(entry);
        if let Some(key) = object.keys().find(|key| !declaration.contains_key(*key) && object[*key] != "") {
            return Err(format!("declare: {key} is not a known key, or its value is not allowed"));
        }
        changes.push((flow.clone(), declaration));
    }
    let mut declarations = table().lock().unwrap();
    for (flow, declaration) in changes {
        if declaration.is_empty() { declarations.remove(&flow); } else { declarations.insert(flow, declaration); }
    }
    Ok(())
}

/// What the receivers heard: for each flow of a receiver, its declarations and the count of those not listed.
type Heard = HashMap<String, (Vec<Declaration>, u64)>;

/// Reads what the receivers heard from their status (services::receivers().receivers_status()).
fn heard_in(status: &Value) -> Heard {
    let mut heard = Heard::new();
    for slot in status.as_object().into_iter().flat_map(|slots| slots.values()) {
        let declarations: Vec<Declaration> = slot["point"]["declared"].as_array().into_iter().flatten().map(read).filter(|declaration| !declaration.is_empty()).collect();
        if declarations.is_empty() {
            continue;
        }
        let more = slot["point"]["declared_more"].as_u64().unwrap_or(0);
        for flow in ["flow_id", "fold_flow_id"].iter().filter_map(|key| slot[*key].as_str()) {
            heard.insert(flow.to_string(), (declarations.clone(), more));
        }
    }
    heard
}

/// Gives what the receivers heard, asked again when it is more than 2 s old.
///
/// Why: each transmitter asks, and the receivers can run in another process of the Tap.
fn heard_now() -> Heard {
    static ASKED: Mutex<Option<(Instant, Heard)>> = Mutex::new(None);
    let mut asked = ASKED.lock().unwrap();
    if let Some((_, heard)) = asked.as_ref().filter(|(at, _)| at.elapsed() < Duration::from_secs(2)) {
        return heard.clone();
    }
    let heard = heard_in(&wbs_plugin::services::receivers().receivers_status());
    *asked = Some((Instant::now(), heard.clone()));
    heard
}

/// Writes the lines of every declared source on `flows`: each source one time, in the order of `flows`.
fn lines_on(flows: &[String], declared: &HashMap<String, Declaration>, heard: &Heard) -> String {
    let mut sources: Vec<&Declaration> = Vec::new();
    let mut not_heard = 0;
    for flow in flows {
        let (received, more) = heard.get(flow).map(|(received, more)| (received.as_slice(), *more)).unwrap_or_default();
        not_heard = not_heard.max(more);
        for declaration in declared.get(flow).into_iter().chain(received) {
            if !sources.contains(&declaration) {
                sources.push(declaration);
            }
        }
    }
    let mut lines: String = sources.iter().take(MAXIMUM_SOURCES).map(|declaration| format!("{LINE}{}\r\n", Value::Object((*declaration).clone()))).collect();
    let more = sources.len().saturating_sub(MAXIMUM_SOURCES) as u64 + not_heard;
    if more > 0 {
        lines.push_str(&format!("{MORE_LINE}{more}\r\n"));
    }
    lines
}

/// Gives the lines for the flow of a transmitter. `upstream` gives every flow on its path; it is not asked when
/// nothing is declared and nothing was heard.
pub(crate) fn lines(flow: &str, upstream: impl Fn(&str) -> Vec<String>) -> String {
    let heard = heard_now();
    let declared = table().lock().unwrap().clone();
    if declared.is_empty() && heard.is_empty() {
        return String::new();
    }
    lines_on(&upstream(flow), &declared, &heard)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn flows(names: &[&str]) -> Vec<String> {
        names.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn a_mix_lists_every_declared_source_and_each_one_time() {
        let declared = HashMap::from([
            ("one".to_string(), read(&json!({"name": "Test Person One", "microphone": "Test Microphone"}))),
            ("two".to_string(), read(&json!({"performer": "Test\r\nPerformer"}))),
        ]);
        let heard = heard_in(&json!({"rx1": {"flow_id": "wbs-rx1", "point": {"declared": [{"name": "Test Person One", "microphone": "Test Microphone", "verification": "verified"}, {"name": "Test Guest"}], "declared_more": 2}}, "rx2": {"flow_id": "wbs-rx2", "point": null}}));
        let text = lines_on(&flows(&["mix", "one", "silent", "two", "wbs-rx1"]), &declared, &heard);
        assert_eq!(
            text,
            "a=x-wbs-declared:{\"name\":\"Test Person One\",\"microphone\":\"Test Microphone\"}\r\n\
             a=x-wbs-declared:{\"performer\":\"Test  Performer\"}\r\n\
             a=x-wbs-declared:{\"name\":\"Test Guest\"}\r\n\
             a=x-wbs-declared-more:2\r\n"
        );
        assert_eq!(lines_on(&flows(&["silent"]), &declared, &heard), "");
    }

    #[test]
    fn a_long_list_says_how_many_are_left_out() {
        let names: Vec<String> = (0..20).map(|number| format!("flow {number}")).collect();
        let declared = names.iter().map(|flow| (flow.clone(), read(&json!({"name": flow})))).collect();
        let text = lines_on(&names, &declared, &Heard::new());
        assert_eq!(text.matches(LINE).count(), MAXIMUM_SOURCES);
        assert!(text.ends_with("a=x-wbs-declared-more:4\r\n"), "{text}");
    }

    #[test]
    fn declare_refuses_what_it_does_not_know_and_an_empty_object_takes_it_off() {
        let flow = "declared-test-flow";
        assert!(declare(&json!({flow: {"verified": true}})).is_err());
        assert!(declare(&json!({flow: {"manifest": "http://example.invalid/m.c2pa", "manifest_sha256": "a".repeat(64)}})).is_err());
        assert!(declare(&json!({flow: {"manifest": "https://example.invalid/m.c2pa"}})).is_err(), "no hash");
        assert!(table().lock().unwrap().get(flow).is_none());
        declare(&json!({flow: {"name": "Test Person", "manifest": "https://example.invalid/m.c2pa", "manifest_sha256": "a".repeat(64)}})).unwrap();
        assert_eq!(table().lock().unwrap()[flow].len(), 3);
        declare(&json!({flow: {}})).unwrap();
        assert!(table().lock().unwrap().get(flow).is_none());
    }
}
