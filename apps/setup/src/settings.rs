// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The saved state of the whole Tap: each app's <name>.json beside the log (router, faders, coms, carts, stage,
//! racks …), read in one request and written back from one.
//!
//! Why a separate file: the save and the restore of the state files are one job. plugin.rs gives them at
//! /api/settings.

use crate::secrets;
use serde_json::{json, Map, Value};
use std::path::PathBuf;

/// Gives the folder where the apps keep their state: beside the log. Why: `settings` and `restore` use it.
fn folder() -> PathBuf {
    wbs_log::log_path().parent().map(PathBuf::from).unwrap_or_default()
}

/// Tells if a name is a state file name: <app>.json, with only letters, digits, dashes and underscores.
/// Why: a restore must not write outside the folder.
fn is_state_file_name(name: &str) -> bool {
    name.strip_suffix(".json").is_some_and(|stem| !stem.is_empty() && stem.chars().all(|character| character.is_ascii_alphanumeric() || character == '-' || character == '_'))
}

/// Gives the saved state of each app: { "files": { "router.json": {…}, … } }.
/// The passwords and tokens stay out (secrets.rs).
/// Why: GET /api/settings gives it for the .WBS console file of the XTM (Ward-Beck XTM console).
pub(crate) fn settings() -> Value {
    let mut files = Map::new();
    if let Ok(entries) = std::fs::read_dir(folder()) {
        let mut names: Vec<String> = entries.flatten().filter_map(|entry| entry.file_name().into_string().ok()).filter(|name| is_state_file_name(name)).collect();
        names.sort();
        for name in names {
            if secrets::is_left_out(&name) {
                continue;
            }
            if let Some(mut state) = read(&name) {
                secrets::redact(&name, &mut state);
                files.insert(name, state);
            }
        }
    }
    json!({"dir": folder().display().to_string(), "files": files})
}

/// Reads one state file; None when there is none or it is not JSON (JavaScript Object Notation).
fn read(name: &str) -> Option<Value> {
    std::fs::read_to_string(folder().join(name)).ok().and_then(|text| serde_json::from_str(&text).ok())
}

/// The passwords of the telephone lines, which the console file does not hold (secrets.rs).
const TELEPHONE_ACCOUNTS: &str = "telephone-accounts.json";

/// Takes the password from each telephone line that the restored telephone.json sends to another exchange or user.
///
/// Why: before telephone.json is written, so that a stop between the two leaves no line with a password of another place.
fn keep_telephone_passwords(restored: &Value, current: &Value) -> Result<(), String> {
    let Some(accounts) = read(TELEPHONE_ACCOUNTS) else { return Ok(()) };
    let passwords = secrets::telephone_passwords(restored, current, &accounts);
    if passwords == accounts {
        return Ok(());
    }
    wbs_common::guard::write_private(&folder().join(TELEPHONE_ACCOUNTS), &passwords.to_string()).map_err(|error| format!("{TELEPHONE_ACCOUNTS}: {error}"))
}

/// Writes the files back, then starts the Tap again (its own process image, the same arguments), so that each app
/// loads them. `restart: false` skips the restart.
///
/// Why: POST /api/settings restores a .WBS console file.
pub(crate) fn restore(body: &Map<String, Value>) -> Result<Value, String> {
    let files = body.get("files").and_then(Value::as_object).ok_or("files: { \"<app>.json\": {…} }")?;
    let mut wrote = Vec::new();
    for (name, state) in files {
        if !is_state_file_name(name) {
            return Err(format!("{name}: not a state file name"));
        }
        let path = folder().join(name);
        let mut state = state.clone();
        let current = read(name);
        if name == "telephone.json" && !files.contains_key(TELEPHONE_ACCOUNTS) {
            keep_telephone_passwords(&state, current.as_ref().unwrap_or(&Value::Null))?;
        }
        if let Some(current) = current {
            secrets::keep(name, &mut state, &current);
        }
        let text = serde_json::to_string_pretty(&state).map_err(|error| error.to_string())?;
        let written = if secrets::holds_secrets(name, &state) { wbs_common::guard::write_private(&path, &text) } else { std::fs::write(&path, text) };
        written.map_err(|error| format!("{name}: {error}"))?;
        wrote.push(name.clone());
    }
    wbs_log::information("settings", &format!("restored {} state files: {}", wrote.len(), wrote.join(" ")));
    let restart = body.get("restart").and_then(Value::as_bool).unwrap_or(true);
    if restart {
        wbs_common::spawn_named("relaunch", || {
            // Why: the outcome of a restore that a person confirmed is in the memory of this process
            // (host/src/confirm.rs), and the asking page, which asks each second, must read it before the restart.
            std::thread::sleep(std::time::Duration::from_secs(3));
            relaunch();
        });
    }
    Ok(json!({"restored": wrote, "restarting": restart}))
}

/// Starts the Tap again, so that it loads the files: execute in place on Unix (the same process identifier and capabilities), a new
/// process on other OSes. Why: each app reads its state only when it starts.
fn relaunch() {
    let Ok(executable) = std::env::current_exe() else { return };
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    wbs_log::information("settings", "restarting to load the restored settings");
    // Remove the audio links and the child clients first, as a stop does, so that the new Tap starts clean.
    wbs_plugin::services::patchbay().abandon_ship();
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let error = std::process::Command::new(&executable).args(&arguments).exec();
        wbs_log::error("settings", &format!("restart failed: {error}"));
    }
    #[cfg(not(unix))]
    {
        if std::process::Command::new(&executable).args(&arguments).spawn().is_ok() {
            std::process::exit(0);
        }
    }
}

/// The unit test of the save and the restore.
#[cfg(test)]
mod tests {
    use super::*;

    /// Checks that a state file reads back after a restore, and that a bad name gives `Err`.
    #[test]
    fn round_trip() {
        let _moved = crate::STATE_FOLDER.write().unwrap_or_else(|poisoned| poisoned.into_inner());
        let folder = std::env::temp_dir().join(format!("wbs-settings-test-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::env::set_var("WBS_LOG_FILE", folder.join("tap.log"));
        std::fs::write(folder.join("router.json"), r#"{"outputs":[{"inputs":["a"],"label":"X"}]}"#).unwrap();
        std::fs::write(folder.join("tap.log"), "not state").unwrap();
        let saved = settings();
        assert_eq!(saved["files"]["router.json"]["outputs"][0]["label"], "X");
        assert!(saved["files"].get("tap.log").is_none());
        std::fs::write(folder.join("vmix.json"), r#"{"link":{"base":"b","token":"t0k"}}"#).unwrap();
        let exported = settings();
        assert!(exported["files"]["vmix.json"]["link"].get("token").is_none(), "a token never goes into the console file");
        restore(json!({"files": {"vmix.json": exported["files"]["vmix.json"]}, "restart": false}).as_object().unwrap()).unwrap();
        assert!(std::fs::read_to_string(folder.join("vmix.json")).unwrap().contains("t0k"), "the restore keeps the token of this Tap");
        // the telephone passwords are not in the console file, and stay with the lines that keep their exchange
        let on_disk = |name: &str| std::fs::read_to_string(folder.join(name)).unwrap();
        std::fs::write(folder.join("telephone.json"), r#"{"lines":[{"line":1,"exchange":"a","user":"u"},{"line":2,"exchange":"b","user":"v"}]}"#).unwrap();
        std::fs::write(folder.join("telephone-accounts.json"), r#"{"passwords":["w0rd","w1rd"]}"#).unwrap();
        let exported = settings();
        assert!(exported["files"].get("telephone-accounts.json").is_none() && !exported.to_string().contains("w0rd"));
        restore(json!({"files": exported["files"], "restart": false}).as_object().unwrap()).unwrap();
        assert!(on_disk("telephone-accounts.json").contains("w0rd") && on_disk("telephone-accounts.json").contains("w1rd"));
        restore(json!({"files": {"telephone.json": {"lines": [{"line": 1, "exchange": "other", "user": "u"}, {"line": 2, "exchange": "b", "user": "v"}]}}, "restart": false}).as_object().unwrap()).unwrap();
        assert!(!on_disk("telephone-accounts.json").contains("w0rd") && on_disk("telephone-accounts.json").contains("w1rd"));
        // a console file of before this rule holds its secrets, and still loads
        let old = json!({"files": {"telephone.json": {"lines": [{"line": 1, "exchange": "c", "user": "u"}]}, "telephone-accounts.json": {"passwords": ["old"]}, "snmp.json": {"community": "old-c"}}, "restart": false});
        restore(old.as_object().unwrap()).unwrap();
        assert!(on_disk("telephone-accounts.json").contains("old") && on_disk("snmp.json").contains("old-c"));
        #[cfg(unix)]
        for name in ["telephone-accounts.json", "snmp.json"] {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(folder.join(name)).unwrap().permissions().mode() & 0o777, 0o600, "{name}");
        }
        let body = json!({"files": {"faders.json": {"n": 1}}, "restart": false});
        let answer = restore(body.as_object().unwrap()).unwrap();
        assert_eq!(answer["restored"][0], "faders.json");
        assert_eq!(settings()["files"]["faders.json"]["n"], 1);
        assert!(restore(json!({"files": {"../x.json": {}}, "restart": false}).as_object().unwrap()).is_err());
        std::fs::remove_dir_all(&folder).ok();
    }
}
