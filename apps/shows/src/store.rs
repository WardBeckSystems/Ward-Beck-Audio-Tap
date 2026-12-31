// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The shows in two files beside the log.
//!
//! Why a separate file: the store is one job, apart from the rules in lib.rs.
//! - shows.json keeps the list of shows. It is a part of the console file (.WBS), as every `*.json` beside the log.
//! - shows.on-air keeps the state of each show, by its id. Its name does not end in `.json`, so it stays out of the
//!   console file: a console file that is loaded never puts a show ON AIR. After a load, a show with the same id
//!   keeps its state, and any other show is OFF AIR.
//!
//! Both survive a restart of the Tap: a Tap that starts again during a show is still ON AIR.

use crate::{OnAirState, Show, Shows};
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

/// Gives the path of shows.json: the WBS_SHOWS_FILE environment variable, else shows.json beside the log.
fn list_path() -> PathBuf {
    std::env::var("WBS_SHOWS_FILE").map(Into::into).unwrap_or_else(|_| wbs_log::log_path().with_file_name("shows.json"))
}

/// Gives the path of the state file that belongs to a list file.
fn states_path(list: &Path) -> PathBuf {
    list.with_extension("on-air")
}

/// Writes a file: a new file first, then in the place of the old one. Why: a crash must not leave half a file.
fn write_whole(path: &Path, text: &str) -> std::io::Result<()> {
    let new_file = path.with_extension(format!("{}.new", path.extension().and_then(|extension| extension.to_str()).unwrap_or("file")));
    std::fs::write(&new_file, text)?;
    std::fs::rename(&new_file, path)
}

/// Gives the text of shows.json.
fn list_text(shows: &Shows) -> String {
    let list: Vec<Value> = shows
        .shows
        .iter()
        .map(|show| json!({"slot": show.slot, "id": show.id, "label": show.label, "sport": show.sport, "venue": show.venue, "banks": show.banks, "first_bank": show.first_bank}))
        .collect();
    json!({"shows": list, "ended": shows.ended}).to_string()
}

/// Gives the text of shows.on-air: the state and its time, for each show that is not OFF AIR.
fn states_text(shows: &Shows) -> String {
    let states: Map<String, Value> = shows
        .shows
        .iter()
        .filter(|show| show.state != OnAirState::OffAir)
        .map(|show| (show.id.clone(), json!({"state": show.state.word(), "since": show.since})))
        .collect();
    Value::Object(states).to_string()
}

/// Reads the shows from the two texts. None: the list is damaged.
///
/// Why: a show takes its state from the state file only when its id is there. A slot that is out of range or taken
/// twice makes the show leave, so that the parameters always read one show for each slot.
fn parsed(list: &str, states: &str) -> Option<Shows> {
    let saved: Value = serde_json::from_str(list).ok()?;
    let saved_shows = saved.get("shows")?.as_array()?;
    let states: Value = serde_json::from_str(states).unwrap_or(Value::Null);
    let mut shows = Shows { known: true, revision: 1, ..Shows::default() };
    for saved_show in saved_shows {
        let Some(id) = saved_show["id"].as_str().filter(|id| !id.is_empty()) else { continue };
        let slot = saved_show["slot"].as_u64().unwrap_or(0) as usize;
        if !(1..=crate::SLOTS).contains(&slot) || shows.shows.iter().any(|show| show.slot == slot || show.id == id) {
            continue;
        }
        let text = |key: &str| saved_show[key].as_str().unwrap_or_default().to_string();
        shows.shows.push(Show {
            slot,
            id: id.to_string(),
            label: text("label"),
            sport: text("sport"),
            venue: text("venue"),
            banks: saved_show["banks"].as_u64().filter(|banks| (1..=crate::CONSOLE_BANKS as u64).contains(banks)).unwrap_or(3) as u32,
            first_bank: saved_show["first_bank"].as_u64().map(|first| first as u32),
            state: states[id]["state"].as_str().and_then(OnAirState::parse).unwrap_or_default(),
            since: states[id]["since"].as_u64().unwrap_or(0),
        });
    }
    shows.ended = saved["ended"].as_array().into_iter().flatten().filter_map(|id| id.as_str().map(str::to_string)).collect();
    Some(shows)
}

/// Writes both files. A failed write gives a warning in the log.
pub(crate) fn save(shows: &Shows) {
    save_to(&list_path(), shows);
}

fn save_to(list: &Path, shows: &Shows) {
    for (path, text) in [(list.to_path_buf(), list_text(shows)), (states_path(list), states_text(shows))] {
        if let Err(error) = write_whole(&path, &text) {
            wbs_log::warn("shows", &format!("not saved ({}): {error}", path.display()));
        }
    }
}

/// Reads both files. With no list, no show is known. A damaged list is kept beside as shows.json.damaged, and no
/// show is known.
pub(crate) fn load() -> Shows {
    load_from(&list_path())
}

fn load_from(list: &Path) -> Shows {
    let Ok(list_text) = std::fs::read_to_string(list) else { return Shows::default() };
    let states_text = std::fs::read_to_string(states_path(list)).unwrap_or_default();
    match parsed(&list_text, &states_text) {
        Some(shows) => shows,
        None => {
            wbs_log::warn("shows", &format!("{} is damaged: kept beside as .damaged, no show is known", list.display()));
            let _ = std::fs::rename(list, list.with_extension("json.damaged"));
            Shows::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::{declared, object_of};

    fn folder(name: &str) -> PathBuf {
        let folder = std::env::temp_dir().join(format!("wbs-shows-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        folder
    }

    /// The states survive a restart: what was saved is read back, with the states and their times.
    #[test]
    fn survives_a_restart() {
        let list = folder("restart").join("shows.json");
        let mut shows = declared(&[("one", "arena"), ("two", "studio"), ("three", "arena")]);
        shows.set_state(&object_of(json!({"id": "one", "state": "on_air"})), 77).unwrap();
        shows.set_state(&object_of(json!({"id": "two", "state": "rehearse"})), 78).unwrap();
        shows.end(&object_of(json!({"id": "three"}))).unwrap();
        save_to(&list, &shows);
        let back = load_from(&list);
        assert_eq!(back.shows, shows.shows);
        assert_eq!((back.ended.clone(), back.known), (vec!["three".to_string()], true));
        assert_eq!(back.json()["console"], "on_air");
        assert!(!std::fs::read_to_string(&list).unwrap().contains("on_air"), "the list holds no state: the console file cannot put a show on air");
    }

    /// A console file (.WBS) replaces the list only: a show with the same id keeps its state, any other is OFF AIR.
    #[test]
    fn a_loaded_console_file_keeps_the_state_by_id() {
        let list = folder("console-file").join("shows.json");
        let mut shows = declared(&[("one", "arena"), ("two", "studio")]);
        shows.set_state(&object_of(json!({"id": "one", "state": "on_air"})), 5).unwrap();
        shows.set_state(&object_of(json!({"id": "two", "state": "on_air"})), 5).unwrap();
        save_to(&list, &shows);
        let from_console_file = declared(&[("one", "stadium"), ("other", "studio")]);
        std::fs::write(&list, list_text(&from_console_file)).unwrap();
        let back = load_from(&list);
        assert_eq!(back.shows.iter().map(|show| (show.id.as_str(), show.venue.as_str(), show.state)).collect::<Vec<_>>(), [("one", "stadium", OnAirState::OnAir), ("other", "studio", OnAirState::OffAir)]);
    }

    /// No file: nothing is known. A damaged list: nothing is known, and the file is kept beside. A damaged state
    /// file: every show is OFF AIR.
    #[test]
    fn missing_and_damaged_files() {
        let list = folder("damaged").join("shows.json");
        assert_eq!(load_from(&list), Shows::default());
        std::fs::write(&list, "{ not json").unwrap();
        assert!(!load_from(&list).known);
        assert!(list.with_extension("json.damaged").exists() && !list.exists());
        let mut shows = declared(&[("one", "arena")]);
        shows.set_state(&object_of(json!({"id": "one", "state": "on_air"})), 5).unwrap();
        save_to(&list, &shows);
        std::fs::write(states_path(&list), "][").unwrap();
        let back = load_from(&list);
        assert_eq!((back.known, back.shows[0].state), (true, OnAirState::OffAir));
        // two shows in one slot, and a slot out of range, leave
        let text = r#"{"shows": [{"slot": 1, "id": "a"}, {"slot": 1, "id": "b"}, {"slot": 99, "id": "c"}, {"slot": 2, "id": ""}]}"#;
        assert_eq!(parsed(text, "").unwrap().shows.iter().map(|show| show.id.as_str()).collect::<Vec<_>>(), ["a"]);
    }
}
