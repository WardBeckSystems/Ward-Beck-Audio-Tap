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

use crate::choice::{self, DAY_SECONDS};
use crate::release::{self, Release};
use crate::signature;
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
    static LIVE: OnceLock<Mutex<Live>> = OnceLock::new();
    LIVE.get_or_init(|| Mutex::new(Live { state: "idle", ..Live::default() }))
}

/// Runs `action` on the live state under the lock. Why: each change is one short lock.
fn with<Answer>(action: impl FnOnce(&mut Live) -> Answer) -> Answer {
    action(&mut live().lock().unwrap_or_else(|poisoned| poisoned.into_inner()))
}

/// Gives why the check must not run, or None: Local only, no site, a developer's site, no version, "never".
/// Why: the check asks nothing of the network in these cases (Accept: Local only makes no request).
pub fn skip_reason(profile: Profile, site: &Site, version: Option<&Version>, never: bool) -> Option<&'static str> {
    if profile == Profile::Local {
        return Some("Local only: no requests to the web");
    }
    match site {
        Site::Dir { source: "flag" | "env", .. } => return Some("the site is a folder from --site or WBS_SITE: it is not updated"),
        Site::Dir { .. } => {}
        _ => return Some("no site"),
    }
    if version.and_then(|parsed| parsed.xtm_version.as_deref()).is_none() {
        return Some("the site has no site-version.json");
    }
    never.then_some("never ask")
}

/// Gives the version of the site now, or "". Why: the check and the JSON (JavaScript Object Notation).
fn current_version() -> String {
    wbs_common::site::version().and_then(|parsed| parsed.xtm_version).unwrap_or_default()
}

/// Runs one check: reads the release of the chosen channel, unless `skip_reason` says no.
/// Why: the daily thread and a change of channel call it.
pub fn check() {
    let choice = choice::load();
    let skip = skip_reason(profile::current(), &wbs_common::site::site(), wbs_common::site::version().as_ref(), choice.never);
    with(|live| live.skip = skip);
    if skip.is_some() {
        return;
    }
    let fetched = release::fetch(choice.channel);
    let now = choice::now();
    match fetched {
        Ok(release) => {
            if crate::version::newer(&release.version, &current_version()) {
                wbs_log::log_limited(Level::Info, "siteupdate", "available", Duration::from_secs(86_400), &format!("a newer XTM site is in the {} release: {} (this site: {})", choice.channel.name(), release.version, current_version()));
            }
            with(|live| {
                live.latest = Some(release);
                live.checked = now;
            });
        }
        Err(error) => {
            wbs_log::log(Level::Debug, "siteupdate", &format!("no check of the {} release: {error}", choice.channel.name()));
            with(|live| live.checked = now);
        }
    }
}

/// Starts the daily check: 60 s after the start, then once a day. Why: plug calls it one time.
pub fn start() {
    wbs_common::spawn_named("siteupdate", || {
        std::thread::sleep(FIRST_CHECK);
        loop {
            check();
            std::thread::sleep(Duration::from_secs_f64(DAY_SECONDS));
        }
    });
}

/// Tells if the prompt shows: a newer site, the user has not put it off, and no update runs or ran.
/// Why: the JSON field `available`, which the page reads.
pub fn available(latest: Option<&str>, current: &str, asks: bool, state: &str) -> bool {
    asks && matches!(state, "idle" | "error") && latest.is_some_and(|latest_version| crate::version::newer(latest_version, current))
}

/// Gives {available, current, latest, tag, notes_url, channel, state, error, checked, skip}.
/// Why: GET /api/site/update; the page shows the prompt and the progress from it.
pub fn json() -> Value {
    let choice = choice::load();
    let current = current_version();
    with(|live| {
        let latest = live.latest.as_ref().map(|release| release.version.clone());
        json!({
            "available": live.skip.is_none() && available(latest.as_deref(), &current, choice.asks(choice::now()), live.state),
            "current": current,
            "latest": latest,
            "tag": live.latest.as_ref().map(|release| release.tag.clone()),
            "notes_url": live.latest.as_ref().map(|release| release.notes_url.clone()),
            "channel": choice.channel.name(),
            "state": live.state,
            "error": live.error,
            "checked": live.checked,
            "skip": live.skip,
            "rollback": wbs_common::site::current().is_some_and(|site| swap::work(&site).previous.join("index.html").is_file()),
        })
    })
}

/// Sets the state (and the fault, for "error"). Why: each step of the update tells the page where it is.
fn set_state(state: &'static str, error: Option<String>) {
    with(|live| {
        live.state = state;
        live.error = error;
    });
}

/// The most bytes of a downloaded site (a site has about 33 megabytes). Why: the signature is checked only when the
/// whole file is on the disk, so until then any server could fill the disk.
const LARGEST_SITE: u64 = 512 * 1024 * 1024;

/// Downloads `url` to the file `to`, at most `most_bytes`. Why: the update downloads site.zip.
fn download(url: &str, to: &std::path::Path, most_bytes: u64) -> Result<(), String> {
    let response = release::agent(DOWNLOAD_TIMEOUT).get(url).call().map_err(|error| error.to_string())?;
    let mut file = std::fs::File::create(to).map_err(|error| format!("{}: {error}", to.display()))?;
    let copied = std::io::copy(&mut std::io::Read::take(response.into_reader(), most_bytes + 1), &mut file).map_err(|error| format!("{}: {error}", to.display()))?;
    if copied > most_bytes {
        return Err(format!("the site is larger than {most_bytes} bytes"));
    }
    Ok(())
}

/// Downloads `site.zip.sig`, at most one byte more than a signature. Why: the check of the signature needs it.
fn download_signature(url: &str) -> Result<Vec<u8>, String> {
    let response = release::agent(release::CHECK_TIMEOUT).get(url).call().map_err(|error| error.to_string())?;
    let mut bytes = Vec::new();
    std::io::Read::read_to_end(&mut std::io::Read::take(response.into_reader(), signature::SIGNATURE_BYTES as u64 + 1), &mut bytes).map_err(|error| error.to_string())?;
    Ok(bytes)
}

/// The update after the user's OK, with the key of this Tap. Err keeps `site/`.
/// Why: `update_now` runs it on its own thread.
fn update(release: &Release) -> Result<(), String> {
    let site = wbs_common::site::current().ok_or("no site")?;
    replace(&site, release, &signature::public_key()?)?;
    if !wbs_common::site::repoint(&site) {
        return Err("the new site has no index.html".into());
    }
    Ok(())
}

/// Downloads the site of `release`, verifies it with `public_key`, and puts it in the place of `site`.
/// Why apart from `update`: the tests give their own folder, release and key.
fn replace(site: &std::path::Path, release: &Release, public_key: &[u8; 32]) -> Result<(), String> {
    let work = swap::work(site);
    set_state("downloading", None);
    let signature = download_signature(&release.signature_url)?;
    let sum = download(&release.zip_url, &work.zip, LARGEST_SITE).and_then(|_| {
        release::agent(release::CHECK_TIMEOUT).get(&release.sum_url).call().map_err(|error| error.to_string())?.into_string().map_err(|error| error.to_string())
    });
    let Ok(sum) = sum else {
        let _ = std::fs::remove_file(&work.zip);
        return sum.map(|_| ());
    };
    set_state("verifying", None);
    swap::install(site, &sum, swap::Signed { signature: &signature, public_key }, &release.version, || set_state("swapping", None))
}

/// Starts the update on its own thread, when a newer site is known and no update runs. Gives the state JSON.
/// Why: POST {do: now}, the user's OK. The page polls the state and reloads at "done".
pub fn update_now() -> Result<Value, String> {
    let release = with(|live| {
        if matches!(live.state, "downloading" | "verifying" | "swapping") {
            return Err("an update runs already".to_string());
        }
        let release = live.latest.clone().ok_or("no newer site is known")?;
        live.state = "downloading";
        live.error = None;
        Ok(release)
    })?;
    wbs_common::spawn_named("siteupdate-now", move || match update(&release) {
        Ok(()) => {
            wbs_log::information("siteupdate", &format!("site updated to XTM {} ({}); the one before is kept for a rollback", release.version, release.tag));
            set_state("done", None);
        }
        Err(error) => {
            wbs_log::warn("siteupdate", &format!("site update to XTM {} failed, the site stays: {error}", release.version));
            set_state("error", Some(error));
        }
    });
    Ok(json())
}

/// Puts the site before the last update back and repoints the site. Why: POST {do: rollback}.
pub fn rollback() -> Result<Value, String> {
    let site = wbs_common::site::current().ok_or("no site")?;
    swap::rollback(&site)?;
    wbs_common::site::repoint(&site);
    wbs_log::information("siteupdate", &format!("site rolled back to XTM {}", current_version()));
    set_state("done", None);
    Ok(json())
}

#[cfg(test)]
mod download_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// A download that is larger than the limit is an error, and no more than the limit goes to the disk.
    #[test]
    fn a_download_that_is_too_large_is_refused() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/site.zip", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let _ = std::io::Read::read(&mut stream, &mut [0u8; 1024]);
                let _ = std::io::Write::write_all(&mut stream, b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
                let _ = std::io::Write::write_all(&mut stream, &[7u8; 5000]);
            }
        });
        let file = std::env::temp_dir().join(format!("wbs-siteupdate-too-large-{}.zip", std::process::id()));
        assert_eq!(download(&url, &file, 5000), Ok(()));
        assert!(download(&url, &file, 4999).unwrap_err().contains("larger than 4999"));
        assert!(std::fs::metadata(&file).unwrap().len() <= 5000);
        std::fs::remove_file(&file).unwrap();
    }

    #[test]
    fn local_only_and_developer_sites_are_never_checked() {
        let folder = |source| Site::Dir { path: PathBuf::from("/x/site"), source };
        let version = Version { xtm_version: Some("26.12.12-1".into()), ..Version::default() };
        assert_eq!(skip_reason(Profile::Full, &folder("beside"), Some(&version), false), None, "an installed site is checked");
        assert_eq!(skip_reason(Profile::Listen, &folder("data"), Some(&version), false), None);
        assert!(skip_reason(Profile::Local, &folder("beside"), Some(&version), false).unwrap().contains("Local only"));
        assert!(skip_reason(Profile::Full, &folder("flag"), Some(&version), false).is_some());
        assert!(skip_reason(Profile::Full, &folder("env"), Some(&version), false).is_some());
        assert_eq!(skip_reason(Profile::Full, &Site::None, Some(&version), false), Some("no site"));
        assert_eq!(skip_reason(Profile::Full, &Site::Off, None, false), Some("no site"));
        assert!(skip_reason(Profile::Full, &folder("beside"), None, false).is_some(), "no site-version.json");
        assert_eq!(skip_reason(Profile::Full, &folder("beside"), Some(&version), true), Some("never ask"));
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
