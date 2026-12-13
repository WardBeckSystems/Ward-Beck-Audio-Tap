// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The saved state of the whole Tap: each app's <name>.json beside the log (router, faders, coms, carts, stage,
//! racks …), read in one request and written back from one.
//!
//! Why a separate file: the save and the restore of the state files are one job. plugin.rs gives them at
//! /api/settings.

use serde_json::{json, Map, Value};
use std::path::PathBuf;

/// Gives the folder where the apps keep their state: beside the log. Why: `settings` and `restore` use it.
fn dir() -> PathBuf {
    wbs_log::log_path().parent().map(PathBuf::from).unwrap_or_default()
}

/// Tells if a name is a state file name: <app>.json, with only letters, digits, dashes and underscores.
/// Why: a restore must not write outside the folder.
fn ok_name(n: &str) -> bool {
    n.strip_suffix(".json").is_some_and(|b| !b.is_empty() && b.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
}

/// Gives the saved state of each app: { "files": { "router.json": {…}, … } }.
/// Why: GET /api/settings gives it for the .WBS console file of the XTM.
pub(crate) fn settings() -> Value {
    let mut files = Map::new();
    if let Ok(rd) = std::fs::read_dir(dir()) {
        let mut names: Vec<String> = rd.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|n| ok_name(n)).collect();
        names.sort();
        for n in names {
            if let Some(v) = std::fs::read_to_string(dir().join(&n)).ok().and_then(|s| serde_json::from_str::<Value>(&s).ok()) {
                files.insert(n, v);
            }
        }
    }
    json!({"dir": dir().display().to_string(), "files": files})
}

/// Writes the files back, then starts the Tap again (its own process image, the same arguments), so that each app
/// loads them. `restart: false` skips the restart.
///
/// Why: POST /api/settings restores a .WBS console file.
pub(crate) fn restore(d: &Map<String, Value>) -> Result<Value, String> {
    let files = d.get("files").and_then(Value::as_object).ok_or("files: { \"<app>.json\": {…} }")?;
    let mut wrote = Vec::new();
    for (n, v) in files {
        if !ok_name(n) {
            return Err(format!("{n}: not a state file name"));
        }
        let text = serde_json::to_string_pretty(v).map_err(|e| e.to_string())?;
        std::fs::write(dir().join(n), text).map_err(|e| format!("{n}: {e}"))?;
        wrote.push(n.clone());
    }
    wbs_log::info("settings", &format!("restored {} state files: {}", wrote.len(), wrote.join(" ")));
    let restart = d.get("restart").and_then(Value::as_bool).unwrap_or(true);
    if restart {
        wbs_common::spawn_named("relaunch", || {
            std::thread::sleep(std::time::Duration::from_millis(600));
            relaunch();
        });
    }
    Ok(json!({"restored": wrote, "restarting": restart}))
}

/// Starts the Tap again, so that it loads the files: exec in place on Unix (the same PID and capabilities), a new
/// process on other OSes. Why: each app reads its state only when it starts.
fn relaunch() {
    let Ok(exe) = std::env::current_exe() else { return };
    let args: Vec<String> = std::env::args().skip(1).collect();
    wbs_log::info("settings", "restarting to load the restored settings");
    // Remove the audio links and the child clients first, as a stop does, so that the new Tap starts clean.
    wbs_plugin::services::patchbay().abandon_ship();
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        let e = std::process::Command::new(&exe).args(&args).exec();
        wbs_log::error("settings", &format!("restart failed: {e}"));
    }
    #[cfg(not(unix))]
    {
        if std::process::Command::new(&exe).args(&args).spawn().is_ok() {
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
        let d = std::env::temp_dir().join(format!("wbs-settings-test-{}", std::process::id()));
        std::fs::create_dir_all(&d).unwrap();
        std::env::set_var("WBS_LOG_FILE", d.join("tap.log"));
        std::fs::write(d.join("router.json"), r#"{"outputs":[{"inputs":["a"],"label":"X"}]}"#).unwrap();
        std::fs::write(d.join("tap.log"), "not state").unwrap();
        let s = settings();
        assert_eq!(s["files"]["router.json"]["outputs"][0]["label"], "X");
        assert!(s["files"].get("tap.log").is_none());
        let body = json!({"files": {"faders.json": {"n": 1}}, "restart": false});
        let r = restore(body.as_object().unwrap()).unwrap();
        assert_eq!(r["restored"][0], "faders.json");
        assert_eq!(settings()["files"]["faders.json"]["n"], 1);
        assert!(restore(json!({"files": {"../x.json": {}}, "restart": false}).as_object().unwrap()).is_err());
        std::fs::remove_dir_all(&d).ok();
    }
}
