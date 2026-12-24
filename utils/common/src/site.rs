// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The site: an XTM (Ward-Beck XTM console) `dist/` that the Tap serves on its own port ("Tap with benefits", docs/INSTALL-PROFILES.md §1,
//! Tap #2).
//!
//! Why a separate file: to find the site is one job. The host (main.rs, http.rs) and the status routes use it.
//!
//! The lookup order is below. The first folder found wins. A folder counts only when it holds `index.html`.
//!
//! 1. `--site <folder>` (or `--site=<folder>`)
//! 2. `WBS_SITE`, then its old name `WBS_XTM_DIR`
//! 3. `site` in `tap.json` (wbs_common::profile)
//! 4. `site/` beside the binary
//! 5. `xtm/` beside the binary (the old name)
//! 6. the data folder's `site/`: Linux `${XDG_DATA_HOME:-~/.local/share}/ward-beck-audio-tap/site`, macOS
//!    `~/Library/Application Support/Ward-Beck/Audio Tap/site`, Windows `%LOCALAPPDATA%\Ward-Beck\Audio Tap\site`
//!    (the Linux binary is in `~/.local/bin`, which is not a place for a `site/`)
//!
//! `off` from the flag, the environment or the file wins over all: no site, and `/` is the Tap page.
//!
//! The Tap reads `site-version.json` of the site ({xtm_version, xtm_commit, built}, written by the `site` job of the
//! release) each time it is asked. Thus `/api/status` and `/api/version` tell which XTM this Tap has, also after the
//! site self-update (Tap #16) swapped in a new site from another process of the split Tap (docs/PROCESSES.md).

use serde_json::{json, Value};
use std::path::{Path, PathBuf};
use std::sync::{OnceLock, RwLock};

/// The result of the lookup. Why: the host serves the folder, or the Tap page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Site {
    /// switched off by the user
    Off,
    /// found: the folder and the step that found it ("flag", "env", "file", "beside", "beside-xtm", "data")
    Dir { path: PathBuf, source: &'static str },
    /// not found
    None,
}

/// The environment variables that the lookup reads. Why: the caller gives them, so that the tests need not set them.
#[derive(Clone, Debug, Default)]
pub struct Environment {
    pub site: Option<String>,
    pub xtm_folder: Option<String>,
}

impl Environment {
    /// Reads WBS_SITE and WBS_XTM_DIR (an empty value is None). Why: the real lookup uses the process environment.
    pub fn from_process() -> Environment {
        let get = |name: &str| std::env::var(name).ok().filter(|value| !value.trim().is_empty());
        Environment { site: get("WBS_SITE"), xtm_folder: get("WBS_XTM_DIR") }
    }
}

/// Tells if a value switches the site off ("off", "none", "no", "0"). Why: each source can turn the site off.
fn is_off(value: &str) -> bool {
    matches!(value.trim().to_ascii_lowercase().as_str(), "off" | "none" | "no" | "0")
}

/// Tells if `folder` holds index.html. Why: a folder without it is not a site.
fn has_index(folder: &Path) -> bool {
    folder.join("index.html").is_file()
}

/// Runs the lookup (see the module documentation). Why: `find` calls it with the real values, and the tests with their own.
pub fn resolve(argument: Option<&str>, environment: &Environment, configured: Option<&str>, executable_folder: &Path, data_folder: &Path) -> Site {
    let named: [(Option<&str>, &'static str); 4] =
        [(argument, "flag"), (environment.site.as_deref(), "env"), (environment.xtm_folder.as_deref(), "env"), (configured, "file")];
    if named.iter().any(|(value, _)| value.is_some_and(is_off)) {
        return Site::Off;
    }
    let candidates = named
        .into_iter()
        .filter_map(|(value, source)| value.map(|value| (PathBuf::from(value.trim()), source)))
        .chain([(executable_folder.join("site"), "beside"), (executable_folder.join("xtm"), "beside-xtm"), (data_folder.join("site"), "data")]);
    for (path, source) in candidates {
        if has_index(&path) {
            return Site::Dir { path, source };
        }
    }
    Site::None
}

/// Gives the data folder of the Tap for this OS (operating system). An installer puts the site in its `site/`.
/// Why: the last step of the lookup.
pub fn data_folder() -> PathBuf {
    let home = || std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    if cfg!(target_os = "windows") {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(home).join("Ward-Beck").join("Audio Tap")
    } else if cfg!(target_os = "macos") {
        home().join("Library/Application Support/Ward-Beck/Audio Tap")
    } else {
        std::env::var_os("XDG_DATA_HOME").filter(|path| !path.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(".local/share")).join("ward-beck-audio-tap")
    }
}

/// The content of `site-version.json`: the XTM build of the site. Why: the status routes show it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Version {
    pub xtm_version: Option<String>,
    pub xtm_commit: Option<String>,
    pub built: Option<String>,
}

/// Parses the text of `site-version.json`. None when it is not a JSON (JavaScript Object Notation) object. Why: read_version and the tests use it.
pub fn parse_version(text: &str) -> Option<Version> {
    let parsed: Value = serde_json::from_str(text).ok()?;
    let object = parsed.as_object()?;
    let text_of = |key: &str| object.get(key).and_then(Value::as_str).map(str::to_string);
    Some(Version { xtm_version: text_of("xtm_version"), xtm_commit: text_of("xtm_commit"), built: text_of("built") })
}

/// Reads `site-version.json` of the site, or None (missing or malformed). Why: the start reads it one time.
pub fn read_version(folder: &Path) -> Option<Version> {
    parse_version(&std::fs::read_to_string(folder.join("site-version.json")).ok()?)
}

/// The result of the lookup, found one time at start. `repoint` changes it when the site self-update (Tap #16) swaps
/// in a new `site/`. Why: the lookup runs one time, but the folder can change while the Tap runs.
static FOUND: OnceLock<RwLock<Site>> = OnceLock::new();

/// Gives the version that the folder of `site` holds now, or None.
/// Why: the self-update swaps the folder in one process of the split Tap, and each other process must tell it too.
fn version_of(site: &Site) -> Option<Version> {
    match site {
        Site::Dir { path, .. } => read_version(path),
        _ => None,
    }
}

/// Gives the folder of the installed binary: of `tap_binary` (WBS_TAP_BINARY), else of `current_executable`.
/// Why: in the split Tap (docs/PROCESSES.md) each process runs from its link in `ward-beck.processes/`, so the folder
/// of the current executable holds no `site/`; the supervisor gives the binary's own path in WBS_TAP_BINARY.
fn binary_folder(tap_binary: Option<std::ffi::OsString>, current_executable: Option<PathBuf>) -> PathBuf {
    let binary = tap_binary.filter(|binary| !binary.is_empty()).map(PathBuf::from).or(current_executable);
    binary.and_then(|binary| binary.parent().map(Path::to_path_buf)).unwrap_or_default()
}

/// Runs the lookup with the command line, the environment, tap.json and the folders. Why: `init` and found call it.
fn find(arguments: &[String]) -> Site {
    let executable_folder = binary_folder(std::env::var_os("WBS_TAP_BINARY"), std::env::current_exe().ok());
    let configured = crate::profile::config().site;
    resolve(crate::profile::flag_value(arguments, "--site"), &Environment::from_process(), configured.as_deref(), &executable_folder, &data_folder())
}

/// Finds the site one time, at start (main, after `profile::init`), and logs the result.
/// Why: `--site` is only on the command line, so main must give the arguments.
pub fn init(arguments: &[String]) {
    // The first call wins, so this fills the lock before any getter can fill it without the arguments.
    let _ = FOUND.get_or_init(|| RwLock::new(find(arguments)));
    let current = found();
    match &current {
        Site::Dir { path, source } => wbs_log::info("site", &format!("serving the XTM from {} (from {source}){}", path.display(), version_of(&current).and_then(|version| version.xtm_version).map(|xtm_version| format!(", XTM {xtm_version}")).unwrap_or_default())),
        Site::Off => wbs_log::info("site", "site off: / is the Tap page"),
        Site::None => {}
    }
}

/// Gives the lock of the result. Without `init`, it looks without arguments. Why: the getters and repoint use it.
fn lock() -> &'static RwLock<Site> {
    FOUND.get_or_init(|| RwLock::new(find(&[])))
}

/// Gives a copy of the result. Why: the getters give owned values, because repoint can change the result.
fn found() -> Site {
    lock().read().unwrap_or_else(|poisoned| poisoned.into_inner()).clone()
}

/// Points the site at `folder`; the source stays. Gives false (and changes
/// nothing) when `folder` holds no index.html.
/// Why: the site self-update (apps/siteupdate) swaps a new `site/` in while the Tap runs.
pub fn repoint(folder: &Path) -> bool {
    if !has_index(folder) {
        return false;
    }
    let mut current = lock().write().unwrap_or_else(|poisoned| poisoned.into_inner());
    let source = match &*current {
        Site::Dir { source, .. } => source,
        _ => "update",
    };
    *current = Site::Dir { path: folder.to_path_buf(), source };
    true
}

/// Gives the result of the lookup. Why: the status routes tell off, none, or the folder.
pub fn site() -> Site {
    found()
}

/// Gives the folder of the site, if there is one. Why: http.rs serves the files from it.
pub fn current() -> Option<PathBuf> {
    match found() {
        Site::Dir { path, .. } => Some(path),
        _ => None,
    }
}

/// Gives the version of the site, if known. Why: /api/version and the site self-update show it.
pub fn version() -> Option<Version> {
    version_of(&found())
}

/// Gives the folder, source, xtm_version, xtm_commit and built of the site as JSON (the keys below), or null with no site.
/// Why: /api/status, /api/diagnostics and /api/version show it.
pub fn json() -> Value {
    let current = found();
    match &current {
        Site::Dir { path, source } => {
            let version = version_of(&current).unwrap_or_default();
            json!({"dir": path.display().to_string(), "source": source, "xtm_version": version.xtm_version, "xtm_commit": version.xtm_commit, "built": version.built})
        }
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_split_tap_looks_beside_its_binary_not_beside_its_link() {
        let link = Some(PathBuf::from("/opt/tap/ward-beck.processes/ward-beck-supervisor"));
        assert_eq!(binary_folder(Some("/opt/tap/ward-beck-audio-tap".into()), link.clone()), PathBuf::from("/opt/tap"));
        assert_eq!(binary_folder(Some("".into()), link), PathBuf::from("/opt/tap/ward-beck.processes"));
        assert_eq!(binary_folder(None, Some(PathBuf::from("/opt/tap/ward-beck-audio-tap"))), PathBuf::from("/opt/tap"));
    }

    #[test]
    fn a_site_swapped_by_another_process_gives_its_new_version() {
        let tree = Tree::new("swapped");
        let folder = tree.0.join("site");
        std::fs::create_dir_all(&folder).unwrap();
        let site = Site::Dir { path: folder.clone(), source: "data" };
        for release in ["26.12.1", "26.12.22"] {
            std::fs::write(folder.join("site-version.json"), format!("{{\"xtm_version\":\"{release}\"}}")).unwrap();
            assert_eq!(version_of(&site).and_then(|version| version.xtm_version).as_deref(), Some(release));
        }
    }

    /// A temporary folder tree. The drop removes it.
    struct Tree(PathBuf);
    impl Tree {
        /// Makes an empty tree for the test `tag`.
        fn new(tag: &str) -> Tree {
            let folder = std::env::temp_dir().join(format!("wbs-site-test-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&folder);
            std::fs::create_dir_all(&folder).unwrap();
            Tree(folder)
        }
        /// Makes a folder with index.html.
        fn site(&self, relative: &str) -> String {
            let folder = self.0.join(relative);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("index.html"), "<div id=app>").unwrap();
            folder.display().to_string()
        }
        /// Makes an empty folder.
        fn empty(&self, relative: &str) -> String {
            let folder = self.0.join(relative);
            std::fs::create_dir_all(&folder).unwrap();
            folder.display().to_string()
        }
    }
    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Gives the source name of a result.
    fn source_of(site: &Site) -> &'static str {
        match site {
            Site::Dir { source, .. } => source,
            Site::Off => "off",
            Site::None => "none",
        }
    }

    #[test]
    fn precedence() {
        let tree = Tree::new("precedence");
        let (flag, environment_site, environment_xtm, file) = (tree.site("flag"), tree.site("env"), tree.site("envx"), tree.site("file"));
        let executable_folder = tree.0.join("bin");
        let data = tree.0.join("data");
        tree.site("bin/site");
        tree.site("bin/xtm");
        tree.site("data/site");
        let environment = Environment { site: Some(environment_site.clone()), xtm_folder: Some(environment_xtm.clone()) };
        assert_eq!(resolve(Some(&flag), &environment, Some(&file), &executable_folder, &data), Site::Dir { path: flag.clone().into(), source: "flag" }, "flag beats env");
        assert_eq!(resolve(None, &environment, Some(&file), &executable_folder, &data), Site::Dir { path: environment_site.into(), source: "env" }, "WBS_SITE beats file");
        let environment = Environment { site: None, xtm_folder: Some(environment_xtm.clone()) };
        assert_eq!(resolve(None, &environment, Some(&file), &executable_folder, &data), Site::Dir { path: environment_xtm.into(), source: "env" }, "WBS_XTM_DIR is WBS_SITE's alias");
        assert_eq!(resolve(None, &Environment::default(), Some(&file), &executable_folder, &data), Site::Dir { path: file.into(), source: "file" }, "file beats beside");
        assert_eq!(source_of(&resolve(None, &Environment::default(), None, &executable_folder, &data)), "beside", "site/ beside the binary");
        std::fs::remove_file(executable_folder.join("site/index.html")).unwrap();
        assert_eq!(source_of(&resolve(None, &Environment::default(), None, &executable_folder, &data)), "beside-xtm", "site/ beats xtm/");
        std::fs::remove_file(executable_folder.join("xtm/index.html")).unwrap();
        assert_eq!(source_of(&resolve(None, &Environment::default(), None, &executable_folder, &data)), "data", "beside beats the data folder");
        std::fs::remove_file(data.join("site/index.html")).unwrap();
        assert_eq!(resolve(None, &Environment::default(), None, &executable_folder, &data), Site::None);
    }

    #[test]
    fn off_beats_all_and_empty_folders_are_skipped() {
        let tree = Tree::new("off");
        let (good, empty) = (tree.site("good"), tree.empty("empty"));
        let executable_folder = tree.0.join("bin");
        tree.site("bin/site");
        let environment = Environment { site: Some(good.clone()), xtm_folder: None };
        assert_eq!(resolve(Some("off"), &environment, None, &executable_folder, &tree.0), Site::Off);
        assert_eq!(resolve(Some(&good), &Environment { site: Some("off".into()), xtm_folder: None }, None, &executable_folder, &tree.0), Site::Off);
        assert_eq!(resolve(None, &Environment::default(), Some("off"), &executable_folder, &tree.0), Site::Off);
        assert_eq!(resolve(Some(&empty), &environment, None, &executable_folder, &tree.0), Site::Dir { path: good.into(), source: "env" }, "no index.html: skipped");
        assert_eq!(source_of(&resolve(Some(&empty), &Environment::default(), None, &executable_folder, &tree.0)), "beside");
    }

    #[test]
    fn version_file() {
        assert_eq!(
            parse_version(r#"{"xtm_version":"26.12.11-26","xtm_commit":"abc","built":"2026-12-11T00:00:00Z"}"#),
            Some(Version { xtm_version: Some("26.12.11-26".into()), xtm_commit: Some("abc".into()), built: Some("2026-12-11T00:00:00Z".into()) })
        );
        assert_eq!(parse_version(r#"{"xtm_version":"1"}"#).unwrap().xtm_commit, None);
        assert_eq!(parse_version("not json"), None);
        assert_eq!(parse_version("[1,2]"), None);
        let tree = Tree::new("ver");
        let folder = tree.site("s");
        assert_eq!(read_version(Path::new(&folder)), None, "missing file");
        std::fs::write(Path::new(&folder).join("site-version.json"), "{broken").unwrap();
        assert_eq!(read_version(Path::new(&folder)), None, "malformed file");
    }

    #[test]
    fn repoint_follows_a_swapped_site() {
        let tree = Tree::new("repoint");
        let empty = tree.empty("nothing");
        assert!(!repoint(Path::new(&empty)), "no index.html: no repoint");
        let folder = tree.site("site");
        std::fs::write(Path::new(&folder).join("site-version.json"), r#"{"xtm_version":"26.12.13-1"}"#).unwrap();
        assert!(repoint(Path::new(&folder)));
        assert_eq!(current(), Some(PathBuf::from(&folder)));
        assert_eq!(version().and_then(|version| version.xtm_version).as_deref(), Some("26.12.13-1"), "the version is read again");
        assert_eq!(json()["xtm_version"], "26.12.13-1");
    }
}
