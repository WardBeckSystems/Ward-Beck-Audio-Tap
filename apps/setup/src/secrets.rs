// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The passwords and tokens in the state files. GET /api/settings leaves them out; POST /api/settings keeps the ones
//! that this Tap has.
//!
//! Why a separate file: a .WBS console file is made to be copied and shared, so a secret must not go into it. The one
//! list of the secrets is here.

use serde_json::Value;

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
}

/// Every secret that an application keeps in its state file.
const SECRETS: &[Secret] = &[
    Secret { file: "x-encode.json", holder: &[], field: "obs_password", sent_to: &["obs"] },
    Secret { file: "x-encode.json", holder: &[], field: "passphrase", sent_to: &["gateway", "routes"] },
    Secret { file: "codec.json", holder: &["links", "*", "tx"], field: "password", sent_to: &["host", "port", "transport", "tls", "mount"] },
    Secret { file: "snmp.json", holder: &["sources", "*"], field: "password", sent_to: &["id", "link", "user"] },
    Secret { file: "vmix.json", holder: &["link"], field: "token", sent_to: &["base"] },
];

/// Tells if a state file can hold a secret. Why: restore writes such a file so that only its owner can read it.
pub(crate) fn holds_secrets(file: &str) -> bool {
    SECRETS.iter().any(|secret| secret.file == file)
}

/// Takes each secret out of the state of one file. Why: GET /api/settings goes into the .WBS console file.
pub(crate) fn redact(file: &str, state: &mut Value) {
    for secret in SECRETS.iter().filter(|secret| secret.file == file) {
        remove(state, secret.holder, secret.field);
    }
}

/// Takes `field` from each object that `path` names.
fn remove(value: &mut Value, path: &[&str], field: &str) {
    match path.split_first() {
        None => {
            if let Some(object) = value.as_object_mut() {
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

/// Puts the secrets of the file that is here (`current`) into the file to restore, where the restored file has none and
/// sends it to the same place. A restored file that has its own secret (saved before this rule) keeps it.
///
/// Why: a restore of a .WBS file on the same machine must not lose the passwords.
pub(crate) fn keep(file: &str, restored: &mut Value, current: &Value) {
    for secret in SECRETS.iter().filter(|secret| secret.file == file) {
        keep_in(restored, current, secret, secret.holder);
    }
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
    use serde_json::json;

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
