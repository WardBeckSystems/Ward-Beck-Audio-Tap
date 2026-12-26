// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Takes passwords and keys out of what goes into the support zip (GET /api/support.zip).
//!
//! Why a separate file: a support zip is sent to other people, so one place decides what is secret. The rule reads the
//! names, not a list of files, so that a module that is added later is covered too.
//!
//! - A field with a secret name ("password", "token", "stream_key" …) gives "[removed]".
//! - A text gives "[removed]" for the login and the secret query values of a URL (Uniform Resource Locator) and for
//!   `name=value` with a secret name.
//! - Each value that was removed is also removed where it shows again (the log, the report, another file).

use serde_json::Value;
use std::collections::BTreeSet;

/// What shows in the place of a secret. Why: the reader sees that a secret was set.
pub(crate) const REMOVED: &str = "[removed]";

/// A name that holds one of these is secret. Why: the one list of the secret names.
const SECRET_PARTS: [&str; 13] = ["password", "passwd", "passphrase", "secret", "token", "community", "credential", "authorization", "apikey", "privatekey", "streamkey", "accesskey", "psk"];

/// The shortest value that is also removed where it shows again. Why: a shorter one would cut ordinary words apart.
const SHORTEST_REPEATED_VALUE: usize = 4;

/// Tells if a field name or a variable name names a secret. A plain "key" does not: the racks keep a side chain source
/// under that name. Why: the fields and the texts use one rule.
pub(crate) fn is_secret_name(name: &str) -> bool {
    let plain: String = name.chars().filter(char::is_ascii_alphanumeric).collect::<String>().to_ascii_lowercase();
    plain == "pass" || plain == "pwd" || SECRET_PARTS.iter().any(|part| plain.contains(part))
}

/// The secret values that were found. Why: the same value can show again in the log.
#[derive(Default)]
pub(crate) struct Found(BTreeSet<String>);

impl Found {
    /// Keeps one secret value. "public" is the well known default community, not a secret.
    pub(crate) fn add(&mut self, value: &str) {
        if value.len() >= SHORTEST_REPEATED_VALUE && value != "public" && value != REMOVED {
            self.0.insert(value.to_string());
        }
    }

    /// Takes each found value out of a text, the longest first. Why: one value can be a part of another.
    pub(crate) fn remove_from(&self, text: &str) -> String {
        let mut values: Vec<&String> = self.0.iter().collect();
        values.sort_by_key(|value| std::cmp::Reverse(value.len()));
        values.iter().fold(text.to_string(), |clean, value| clean.replace(value.as_str(), REMOVED))
    }

    /// Takes each found value out of each text of a JSON (JavaScript Object Notation) tree.
    pub(crate) fn remove_from_tree(&self, tree: &mut Value) {
        match tree {
            Value::String(text) => *text = self.remove_from(text),
            Value::Array(list) => list.iter_mut().for_each(|item| self.remove_from_tree(item)),
            Value::Object(object) => object.values_mut().for_each(|item| self.remove_from_tree(item)),
            _ => {}
        }
    }
}

/// Takes the secrets out of a JSON tree and keeps their values in `found`. `more_names` are names that are secret in
/// this file only. Why: each settings file and the report go through it.
pub(crate) fn redact_tree(tree: &mut Value, more_names: &[&str], found: &mut Found) {
    match tree {
        Value::String(text) => *text = redact_text(text, found),
        Value::Array(list) => list.iter_mut().for_each(|item| redact_tree(item, more_names, found)),
        Value::Object(object) => {
            for (name, item) in object.iter_mut() {
                if is_secret_name(name) || more_names.contains(&name.as_str()) {
                    hide(item, found);
                } else {
                    redact_tree(item, more_names, found);
                }
            }
        }
        _ => {}
    }
}

/// Hides all that a secret field holds. A switch, an empty text and nothing stay: they hold no secret.
fn hide(value: &mut Value, found: &mut Found) {
    match value {
        Value::Null | Value::Bool(_) => {}
        Value::String(text) if text.is_empty() => {}
        Value::String(text) => {
            found.add(text);
            *value = Value::String(REMOVED.into());
        }
        Value::Array(list) => list.iter_mut().for_each(|item| hide(item, found)),
        Value::Object(object) => object.values_mut().for_each(|item| hide(item, found)),
        Value::Number(_) => *value = Value::String(REMOVED.into()),
    }
}

/// Takes the secrets out of a text: the login of a URL, and the value after a secret name and "=" or ":".
/// Why: a log line or a saved address can hold a password.
pub(crate) fn redact_text(text: &str, found: &mut Found) -> String {
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    // scheme://user:password@host
    for (position, mark) in text.match_indices("://") {
        let start = position + mark.len();
        let end = text[start..].find(|character: char| character.is_whitespace() || "/?#\"'".contains(character)).map_or(text.len(), |length| start + length);
        if let Some(at_sign) = text[start..end].rfind('@') {
            if let Some((_, password)) = text[start..start + at_sign].split_once(':') {
                found.add(password);
            }
            ranges.push((start, start + at_sign));
        }
    }
    // name=value, name: value, "name": "value"
    for (position, mark) in text.match_indices(['=', ':']) {
        let before = text[..position].trim_end_matches([' ', '"', '\'', '\\']);
        let name_start = before.trim_end_matches(|character: char| character.is_ascii_alphanumeric() || character == '_' || character == '-').len();
        let name = &before[name_start..];
        // "key" is secret in the query of a URL only.
        let query_key = name.eq_ignore_ascii_case("key") && before[..name_start].ends_with(['?', '&']);
        if !(is_secret_name(name) || query_key) {
            continue;
        }
        let (mut start, mut end) = value_range(text, position + mark.len());
        if ["bearer", "basic"].iter().any(|scheme| text[start..end].eq_ignore_ascii_case(scheme)) {
            (start, end) = value_range(text, end);
        }
        if start < end && &text[start..end] != REMOVED {
            found.add(&text[start..end]);
            ranges.push((start, end));
        }
    }
    ranges.sort_unstable();
    let mut clean = String::with_capacity(text.len());
    let mut copied = 0;
    for (start, end) in ranges {
        if start >= copied {
            clean.push_str(&text[copied..start]);
            clean.push_str(REMOVED);
        }
        copied = copied.max(end);
    }
    clean.push_str(&text[copied..]);
    clean
}

/// Gives where the value that starts at `from` begins and ends, without its quotes. Why: `redact_text` cuts it out.
fn value_range(text: &str, from: usize) -> (usize, usize) {
    let rest = text[from..].trim_start_matches([' ', '\\']);
    let mut start = text.len() - rest.len();
    let quote = rest.chars().next().filter(|character| matches!(character, '"' | '\''));
    let end = match quote {
        Some(quote) => {
            start += 1;
            text[start..].find([quote, '\n'])
        }
        None => text[start..].find(|character: char| character.is_whitespace() || "&,;\"')}]".contains(character)),
    };
    (start, end.map_or(text.len(), |length| start + length))
}

/// The unit tests of the rule.
#[cfg(test)]
mod tests {
    use super::*;

    /// Checks the secret names, and that ordinary names are not secret.
    #[test]
    fn names() {
        for name in ["password", "obs_password", "passphrase", "token", "WBS_API_TOKEN", "community", "stream_key", "api-key", "Authorization"] {
            assert!(is_secret_name(name), "{name}");
        }
        for name in ["key", "keys", "key_db", "user", "bypass", "host"] {
            assert!(!is_secret_name(name), "{name}");
        }
    }

    /// Checks the logins, the query values and the header lines that a text can hold.
    #[test]
    fn texts() {
        let mut found = Found::default();
        for (text, clean) in [
            ("open https://user:pw-one1@radio.example:8000/live?key=two22&channel=1", "open https://[removed]@radio.example:8000/live?key=[removed]&channel=1"),
            ("srtsink passphrase=three333 latency=120", "srtsink passphrase=[removed] latency=120"),
            ("Authorization: Bearer four4444", "Authorization: Bearer [removed]"),
            (r#"sent {"password": "five 555", "port": 9}"#, r#"sent {"password": "[removed]", "port": 9}"#),
            ("the key: 29df, clock at 12:30", "the key: 29df, clock at 12:30"),
        ] {
            assert_eq!(redact_text(text, &mut found), clean);
        }
        assert_eq!(found.remove_from("again pw-one1 and three333"), "again [removed] and [removed]");
    }
}
