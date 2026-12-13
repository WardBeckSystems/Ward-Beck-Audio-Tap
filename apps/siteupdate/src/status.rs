// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The live state of the site update and the daily check.
//!
//! Why a separate file: the state and its thread are one job. The routes (plugin.rs) read and drive it.
//!
//! - The check runs 60 s after the start, then once a day. It asks nothing of the network in Local only, with no
//!   site, with a developer's site (`--site`, `WBS_SITE`), with no `site-version.json`, or after "never".
//! - Offline, or on any fault, there is no prompt, and the log has it at DEBUG only.
//! - The update runs only after POST {do: now}: the user's OK on the page.

use serde_json::{json, Value};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;
use wbs_common::profile::{self, Profile};
use wbs_common::site::{Site, Version};
use wbs_log::Level;

use crate::choice::{self, DAY_S};
use crate::release::{self, Release};
use crate::swap;

/// The time from the start to the first check. Why: the Tap starts its audio first.
const FIRST_CHECK: Duration = Duration::from_secs(60);

/// The time a download of site.zip may take. Why: a site is tens of MB on a slow line.
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);

/// The live state. Why: GET /api/site/update shows it; the check and the update change it.
#[derive(Default)]
struct Live {
    /// idle | downloading | verifying | swapping | done | error
    state: &'static str,
    error: Option<String>,
    latest: Option<Release>,
    /// when the last check ran (Unix seconds), 0 = never
    checked: f64,
    /// why the check does not run, or None
    skip: Option<&'static str>,
}

/// Gives the one live state. Why: the routes and the threads share it.
fn live() -> &'static Mutex<Live> {
    static L: OnceLock<Mutex<Live>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(Live { state: "idle", ..Live::default() }))
}

/// Runs `f` on the live state under the lock. Why: each change is one short lock.
fn with<T>(f: impl FnOnce(&mut Live) -> T) -> T {
    f(&mut live().lock().unwrap_or_else(|e| e.into_inner()))
}

/// Gives why the check must not run, or None: Local only, no site, a developer's site, no version, "never".
/// Why: the check asks nothing of the network in these cases (Accept: Local only makes no request).
pub fn skip_reason(p: Profile, site: &Site, version: Option<&Version>, never: bool) -> Option<&'static str> {
    if p == Profile::Local {
        return Some("Local only: no requests to the web");
    }
    match site {
        Site::Dir { source: "flag" | "env", .. } => return Some("the site is a folder from --site or WBS_SITE: it is not updated"),
        Site::Dir { .. } => {}
        _ => return Some("no site"),
    }
    if version.and_then(|v| v.xtm_version.as_deref()).is_none() {
        return Some("the site has no site-version.json");
    }
    never.then_some("never ask")
}

/// Gives the version of the site now, or "". Why: the check and the JSON.
fn current_version() -> String {
    wbs_common::site::version().and_then(|v| v.xtm_version).unwrap_or_default()
}

/// Runs one check: reads the release of the chosen channel, unless `skip_reason` says no.
/// Why: the daily thread and a change of channel call it.
pub fn check() {
    let c = choice::load();
    let skip = skip_reason(profile::current(), &wbs_common::site::site(), wbs_common::site::version().as_ref(), c.never);
    with(|l| l.skip = skip);
    if skip.is_some() {
        return;
    }
    let r = release::fetch(c.channel);
    let now = choice::now();
    match r {
        Ok(rel) => {
            if crate::version::newer(&rel.version, &current_version()) {
                wbs_log::log_limited(Level::Info, "siteupdate", "available", Duration::from_secs(86_400), &format!("a newer XTM site is in the {} release: {} (this site: {})", c.channel.name(), rel.version, current_version()));
            }
            with(|l| {
                l.latest = Some(rel);
                l.checked = now;
            });
        }
        Err(e) => {
            wbs_log::log(Level::Debug, "siteupdate", &format!("no check of the {} release: {e}", c.channel.name()));
            with(|l| l.checked = now);
        }
    }
}

/// Starts the daily check: 60 s after the start, then once a day. Why: plug calls it one time.
pub fn start() {
    wbs_common::spawn_named("siteupdate", || {
        std::thread::sleep(FIRST_CHECK);
        loop {
            check();
            std::thread::sleep(Duration::from_secs_f64(DAY_S));
        }
    });
}

/// Tells if the prompt shows: a newer site, the user has not put it off, and no update runs or ran.
/// Why: the JSON field `available`, which the page reads.
pub fn available(latest: Option<&str>, current: &str, asks: bool, state: &str) -> bool {
    asks && matches!(state, "idle" | "error") && latest.is_some_and(|l| crate::version::newer(l, current))
}

/// Gives {available, current, latest, tag, notes_url, channel, state, error, checked, skip}.
/// Why: GET /api/site/update; the page shows the prompt and the progress from it.
pub fn json() -> Value {
    let c = choice::load();
    let current = current_version();
    with(|l| {
        let latest = l.latest.as_ref().map(|r| r.version.clone());
        json!({
            "available": l.skip.is_none() && available(latest.as_deref(), &current, c.asks(choice::now()), l.state),
            "current": current,
            "latest": latest,
            "tag": l.latest.as_ref().map(|r| r.tag.clone()),
            "notes_url": l.latest.as_ref().map(|r| r.notes_url.clone()),
            "channel": c.channel.name(),
            "state": l.state,
            "error": l.error,
            "checked": l.checked,
            "skip": l.skip,
            "rollback": wbs_common::site::current().is_some_and(|s| swap::work(&s).prev.join("index.html").is_file()),
        })
    })
}

/// Sets the state (and the fault, for "error"). Why: each step of the update tells the page where it is.
fn set_state(state: &'static str, error: Option<String>) {
    with(|l| {
        l.state = state;
        l.error = error;
    });
}

/// Downloads `url` to the file `to`. Why: the update downloads site.zip.
fn download(url: &str, to: &std::path::Path) -> Result<(), String> {
    let r = release::agent(DOWNLOAD_TIMEOUT).get(url).call().map_err(|e| e.to_string())?;
    let mut f = std::fs::File::create(to).map_err(|e| format!("{}: {e}", to.display()))?;
    std::io::copy(&mut r.into_reader(), &mut f).map_err(|e| format!("{}: {e}", to.display()))?;
    Ok(())
}

/// The update after the user's OK: download, verify, unpack, swap, repoint. Err keeps `site/`.
/// Why: `update_now` runs it on its own thread.
fn update(rel: &Release) -> Result<(), String> {
    let site = wbs_common::site::current().ok_or("no site")?;
    let w = swap::work(&site);
    set_state("downloading", None);
    let sum = download(&rel.zip_url, &w.zip).and_then(|_| {
        release::agent(release::CHECK_TIMEOUT).get(&rel.sum_url).call().map_err(|e| e.to_string())?.into_string().map_err(|e| e.to_string())
    });
    let Ok(sum) = sum else {
        let _ = std::fs::remove_file(&w.zip);
        return sum.map(|_| ());
    };
    set_state("verifying", None);
    swap::install(&site, &sum, || set_state("swapping", None))?;
    if !wbs_common::site::repoint(&site) {
        return Err("the new site has no index.html".into());
    }
    Ok(())
}

/// Starts the update on its own thread, when a newer site is known and no update runs. Gives the state JSON.
/// Why: POST {do: now}, the user's OK. The page polls the state and reloads at "done".
pub fn update_now() -> Result<Value, String> {
    let rel = with(|l| {
        if matches!(l.state, "downloading" | "verifying" | "swapping") {
            return Err("an update runs already".to_string());
        }
        let rel = l.latest.clone().ok_or("no newer site is known")?;
        l.state = "downloading";
        l.error = None;
        Ok(rel)
    })?;
    wbs_common::spawn_named("siteupdate-now", move || match update(&rel) {
        Ok(()) => {
            wbs_log::info("siteupdate", &format!("site updated to XTM {} ({}); the one before is kept for a rollback", rel.version, rel.tag));
            set_state("done", None);
        }
        Err(e) => {
            wbs_log::warn("siteupdate", &format!("site update to XTM {} failed, the site stays: {e}", rel.version));
            set_state("error", Some(e));
        }
    });
    Ok(json())
}

/// Puts the site before the last update back and repoints the site. Why: POST {do: rollback}.
pub fn rollback() -> Result<Value, String> {
    let site = wbs_common::site::current().ok_or("no site")?;
    swap::rollback(&site)?;
    wbs_common::site::repoint(&site);
    wbs_log::info("siteupdate", &format!("site rolled back to XTM {}", current_version()));
    set_state("done", None);
    Ok(json())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn local_only_and_developer_sites_are_never_checked() {
        let dir = |source| Site::Dir { path: PathBuf::from("/x/site"), source };
        let v = Version { xtm_version: Some("26.12.12-1".into()), ..Version::default() };
        assert_eq!(skip_reason(Profile::Full, &dir("beside"), Some(&v), false), None, "an installed site is checked");
        assert_eq!(skip_reason(Profile::Listen, &dir("data"), Some(&v), false), None);
        assert!(skip_reason(Profile::Local, &dir("beside"), Some(&v), false).unwrap().contains("Local only"));
        assert!(skip_reason(Profile::Full, &dir("flag"), Some(&v), false).is_some());
        assert!(skip_reason(Profile::Full, &dir("env"), Some(&v), false).is_some());
        assert_eq!(skip_reason(Profile::Full, &Site::None, Some(&v), false), Some("no site"));
        assert_eq!(skip_reason(Profile::Full, &Site::Off, None, false), Some("no site"));
        assert!(skip_reason(Profile::Full, &dir("beside"), None, false).is_some(), "no site-version.json");
        assert_eq!(skip_reason(Profile::Full, &dir("beside"), Some(&v), true), Some("never ask"));
    }

    #[test]
    fn the_prompt_shows_only_for_a_newer_site() {
        assert!(available(Some("26.12.13-1"), "26.12.12-1", true, "idle"));
        assert!(available(Some("26.12.13-1"), "26.12.12-1", true, "error"), "after a fault the user can try again");
        assert!(!available(Some("26.12.12-1"), "26.12.12-1", true, "idle"), "the same site");
        assert!(!available(Some("26.12.13-1"), "26.12.12-1", false, "idle"), "later / never");
        assert!(!available(Some("26.12.13-1"), "26.12.12-1", true, "downloading"), "an update runs");
        assert!(!available(None, "26.12.12-1", true, "idle"), "offline: no release known");
    }
}
