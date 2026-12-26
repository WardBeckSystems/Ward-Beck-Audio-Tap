// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The sample tracks: the public library Ward-Beck-AI-SHLOCK-jingles, read from its `tracks.json` list and kept in
//! memory as the compressed files (about 40 megabytes), for the PL400 cart players and the PL800 loop players.
//!
//! - Nothing is fetched until a player asks: a page shows the CARTS rack, or a cart or a row already holds a sample.
//! - A new track in the library shows with no code change, at the next start of the Tap.
//! - Nothing is written to the disk, and no file of the user is touched. A player decodes a track when a cart or a row
//!   takes it, so the decoded audio of the whole library (about 630 megabytes) is never in memory at one time.
//! - Each plugin that runs in its own process keeps its own copy.
//! - WBS_SAMPLES_URL names another copy of the library (a test, or a mirror on a network with no internet).
//!
//! Why a separate crate: the cart players and the loop players share the files. Used by: wbs-carts, wbs-loops.

use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::io::Read;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

/// The published library. Why: GitHub Pages publishes each push of the repository here.
pub const DEFAULT_ADDRESS: &str = "https://wardbecksystems.github.io/Ward-Beck-AI-SHLOCK-jingles/";
/// The folder that the sample tracks stand in, in the path of a player. Why: the players show them apart from the
/// files of the user, and the PL800 fills its rows from a folder.
pub const FOLDER: &str = "SHLOCK";
/// The number of files fetched at one time.
const AT_ONE_TIME: usize = 3;
/// The largest file, the largest list and the most tracks that are taken. Why: a wrong list must not fill the memory.
const LARGEST_FILE: u64 = 32 * 1024 * 1024;
const LARGEST_LIST: u64 = 1024 * 1024;
const MOST_TRACKS: usize = 100;

/// One track of the library.
#[derive(Clone, Debug, PartialEq)]
pub struct Track {
    /// The path that a player keeps, `SHLOCK/<file name>`.
    pub path: String,
    /// The title from the list.
    pub name: String,
    /// The address of the file, after the address of the library.
    file: String,
}

#[derive(Default)]
struct Store {
    tracks: Vec<Track>,
    files: HashMap<String, Arc<Vec<u8>>>,
    /// The tracks that did not come, with the reason. A new request tries them again.
    failed: BTreeMap<String, String>,
    /// Why the list did not come.
    list_error: String,
    /// True while `request` works.
    working: bool,
}

/// Gives the one store. Why: all the players of a process share it.
fn store() -> MutexGuard<'static, Store> {
    static STORE: OnceLock<Mutex<Store>> = OnceLock::new();
    STORE.get_or_init(Default::default).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Gives the address of the library, with a slash at the end.
fn address() -> String {
    let mut address = std::env::var("WBS_SAMPLES_URL").unwrap_or_else(|_| DEFAULT_ADDRESS.into());
    if !address.ends_with('/') {
        address.push('/');
    }
    address
}

/// Tells if `path` is the path of a sample track.
pub fn is_sample(path: &str) -> bool {
    path.strip_prefix(FOLDER).is_some_and(|rest| rest.starts_with('/'))
}

/// Gives the tracks of the list, empty before the list came.
pub fn tracks() -> Vec<Track> {
    store().tracks.clone()
}

/// Gives the state for the API (Application Programming Interface): idle, loading, ready or failed, with the counts.
pub fn status() -> Value {
    let store = store();
    let loaded = store.tracks.iter().filter(|track| store.files.contains_key(&track.path)).count();
    let state = if store.working {
        "loading"
    } else if !store.list_error.is_empty() || !store.failed.is_empty() {
        "failed"
    } else if !store.tracks.is_empty() && loaded == store.tracks.len() {
        "ready"
    } else {
        "idle"
    };
    let message = if !store.list_error.is_empty() {
        "The sample tracks cannot be fetched: no internet, or the library is not there. RESCAN tries again.".to_string()
    } else if !store.failed.is_empty() {
        format!("{} sample tracks did not come. RESCAN tries again.", store.failed.len())
    } else {
        String::new()
    };
    let bytes: usize = store.files.values().map(|file| file.len()).sum();
    json!({"state": state, "loaded": loaded, "total": store.tracks.len(), "bytes": bytes, "message": message})
}

/// Decodes the percent escapes of a URL (Uniform Resource Locator) part.
fn unescape(text: &str) -> String {
    let source = text.as_bytes();
    let mut out = Vec::with_capacity(source.len());
    let mut at = 0;
    while at < source.len() {
        let escaped = (source[at] == b'%').then(|| source.get(at + 1..at + 3)).flatten().and_then(|digits| std::str::from_utf8(digits).ok()).and_then(|digits| u8::from_str_radix(digits, 16).ok());
        match escaped {
            Some(value) => {
                out.push(value);
                at += 3;
            }
            None => {
                out.push(source[at]);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Reads `tracks.json`. A track whose file is not a plain path inside the library is left out.
pub fn read_list(text: &str) -> Result<Vec<Track>, String> {
    let list: Value = serde_json::from_str(text).map_err(|error| format!("tracks.json: {error}"))?;
    let entries = list.get("tracks").and_then(Value::as_array).ok_or("tracks.json: no tracks")?;
    let tracks = entries.iter().take(MOST_TRACKS).filter_map(|entry| {
        let file = entry.get("file")?.as_str()?;
        let plain = unescape(file);
        if file.starts_with('/') || plain.contains(':') || plain.contains('\\') || plain.split('/').any(|part| part == "..") {
            return None;
        }
        let file_name = plain.rsplit('/').next().filter(|file_name| !file_name.is_empty())?;
        let name = entry.get("title").and_then(Value::as_str).unwrap_or(file_name).to_string();
        Some(Track { path: format!("{FOLDER}/{file_name}"), name, file: file.to_string() })
    });
    Ok(tracks.collect())
}

/// Gets `file` of the library, at most `largest` bytes, with at most AT_ONE_TIME reads at one time.
fn get(file: &str, largest: u64) -> Result<Vec<u8>, String> {
    static BUSY: Mutex<usize> = Mutex::new(0);
    static FREE: Condvar = Condvar::new();
    let mut busy = BUSY.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    while *busy >= AT_ONE_TIME {
        busy = FREE.wait(busy).unwrap_or_else(|poisoned| poisoned.into_inner());
    }
    *busy += 1;
    drop(busy);
    let read = (|| {
        let agent = ureq::AgentBuilder::new().timeout_connect(Duration::from_secs(10)).timeout(Duration::from_secs(120)).build();
        let response = agent.get(&format!("{}{file}", address())).call().map_err(|error| format!("{file}: {error}"))?;
        let mut body = Vec::new();
        response.into_reader().take(largest + 1).read_to_end(&mut body).map_err(|error| format!("{file}: {error}"))?;
        if body.len() as u64 > largest {
            return Err(format!("{file}: more than {largest} bytes"));
        }
        Ok(body)
    })();
    *BUSY.lock().unwrap_or_else(|poisoned| poisoned.into_inner()) -= 1;
    FREE.notify_one();
    read
}

/// Gives the list, and fetches it one time.
fn list() -> Result<Vec<Track>, String> {
    static ONE_AT_A_TIME: Mutex<()> = Mutex::new(());
    let _turn = ONE_AT_A_TIME.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let known = tracks();
    if !known.is_empty() {
        return Ok(known);
    }
    let read = get("tracks.json", LARGEST_LIST).and_then(|body| read_list(&String::from_utf8_lossy(&body)));
    let mut store = store();
    match &read {
        Ok(tracks) => {
            store.tracks = tracks.clone();
            store.list_error.clear();
        }
        Err(error) => {
            wbs_log::warn("samples", error);
            store.list_error = error.clone();
        }
    }
    read
}

/// Gives the compressed file of the sample at `path`. It waits while the file comes, so call it from a thread of its
/// own, and never with the lock of a player.
pub fn fetch(path: &str) -> Result<Arc<Vec<u8>>, String> {
    static TURNS: OnceLock<Mutex<HashMap<String, Arc<Mutex<()>>>>> = OnceLock::new();
    let turn = TURNS.get_or_init(Default::default).lock().unwrap_or_else(|poisoned| poisoned.into_inner()).entry(path.to_string()).or_default().clone();
    // one read of each file: a second caller waits for the first one
    let _turn = turn.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if let Some(file) = store().files.get(path) {
        return Ok(file.clone());
    }
    let tracks = list()?;
    let track = tracks.iter().find(|track| track.path == path).ok_or_else(|| format!("{path}: not in the sample library"))?;
    let read = get(&track.file, LARGEST_FILE).map(Arc::new);
    let mut store = store();
    match &read {
        Ok(file) => {
            store.files.insert(path.to_string(), file.clone());
            store.failed.remove(path);
        }
        Err(error) => {
            wbs_log::warn("samples", error);
            store.failed.insert(path.to_string(), error.clone());
        }
    }
    read
}

/// Starts to fetch the list and every track that is not in memory, on threads of its own. Returns at once. While a
/// request works, a second one does nothing.
pub fn request() {
    {
        let mut store = store();
        let complete = !store.tracks.is_empty() && store.tracks.iter().all(|track| store.files.contains_key(&track.path));
        if store.working || complete {
            return;
        }
        store.working = true;
        store.failed.clear();
        store.list_error.clear();
    }
    std::thread::spawn(|| {
        if let Ok(tracks) = list() {
            let waiting = Mutex::new(tracks.into_iter());
            std::thread::scope(|scope| {
                for _ in 0..AT_ONE_TIME {
                    scope.spawn(|| loop {
                        let next = waiting.lock().unwrap_or_else(|poisoned| poisoned.into_inner()).next();
                        let Some(track) = next else { break };
                        let _ = fetch(&track.path); // the store keeps the reason of a failure
                    });
                }
            });
        }
        store().working = false;
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_list_gives_paths_and_refuses_a_file_outside_the_library() {
        let tracks = read_list(r#"{"tracks":[{"title":"One","file":"tracks/A%20-%20one.mp3","bytes":1},
            {"title":"Out","file":"../x.mp3"},{"title":"Away","file":"https://elsewhere/x.mp3"},{"title":"Root","file":"/x.mp3"},
            {"title":"Sly","file":"tracks/%2e%2e/x.mp3"}]}"#).unwrap();
        assert_eq!(tracks.len(), 1);
        assert_eq!((tracks[0].path.as_str(), tracks[0].name.as_str()), ("SHLOCK/A - one.mp3", "One"));
        assert!(is_sample(&tracks[0].path) && !is_sample("SHLOCKING/x.mp3") && !is_sample("x.mp3"));
    }
}
