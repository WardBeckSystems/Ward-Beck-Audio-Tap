// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! Setup plugs in /api/profile (the install profile, wbs_common::profile: GET, and POST {profile?, test_mode?} from
//! this machine only, the host refusing any other address) and /api/settings: the whole TAP's saved state (every app's <name>.json beside
//! the log: router, faders, coms, carts, stage, racks …) read in one go for the XTM's .WBS console file, and
//! written back from one (user, 2026-12-07: the .WBS "needs rack settings... ins and outs... the routes").

use serde_json::{json, Map, Value};
use std::path::PathBuf;
use wbs_common::profile;
use wbs_plugin::reply::loads_obj;
use wbs_plugin::{json_reply, Plugin, RouteResult};

struct Setup;

impl Plugin for Setup {
    wbs_plugin::endpoints!();
    fn name(&self) -> &'static str {
        "setup"
    }
    fn get(&self, path: &str, _query: &str) -> Option<RouteResult> {
        match path {
            "/api/settings" => Some(Ok(json_reply(&settings()))),
            "/api/profile" => Some(Ok(json_reply(&profile::json()))),
            _ => None,
        }
    }
    fn post(&self, path: &str, body: &str) -> Option<RouteResult> {
        match path {
            "/api/settings" => Some(loads_obj(body).and_then(|d| restore(&d)).map(|v| json_reply(&v))),
            "/api/profile" => Some(loads_obj(body).and_then(|d| set_profile(&d))),
            _ => None,
        }
    }
}

/// POST /api/profile {profile?, test_mode?}: switched live and saved to tap.json. A change the bind address or the
/// firewall must follow answers restart_needed: true. An unknown profile is 400.
fn set_profile(d: &Map<String, Value>) -> RouteResult {
    let mut restart_needed = false;
    if let Some(p) = d.get("profile") {
        let Some(p) = p.as_str().and_then(profile::Profile::parse) else {
            return Ok(wbs_plugin::reply::json_error(400, "profile: listen, local, full or lab"));
        };
        restart_needed = profile::set(p)?;
    }
    if let Some(t) = d.get("test_mode") {
        let Some(t) = t.as_bool() else {
            return Ok(wbs_plugin::reply::json_error(400, "test_mode: true or false"));
        };
        profile::set_test_mode(t)?;
    }
    let mut out = profile::json();
    out["restart_needed"] = json!(restart_needed);
    Ok(json_reply(&out))
}

/// Where the apps keep their state: beside the log.
fn dir() -> PathBuf {
    wbs_log::log_path().parent().map(PathBuf::from).unwrap_or_default()
}

/// A state file's name: <app>.json, letters, digits and dashes only (nothing can be written outside the folder).
fn ok_name(n: &str) -> bool {
    n.strip_suffix(".json").is_some_and(|b| !b.is_empty() && b.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_'))
}

/// Every app's saved state: { "files": { "router.json": {…}, … } }.
fn settings() -> Value {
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

/// Write the files back, then start the TAP again so every app loads them (its own process image, same arguments).
fn restore(d: &Map<String, Value>) -> Result<Value, String> {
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
        std::thread::spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(600));
            relaunch();
        });
    }
    Ok(json!({"restored": wrote, "restarting": restart}))
}

/// The TAP again, loading the files: exec in place on Unix (same pid and capabilities), a new process elsewhere.
fn relaunch() {
    let Ok(exe) = std::env::current_exe() else { return };
    let args: Vec<String> = std::env::args().skip(1).collect();
    wbs_log::info("settings", "restarting to load the restored settings");
    // as a stop does: the audio links and child clients go first, so the new TAP starts clean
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

/// Plug /api/settings into the host. (The /setup guide page is gone: each check module in the TAP's rack carries
/// its part of it behind a SETUP key, apps/cbc/web/cbc.html.)
pub fn plug() {
    wbs_plugin::register(&Setup);
}

#[cfg(test)]
mod tests {
    use super::*;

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
