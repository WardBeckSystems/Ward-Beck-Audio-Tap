// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The CONSOLES database: whole consoles saved under a name, like projects, in the Tap.
//!
//! - GET /api/consoles: the list, newest first: [{name, saved, who?, revision}].
//! - GET /api/consoles?name=<NAME>: one console, as it was saved ({name, saved, who?, revision, console}).
//! - POST /api/consoles {name, console, revision?}: saves (or replaces) it, and gives {name, saved, revision};
//!   {name, delete: true, revision?} removes it.
//!
//! Two editors: `revision` names the saved console that the change was made on; null says that the page knows none.
//! When the console was saved again since then, nothing is written: the answer is 409 {error, newer}, and `newer` is the
//! console as it is now, with who saved it and when, as far as that is known. A request with no `revision` (an older
//! page) replaces the console, as before. A console that is gone has nothing to lose, so a save on it is taken.
//!
//! The revision is a digest of the file and is not in the file: a console that an older Tap saved has one too, and it
//! changes whichever Tap writes. `who` is the client of the request (X-WBS-Client, else the address).
//!
//! Each console is one file, consoles/<NAME>.json beside the log. The console is what the XTM (Ward-Beck XTM console)'s .WBS file holds
//! (every page setting and the Tap's state), so a saved name opens the whole console again.
//!
//! Why: the user asked for it (user, 2026-12-17: after the coffee cup fills, "there is a thank you and ENTER CONSOLE
//! NAME", "this SHALL be a databased console", "something that can be saved under a name", "like a project"; the
//! database is in the Tap).

use serde_json::{json, Map, Value};
use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};
use wbs_plugin::{json_reply, Reply, RouteResult};

/// Held from the look at the saved console to the end of the write. Why: of two saves made on the same revision at the
/// same moment, only one can win. One process serves this route (host/racks.toml), so a lock in the process is enough.
static CHANGING: Mutex<()> = Mutex::new(());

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

/// Gives the revision of a saved console: the 64-bit FNV-1a (Fowler-Noll-Vo) digest of its file, in hexadecimal.
/// Why: it must stay the same in each version of the Tap, which the hasher of the standard library does not promise.
fn revision_of(contents: &[u8]) -> String {
    let digest = contents.iter().fold(0xcbf2_9ce4_8422_2325_u64, |digest, byte| (digest ^ u64::from(*byte)).wrapping_mul(0x0100_0000_01b3));
    format!("{digest:016x}")
}

/// Gives the record in a file with its revision.
fn record_of(contents: &[u8]) -> Result<Map<String, Value>, String> {
    let mut record: Map<String, Value> = serde_json::from_slice(contents).map_err(|error| error.to_string())?;
    record.insert("revision".into(), json!(revision_of(contents)));
    Ok(record)
}

/// Gives the file of a console, or None when there is no such console.
fn read(name: &str) -> Result<Option<Vec<u8>>, String> {
    match std::fs::read(file(name)) {
        Ok(contents) => Ok(Some(contents)),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!("{name}: {error}")),
    }
}

/// Gives the list, newest first. Why only .json files: a save that was cut off leaves its temporary file.
fn list() -> Value {
    let mut records: Vec<Map<String, Value>> = std::fs::read_dir(folder()).into_iter().flatten().flatten()
        .filter(|entry| entry.path().extension().is_some_and(|extension| extension == "json"))
        .filter_map(|entry| record_of(&std::fs::read(entry.path()).ok()?).ok())
        .filter(|record| record.contains_key("saved") && record.get("name").is_some_and(Value::is_string))
        .map(|mut record| {
            record.retain(|field, _| matches!(field.as_str(), "name" | "saved" | "who" | "revision"));
            record
        })
        .collect();
    let saved = |record: &Map<String, Value>| record["saved"].as_u64().unwrap_or(0);
    records.sort_by(|first, second| saved(second).cmp(&saved(first)).then_with(|| first["name"].as_str().cmp(&second["name"].as_str())));
    json!({"consoles": records})
}

/// Answers GET /api/consoles (the list) and GET /api/consoles?name= (one console).
pub(crate) fn get(query: &str) -> Result<Value, String> {
    let want = query.split('&').find_map(|pair| pair.strip_prefix("name=")).map(|encoded| encoded.replace('+', " ").replace("%20", " "));
    let Some(wanted) = want else { return Ok(list()) };
    let name = clean(&wanted).ok_or("name is empty")?;
    let contents = read(&name)?.ok_or_else(|| format!("no console named {name}"))?;
    record_of(&contents).map(Value::Object).map_err(|error| format!("{name}: {error}"))
}

/// Gives the answer that refuses a change made on an older revision, or None when the change can be made.
fn refusal(name: &str, body: &Map<String, Value>) -> Result<Option<Reply>, String> {
    let Some(based_on) = body.get("revision") else { return Ok(None) };
    if !based_on.is_null() && !based_on.is_string() {
        return Err("revision must be a text or null".into());
    }
    let Some(contents) = read(name)? else { return Ok(None) };
    let revision = revision_of(&contents);
    if based_on.as_str() == Some(revision.as_str()) {
        return Ok(None);
    }
    // a file that cannot be read as a console still has a revision, so that it can be replaced on purpose
    let newer = record_of(&contents).map_or_else(|_| json!({"name": name, "revision": revision}), Value::Object);
    let answer = json!({"error": format!("{name} has a newer save than the one this change was made on"), "newer": newer});
    Ok(Some(Reply::Json(409, answer.to_string().into_bytes())))
}

/// Writes the whole file to the disk beside `target`, then puts it in the place of `target`.
/// Why: a crash, a power cut or a full disk at any moment leaves the old console whole.
fn replace(target: &Path, temporary: &Path, contents: &[u8]) -> std::io::Result<()> {
    let written = std::fs::File::create(temporary)
        .and_then(|mut output| output.write_all(contents).and_then(|()| output.sync_all()))
        .and_then(|()| std::fs::rename(temporary, target));
    if written.is_err() {
        let _ = std::fs::remove_file(temporary);
    }
    written?;
    // the new name reaches the disk too; not every file system can do this, and the console is whole without it
    #[cfg(unix)]
    if let Some(folder) = target.parent() {
        let _ = std::fs::File::open(folder).and_then(|folder| folder.sync_all());
    }
    Ok(())
}

/// Answers POST /api/consoles: {name, console} saves, {name, delete: true} removes; `revision` guards both.
pub(crate) fn post(body: &Map<String, Value>) -> RouteResult {
    let name = clean(body.get("name").and_then(Value::as_str).unwrap_or("")).ok_or("name is empty")?;
    let _changing = CHANGING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(refused) = refusal(&name, body)? {
        return Ok(refused);
    }
    if body.get("delete").and_then(Value::as_bool) == Some(true) {
        let _ = std::fs::remove_file(file(&name));
        return Ok(json_reply(&list()));
    }
    let console = body.get("console").filter(|console| console.is_object()).ok_or("console must be an object")?;
    std::fs::create_dir_all(folder()).map_err(|error| error.to_string())?;
    let record = json!({"name": name, "saved": now(), "who": wbs_plugin::rewindle::client().name, "console": console});
    let contents = serde_json::to_vec_pretty(&record).map_err(|error| error.to_string())?;
    replace(&file(&name), &folder().join(format!(".{name}.tmp")), &contents).map_err(|error| format!("{name} was not saved: {error}"))?;
    Ok(json_reply(&json!({"name": name, "saved": record["saved"], "revision": revision_of(&contents)})))
}

/// Takes the passwords out of each saved console that still holds one, and gives the names of those consoles. The file
/// is written again whole, so nothing of the old one stays readable.
///
/// Why: a console that a version before 26.12.31 saved can hold the passwords of the telephone lines, of an MQTT
/// (Message Queuing Telemetry Transport) broker, of SNMP (Simple Network Management Protocol) and of a codec link, and
/// older ones more. A console is made to be opened and shared again (WardBeckSystems/WBSps.ca-Site-building-tools#41).
pub(crate) fn clean_saved_secrets() -> Vec<String> {
    let _changing = CHANGING.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let mut cleaned = Vec::new();
    for entry in std::fs::read_dir(folder()).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.extension().is_none_or(|extension| extension != "json") {
            continue;
        }
        let Some(mut record) = std::fs::read(&path).ok().and_then(|contents| serde_json::from_slice::<Value>(&contents).ok()) else { continue };
        let Some(console) = record.get_mut("console") else { continue };
        if !crate::secrets::clean_console(console) {
            continue;
        }
        let name = path.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
        let Ok(contents) = serde_json::to_vec_pretty(&record) else { continue };
        match replace(&path, &folder().join(format!(".{name}.tmp")), &contents) {
            Ok(()) => cleaned.push(name),
            Err(error) => wbs_log::warn("CONSOLES", &format!("{name}: the passwords in this saved console could not be taken out: {error}")),
        }
    }
    cleaned.sort();
    cleaned
}

/// Cleans the saved consoles at the start, on a thread of its own, and says in the log what it did.
/// Why: the start of the Tap does not wait for the disk, and a person must know that those passwords were in a file.
pub(crate) fn clean_saved_secrets_at_start() {
    wbs_common::spawn_named("consoles-clean", || {
        let cleaned = clean_saved_secrets();
        if !cleaned.is_empty() {
            wbs_log::warn(
                "CONSOLES",
                &format!(
                    "{} saved console(s) held passwords from an older version; the passwords were taken out of the saved files: {}. Change those passwords if a copy of such a console or .WBS file was shared",
                    cleaned.len(),
                    cleaned.join(", ")
                ),
            );
        }
    });
}

#[cfg(test)]
#[path = "consoles_tests.rs"]
mod tests;
