// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The CONSOLES database: whole consoles saved under a name, like projects, in the Tap.
//!
//! - GET /api/consoles: the list, newest first: [{name, saved}].
//! - GET /api/consoles?name=<NAME>: one console, as it was saved ({name, saved, console}).
//! - POST /api/consoles {name, console}: saves (or replaces) it; {name, delete: true} removes it.
//!
//! Each console is one file, consoles/<NAME>.json beside the log. The console is what the XTM (Ward-Beck XTM console)'s .WBS file holds
//! (every page setting and the Tap's state), so a saved name opens the whole console again.
//!
//! Why: the user asked for it (user, 2026-12-17: after the coffee cup fills, "there is a thank you and ENTER CONSOLE
//! NAME", "this SHALL be a databased console", "something that can be saved under a name", "like a project"; the
//! database is in the Tap).

use serde_json::{json, Map, Value};
use std::path::PathBuf;
use std::time::{SystemTime, UNIX_EPOCH};

/// The longest name. Why: the name shows on a dot-matrix screen and in a file name.
pub const NAME_MAXIMUM_CHARACTERS: usize = 24;

/// Gives the folder of the database, beside the log. Why: the Tap keeps its state there.
fn folder() -> PathBuf {
    wbs_log::log_path().parent().map(PathBuf::from).unwrap_or_default().join("consoles")
}

/// Gives the name as it is kept: upper case, letters, digits, space, dash and dot, trimmed; None when nothing is left.
/// Why: the name is the file name and must not leave the folder.
pub fn clean(name: &str) -> Option<String> {
    let cleaned: String = name.trim().to_uppercase().chars().filter(|character| character.is_ascii_alphanumeric() || matches!(character, ' ' | '-' | '.')).take(NAME_MAXIMUM_CHARACTERS).collect();
    let cleaned = cleaned.trim().trim_start_matches('.').to_string();
    (!cleaned.is_empty()).then_some(cleaned)
}

/// Gives the file of a name. Why: one file per console.
fn file(name: &str) -> PathBuf {
    folder().join(format!("{name}.json"))
}

/// Gives the seconds since 1970. Why: `saved` orders the list.
fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|since_epoch| since_epoch.as_secs()).unwrap_or(0)
}

/// Answers GET /api/consoles (the list) and GET /api/consoles?name= (one console).
pub(crate) fn get(query: &str) -> Result<Value, String> {
    let want = query.split('&').find_map(|pair| pair.strip_prefix("name=")).map(|encoded| encoded.replace('+', " ").replace("%20", " "));
    if let Some(wanted) = want {
        let name = clean(&wanted).ok_or("name is empty")?;
        let text = std::fs::read_to_string(file(&name)).map_err(|_| format!("no console named {name}"))?;
        return serde_json::from_str(&text).map_err(|error| format!("{name}: {error}"));
    }
    let mut list: Vec<(u64, String)> = std::fs::read_dir(folder()).into_iter().flatten().flatten()
        .filter_map(|entry| {
            let text = std::fs::read_to_string(entry.path()).ok()?;
            let saved: Value = serde_json::from_str(&text).ok()?;
            Some((saved.get("saved")?.as_u64().unwrap_or(0), saved.get("name")?.as_str()?.to_string()))
        })
        .collect();
    list.sort_by(|first, second| second.0.cmp(&first.0).then(first.1.cmp(&second.1)));
    Ok(json!({"consoles": list.into_iter().map(|(saved_at, name)| json!({"name": name, "saved": saved_at})).collect::<Vec<_>>()}))
}

/// Answers POST /api/consoles: {name, console} saves, {name, delete: true} removes.
pub(crate) fn post(body: &Map<String, Value>) -> Result<Value, String> {
    let name = clean(body.get("name").and_then(Value::as_str).unwrap_or("")).ok_or("name is empty")?;
    if body.get("delete").and_then(Value::as_bool) == Some(true) {
        let _ = std::fs::remove_file(file(&name));
        return get("");
    }
    let console = body.get("console").filter(|console| console.is_object()).ok_or("console must be an object")?;
    std::fs::create_dir_all(folder()).map_err(|error| error.to_string())?;
    let record = json!({"name": name, "saved": now(), "console": console});
    let temporary = folder().join(format!(".{name}.tmp"));
    std::fs::write(&temporary, serde_json::to_vec_pretty(&record).map_err(|error| error.to_string())?).map_err(|error| error.to_string())?;
    std::fs::rename(&temporary, file(&name)).map_err(|error| error.to_string())?;
    Ok(json!({"name": name, "saved": record["saved"]}))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_name_stays_in_the_folder() {
        assert_eq!(clean("  my console/../x "), Some("MY CONSOLE..X".into()));
        assert_eq!(clean("../../etc"), Some("..ETC".trim_start_matches('.').into()));
        assert_eq!(clean(" / "), None);
        assert_eq!(clean(&"A".repeat(40)).unwrap().len(), NAME_MAXIMUM_CHARACTERS);
    }
}
