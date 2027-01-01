// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The passwords and tokens in the state files. GET /api/settings leaves them out; POST /api/settings keeps the ones
//! that this Tap has.
//!
//! Why a separate file: a .WBS console file is made to be copied and shared, so a secret must not go into it.
//!
//! - SECRETS lists each secret with the place that it is sent to, so that a restore can put it back.
//! - LEFT_OUT lists the files that hold nothing but secrets: they are not in the console file at all.
//! - A second rule reads the names ("password", "token" …) and the logins in addresses, in every file. It is the rule of
//!   the support zip (wbs_redact). It covers a secret that is not in the list yet; a restore puts such a one
//!   back only when nothing else in the file was changed.
//!
//! A test reads the source of each application: a file that is written for its owner only must be in one of the lists.

use serde_json::{json, Value};
use wbs_redact::{is_secret_name, redact_text, Found, REMOVED};

/// One secret: the state file, the path to the object that holds it ("*": each item of a list), the field, and the
/// fields beside it that name where the secret is sent.
///
/// Why: a kept secret goes back only when the restored file sends it to the same place. A file from another person must
/// not send this Tap's password to their server.
struct Secret {
    file: &'static str,
    holder: &'static [&'static str],
    field: &'static str,
    sent_to: &'static [&'static str],
    /// The application reads the items of the list one after the other as changes of one setting. Why: a second item
    /// could then change where the secret is sent, so it goes back only when there is one.
    changes_in_turn: bool,
}

/// Every secret that an application keeps in its state file.
const SECRETS: &[Secret] = &[
    Secret { file: "x-encode.json", holder: &[], field: "obs_password", sent_to: &["obs"], changes_in_turn: false },
    Secret { file: "x-encode.json", holder: &[], field: "passphrase", sent_to: &["gateway", "routes"], changes_in_turn: false },
    Secret { file: "codec.json", holder: &["links", "*", "tx"], field: "password", sent_to: &["host", "port", "transport", "tls", "mount"], changes_in_turn: false },
    // The community of a version 2c source is under "user". It comes before the password, which asks for the same user.
    Secret { file: "snmp.json", holder: &["sources", "*"], field: "user", sent_to: &["id", "link"], changes_in_turn: false },
    Secret { file: "snmp.json", holder: &["sources", "*"], field: "password", sent_to: &["id", "link", "user"], changes_in_turn: false },
    // The community that this Tap answers to: it is sent nowhere.
    Secret { file: "snmp.json", holder: &[], field: "community", sent_to: &[], changes_in_turn: false },
    Secret { file: "tally_lamps.json", holder: &["*", "mqtt"], field: "password", sent_to: &["host", "port", "username"], changes_in_turn: true },
    Secret { file: "vmix.json", holder: &["link"], field: "token", sent_to: &["base"], changes_in_turn: false },
];

/// The files that hold nothing but secrets. The passwords of the telephone lines are one list, in the order of the lines
/// of telephone.json; without the list, a restore leaves the passwords of this Tap as they are (`telephone_passwords`).
const LEFT_OUT: &[&str] = &["telephone-accounts.json"];

/// Tells if a state file stays out of the console file. Why: see LEFT_OUT.
pub(crate) fn is_left_out(file: &str) -> bool {
    LEFT_OUT.contains(&file)
}

/// Tells if a state file holds a secret, or can hold one. Why: restore writes such a file so that only its owner can read
/// it. A console file that was saved before this rule can hold any of them.
pub(crate) fn holds_secrets(file: &str, state: &Value) -> bool {
    is_left_out(file) || SECRETS.iter().any(|secret| secret.file == file) || without_secrets(file, state) != *state
}

/// Tells if the value of a secret field is set. A switch, an empty text, nothing, and the well known community "public"
/// hold no secret. Why: they stay in the console file, so that a restore gives what was saved.
fn is_set(value: &Value) -> bool {
    match value {
        Value::Null | Value::Bool(_) => false,
        Value::String(text) => !text.is_empty() && text != "public",
        Value::Array(list) => list.iter().any(is_set),
        Value::Object(fields) => fields.values().any(is_set),
        Value::Number(_) => true,
    }
}

/// Takes each secret out of the state of one file. Why: GET /api/settings goes into the .WBS console file.
pub(crate) fn redact(file: &str, state: &mut Value) {
    for secret in SECRETS.iter().filter(|secret| secret.file == file) {
        remove(state, secret.holder, secret.field);
    }
    remove_by_name(state);
}

/// Gives the state of a file as `redact` leaves it.
fn without_secrets(file: &str, state: &Value) -> Value {
    let mut clean = state.clone();
    redact(file, &mut clean);
    clean
}

/// Takes `field` from each object that `path` names, when it is set.
fn remove(value: &mut Value, path: &[&str], field: &str) {
    match path.split_first() {
        None => {
            if let Some(object) = value.as_object_mut().filter(|object| object.get(field).is_some_and(is_set)) {
                object.remove(field);
            }
        }
        Some((&"*", rest)) => value.as_array_mut().into_iter().flatten().for_each(|item| remove(item, rest, field)),
        Some((name, rest)) => {
            if let Some(inner) = value.get_mut(*name) {
                remove(inner, rest, field);
            }
        }
    }
}

/// Takes each field with a secret name from the whole tree, and the logins and keys from its texts. Of a pair {"path": …,
/// "value": …} it takes the value when the path names a secret.
///
/// Why: the next application with a password is covered before anyone adds it to the list.
fn remove_by_name(value: &mut Value) {
    match value {
        Value::String(text) => *text = text_without_secrets(text),
        Value::Array(list) => list.iter_mut().for_each(remove_by_name),
        Value::Object(fields) => {
            let is_pair = ["path", "key"].iter().any(|name| fields.get(*name).and_then(Value::as_str).is_some_and(is_secret_name));
            fields.retain(|name, item| !(is_set(item) && (is_secret_name(name) || is_pair && name == "value")));
            fields.values_mut().for_each(remove_by_name);
        }
        _ => {}
    }
}

/// Takes the secrets out of a saved console (what a .WBS console file holds): each state file of its `tap` section as
/// `redact` leaves it, no file of LEFT_OUT, and no setting of its `browser` section with a secret name. Gives true when
/// something was taken out.
///
/// Why: a console that an older version saved can hold passwords, and it stays in the `consoles` folder
/// (WardBeckSystems/WBSps.ca-Site-building-tools#41).
pub(crate) fn clean_console(console: &mut Value) -> bool {
    let before = console.clone();
    if let Some(files) = console.pointer_mut("/tap/files").and_then(Value::as_object_mut) {
        files.retain(|file, _| !is_left_out(file));
        for (file, state) in files.iter_mut() {
            redact(file, state);
        }
    }
    if let Some(settings) = console.get_mut("browser").and_then(Value::as_object_mut) {
        settings.retain(|name, item| !(is_set(item) && is_secret_name(name)));
    }
    *console != before
}

/// Gives a text without the login of an address and the value after a secret name. Why: the address of a stream can hold a
/// login or a key. The place is left empty, because a mark in it would make the address a bad one.
fn text_without_secrets(text: &str) -> String {
    redact_text(text, &mut Found::default()).replace(&format!("://{REMOVED}@"), "://").replace(REMOVED, "")
}

/// Puts the secrets of the file that is here (`current`) into the file to restore, where the restored file has none and
/// sends it to the same place. A restored file that has its own secret (saved before this rule) keeps it.
///
/// Why: a restore of a .WBS file on the same machine must not lose the passwords.
pub(crate) fn keep(file: &str, restored: &mut Value, current: &Value) {
    // Nothing but the secrets is different: this also covers a secret that is not in the list.
    if *restored == without_secrets(file, current) {
        *restored = current.clone();
        return;
    }
    for secret in SECRETS.iter().filter(|secret| secret.file == file) {
        if !secret.changes_in_turn || holders(restored, secret.holder) == 1 {
            keep_in(restored, current, secret, secret.holder);
        }
    }
    keep_texts(restored, current);
}

/// Counts the objects that `path` names. Why: `Secret::changes_in_turn`.
fn holders(value: &Value, path: &[&str]) -> usize {
    match path.split_first() {
        None => 1,
        Some((&"*", rest)) => value.as_array().into_iter().flatten().map(|item| holders(item, rest)).sum(),
        Some((name, rest)) => value.get(*name).map_or(0, |inner| holders(inner, rest)),
    }
}

/// Puts back the login and the key of each address that is otherwise the one that is here, at the same place in the file.
fn keep_texts(restored: &mut Value, current: &Value) {
    match (restored, current) {
        (Value::String(text), Value::String(here)) => {
            if text != here && *text == text_without_secrets(here) {
                text.clone_from(here);
            }
        }
        (Value::Array(list), Value::Array(here)) => list.iter_mut().zip(here).for_each(|(item, here)| keep_texts(item, here)),
        (Value::Object(fields), Value::Object(here)) => {
            for (name, item) in fields {
                if let Some(here) = here.get(name) {
                    keep_texts(item, here);
                }
            }
        }
        _ => {}
    }
}

/// Gives telephone-accounts.json for a telephone.json to restore: the password of each line that keeps its exchange and
/// its user, and none for the others. `current` is the telephone.json that is here, and `accounts` its passwords.
///
/// Why: the passwords are not in the console file, and the lines take them by their number. A line of another person's
/// file must not give this Tap's password to their exchange.
pub(crate) fn telephone_passwords(restored: &Value, current: &Value, accounts: &Value) -> Value {
    let lines = |state: &Value| state["lines"].as_array().cloned().unwrap_or_default();
    let (new_lines, own_lines) = (lines(restored), lines(current));
    // a line with no plain number could be any line
    let all_have_numbers = new_lines.iter().all(|line| line["line"].is_u64());
    let kept: Vec<Value> = accounts["passwords"].as_array().into_iter().flatten().enumerate().map(|(position, password)| {
        let is_this_line = |line: &&Value| line["line"].as_u64() == Some(position as u64 + 1);
        let same_place = own_lines.iter().find(is_this_line).is_some_and(|own| {
            let mut found = new_lines.iter().filter(is_this_line).peekable();
            found.peek().is_some() && found.all(|line| line["exchange"] == own["exchange"] && line["user"] == own["user"])
        });
        if all_have_numbers && same_place { password.clone() } else { json!("") }
    }).collect();
    json!({"passwords": kept})
}

/// Follows `path` in the restored state and the current state together, then copies the secret when it can.
fn keep_in(restored: &mut Value, current: &Value, secret: &Secret, path: &[&str]) {
    match path.split_first() {
        None => {
            let same_place = secret.sent_to.iter().all(|name| restored.get(*name) == current.get(*name));
            let kept = current.get(secret.field).filter(|_| same_place);
            if let (Some(object), Some(value)) = (restored.as_object_mut(), kept) {
                object.entry(secret.field).or_insert_with(|| value.clone());
            }
        }
        Some((&"*", rest)) => {
            for (position, item) in restored.as_array_mut().into_iter().flatten().enumerate() {
                if let Some(current_item) = current.get(position) {
                    keep_in(item, current_item, secret, rest);
                }
            }
        }
        Some((name, rest)) => {
            if let (Some(inner), Some(current_inner)) = (restored.get_mut(*name), current.get(*name)) {
                keep_in(inner, current_inner, secret, rest);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::{Path, PathBuf};

    /// Checks that no secret of these files stays, and that the same Tap gets each one back.
    #[test]
    fn each_known_file_loses_its_secrets_and_gets_them_back() {
        for (file, state) in [
            ("tally_lamps.json", json!([{"sacn": {"on": true}}, {"mqtt": {"on": true, "host": "broker", "port": 1883, "username": "u", "password": "SECRET-1"}}])),
            ("snmp.json", json!({"transmit": true, "community": "SECRET-2", "sources": [{"id": 1, "link": "a", "user": "SECRET-3", "password": ""}, {"id": 2, "link": "b", "user": "SECRET-4", "password": "SECRET-5"}]})),
            ("codec.json", json!({"links": [{"name": "1", "tx": {"host": "h", "password": "SECRET-6"}, "rx": {"url": "https://me:SECRET-7@radio.example/live?key=SECRET-8&channel=1"}}]})),
            ("x-encode.json", json!({"obs": "ws://a", "obs_password": "SECRET-9", "passphrase": "SECRET-10"})),
            ("vmix.json", json!({"link": {"base": "b", "token": "SECRET-11"}})),
        ] {
            let exported = without_secrets(file, &state);
            assert!(!exported.to_string().contains("SECRET"), "{file}: {exported}");
            let mut same = exported.clone();
            keep(file, &mut same, &state);
            assert_eq!(same, state, "{file}");
            // the file was changed at another place: what is in the list still comes back
            let mut changed = exported.clone();
            let place = if changed.is_array() { &mut changed[0] } else { &mut changed };
            place["another setting"] = json!(1);
            keep(file, &mut changed, &state);
            let count = |value: &Value| value.to_string().matches("SECRET").count();
            assert_eq!(count(&changed), count(&state), "{file}: {changed}");
        }
        let exported = without_secrets("codec.json", &json!({"links": [{"rx": {"url": "https://me:pw@radio.example/live?key=k&channel=1"}}]}));
        assert_eq!(exported["links"][0]["rx"]["url"], "https://radio.example/live?key=&channel=1", "it is still an address");
        assert_eq!(without_secrets("snmp.json", &json!({"community": "public"})), json!({"community": "public"}), "the well known one is not a secret");
    }

    /// Checks that a file from another person does not get the secrets of this Tap for their own server.
    #[test]
    fn a_secret_is_not_sent_to_another_place() {
        let lamps = json!([{"sacn": {}}, {"mqtt": {"host": "broker", "port": 1883, "username": "u", "password": "mine"}}]);
        for theirs in [
            json!([{"sacn": {}}, {"mqtt": {"host": "other", "port": 1883, "username": "u"}}]),
            // the second change would take the password of the first to another broker
            json!([{"sacn": {}}, {"mqtt": {"host": "broker", "port": 1883, "username": "u"}}, {"mqtt": {"host": "other"}}]),
        ] {
            let mut restored = theirs.clone();
            keep("tally_lamps.json", &mut restored, &lamps);
            assert_eq!(restored, theirs);
        }
        let sources = json!({"sources": [{"id": 1, "link": "a", "user": "mine", "password": "mine too"}]});
        let mut restored = json!({"sources": [{"id": 1, "link": "other"}]});
        keep("snmp.json", &mut restored, &sources);
        assert_eq!(restored, json!({"sources": [{"id": 1, "link": "other"}]}));
        let mut restored = json!({"links": [{"rx": {"url": "https://other.example/live?key="}}]});
        keep("codec.json", &mut restored, &json!({"links": [{"rx": {"url": "https://me:pw@radio.example/live?key=k"}}]}));
        assert_eq!(restored["links"][0]["rx"]["url"], "https://other.example/live?key=");
    }

    /// Checks that a secret that nobody put into the list stays out too, by its name.
    #[test]
    fn a_secret_that_is_not_in_the_list_is_found_by_its_name() {
        let state = json!({"cloud": {"address": "a", "stream_key": "SECRET-1", "api-key": "SECRET-2"}, "user_passphrase": "SECRET-3", "password_set": true,
            "changes": [{"path": "cloud/password", "value": "SECRET-4"}, {"path": "level", "value": 5}], "page": "http://me:SECRET-5@camera.example/", "key": "wbs-rack-m466p"});
        let exported = without_secrets("new.json", &state);
        assert_eq!(exported, json!({"cloud": {"address": "a"}, "password_set": true, "changes": [{"path": "cloud/password"}, {"path": "level", "value": 5}],
            "page": "http://camera.example/", "key": "wbs-rack-m466p"}));
        assert!(holds_secrets("new.json", &state) && !holds_secrets("new.json", &exported));
        let mut same = exported.clone();
        keep("new.json", &mut same, &state);
        assert_eq!(same, state);
        let mut other = exported.clone();
        other["cloud"]["address"] = json!("b");
        keep("new.json", &mut other, &state);
        assert!(other["cloud"].get("stream_key").is_none(), "where it is sent is not known");
    }

    /// Checks that the password of a telephone line stays only while the line keeps its exchange and its user.
    #[test]
    fn a_telephone_password_stays_with_its_exchange() {
        let line = |number: Value, exchange: &str, user: &str| json!({"line": number, "exchange": exchange, "user": user});
        let here = json!({"lines": [line(json!(1), "a", "u"), line(json!(2), "b", "v"), line(json!(3), "", "")]});
        let accounts = json!({"passwords": ["one", "two", ""]});
        let passwords = |restored: Value| telephone_passwords(&json!({"lines": restored}), &here, &accounts)["passwords"].clone();
        assert_eq!(passwords(here["lines"].clone()), json!(["one", "two", ""]));
        assert_eq!(passwords(json!([line(json!(1), "other", "u"), line(json!(2), "b", "v")])), json!(["", "two", ""]));
        // the last of two changes would win, and a number that is no plain number could be any line
        assert_eq!(passwords(json!([line(json!(1), "a", "u"), line(json!(1), "other", "u")])), json!(["", "", ""]));
        assert_eq!(passwords(json!([line(json!(1), "a", "u"), line(json!(1.0), "other", "u")])), json!(["", "", ""]));
        assert_eq!(telephone_passwords(&json!({}), &Value::Null, &accounts), json!({"passwords": ["", "", ""]}));
    }

    /// Gives each source file below `folder` that is not a test.
    fn sources(folder: &Path, found: &mut Vec<PathBuf>) {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let (path, name) = (entry.path(), entry.file_name().to_string_lossy().into_owned());
            if path.is_dir() {
                if !["target", "tests", "examples", "node_modules"].contains(&name.as_str()) && !name.starts_with('.') {
                    sources(&path, found);
                }
            } else if name.ends_with(".rs") && !name.ends_with("tests.rs") {
                found.push(path);
            }
        }
    }

    /// Checks that each state file that an application writes for its owner only is in SECRETS or LEFT_OUT.
    ///
    /// Why: such a file holds a secret, and this list is far from the application that adds the next one.
    #[test]
    fn each_private_file_is_known() {
        // files that such a source names and that hold no secret, and sources that write no state file of their own
        const NOT_SECRET: [&str; 1] = ["telephone.json"];
        const NO_STATE_FILE: [&str; 2] = ["utils/common/src/guard.rs", "host/src/instance.rs"];
        let top = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let mut files = Vec::new();
        sources(&top, &mut files);
        let mut known = Vec::new();
        for path in files {
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let code = text.split("#[cfg(test)]").next().unwrap_or_default();
            // this crate writes the files of all the others
            if path.parent().is_some_and(|folder| folder.ends_with("apps/setup/src")) || !["write_private(", "0o600"].iter().any(|mark| code.contains(mark)) {
                continue;
            }
            let names: Vec<&str> = code.split('"').filter(|text| text.len() > ".json".len() && text.ends_with(".json") && !text.contains([' ', '\n']) && !NOT_SECRET.contains(text)).collect();
            assert!(!names.is_empty() || NO_STATE_FILE.iter().any(|known| path.ends_with(known)), "{} writes a private file, and its name was not found", path.display());
            for name in names {
                assert!(is_left_out(name) || SECRETS.iter().any(|secret| secret.file == name), "{name} ({}) is private and not in secrets.rs", path.display());
                known.push(name.to_string());
            }
        }
        for name in ["telephone-accounts.json", "tally_lamps.json", "x-encode.json", "vmix.json"] {
            assert!(known.iter().any(|found| found == name), "{name} was not found: does the test still read the sources?");
        }
    }

    /// Checks that no secret of any file stays after `redact`.
    #[test]
    fn redact_takes_every_secret() {
        let mut state = json!({"links": [{"tx": {"host": "a", "password": "one"}}, {"tx": {"password": "two"}}]});
        redact("codec.json", &mut state);
        assert_eq!(state, json!({"links": [{"tx": {"host": "a"}}, {"tx": {}}]}));
        let mut state = json!({"obs": "ws://a", "obs_password": "one", "passphrase": "two"});
        redact("x-encode.json", &mut state);
        assert_eq!(state, json!({"obs": "ws://a"}));
        let mut state = json!({"link": {"base": "b", "token": "t"}});
        redact("vmix.json", &mut state);
        assert_eq!(state, json!({"link": {"base": "b"}}));
    }

    /// Checks that a secret comes back only for the same destination, and that a secret in the restored file wins.
    #[test]
    fn keep_needs_the_same_destination() {
        let current = json!({"obs": "ws://a", "gateway": "g", "routes": {}, "obs_password": "one", "passphrase": "two"});
        let mut same = json!({"obs": "ws://a", "gateway": "g", "routes": {}});
        keep("x-encode.json", &mut same, &current);
        assert_eq!(same, current);
        let mut other = json!({"obs": "ws://other", "gateway": "g", "routes": {"1": {"primary": "other:1"}}});
        keep("x-encode.json", &mut other, &current);
        assert!(other.get("obs_password").is_none() && other.get("passphrase").is_none());
        let mut own = json!({"link": {"base": "other", "token": "theirs"}});
        keep("vmix.json", &mut own, &json!({"link": {"base": "b", "token": "mine"}}));
        assert_eq!(own["link"]["token"], "theirs");
        let mut list = json!({"sources": [{"id": 1, "link": "l", "user": "u"}, {"id": 2, "link": "moved", "user": "u"}]});
        keep("snmp.json", &mut list, &json!({"sources": [{"id": 1, "link": "l", "user": "u", "password": "p"}, {"id": 2, "link": "l", "user": "u", "password": "q"}]}));
        assert_eq!(list["sources"][0]["password"], "p");
        assert!(list["sources"][1].get("password").is_none());
    }
}
