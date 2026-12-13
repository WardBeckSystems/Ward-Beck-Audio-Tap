// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The site: an XTM `dist/` that the Tap serves on its own port ("Tap with benefits", docs/INSTALL-PROFILES.md §1,
//! Tap #2).
//!
//! Why a separate file: to find the site is one job. The host (main.rs, http.rs) and the status routes use it.
//!
//! The lookup order is below. The first folder found wins. A folder counts only when it holds `index.html`.
//!
//! 1. `--site <dir>` (or `--site=<dir>`)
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
//! release) at start, and again when the site self-update (`repoint`, Tap #16) swaps in a new site. Thus `/api/status` and `/api/version` can tell which XTM this Tap has.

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
pub struct Env {
    pub site: Option<String>,
    pub xtm_dir: Option<String>,
}

impl Env {
    /// Reads WBS_SITE and WBS_XTM_DIR (an empty value is None). Why: the real lookup uses the process environment.
    pub fn from_process() -> Env {
        let get = |k: &str| std::env::var(k).ok().filter(|v| !v.trim().is_empty());
        Env { site: get("WBS_SITE"), xtm_dir: get("WBS_XTM_DIR") }
    }
}

/// Tells if a value switches the site off ("off", "none", "no", "0"). Why: each source can turn the site off.
fn is_off(v: &str) -> bool {
    matches!(v.trim().to_ascii_lowercase().as_str(), "off" | "none" | "no" | "0")
}

/// Tells if `d` holds index.html. Why: a folder without it is not a site.
fn has_index(d: &Path) -> bool {
    d.join("index.html").is_file()
}

/// Runs the lookup (see the module docs). Why: `find` calls it with the real values, and the tests with their own.
pub fn resolve(arg: Option<&str>, env: &Env, cfg: Option<&str>, exe_dir: &Path, data_dir: &Path) -> Site {
    let named: [(Option<&str>, &'static str); 4] =
        [(arg, "flag"), (env.site.as_deref(), "env"), (env.xtm_dir.as_deref(), "env"), (cfg, "file")];
    if named.iter().any(|(v, _)| v.is_some_and(is_off)) {
        return Site::Off;
    }
    let candidates = named
        .into_iter()
        .filter_map(|(v, src)| v.map(|v| (PathBuf::from(v.trim()), src)))
        .chain([(exe_dir.join("site"), "beside"), (exe_dir.join("xtm"), "beside-xtm"), (data_dir.join("site"), "data")]);
    for (path, source) in candidates {
        if has_index(&path) {
            return Site::Dir { path, source };
        }
    }
    Site::None
}

/// Gives the data folder of the Tap for this OS. An installer puts the site in its `site/`.
/// Why: the last step of the lookup.
pub fn data_dir() -> PathBuf {
    let home = || std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    if cfg!(target_os = "windows") {
        std::env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(home).join("Ward-Beck").join("Audio Tap")
    } else if cfg!(target_os = "macos") {
        home().join("Library/Application Support/Ward-Beck/Audio Tap")
    } else {
        std::env::var_os("XDG_DATA_HOME").filter(|p| !p.is_empty()).map(PathBuf::from).unwrap_or_else(|| home().join(".local/share")).join("ward-beck-audio-tap")
    }
}

/// The content of `site-version.json`: the XTM build of the site. Why: the status routes show it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Version {
    pub xtm_version: Option<String>,
    pub xtm_commit: Option<String>,
    pub built: Option<String>,
}

/// Parses the text of `site-version.json`. None when it is not a JSON object. Why: read_version and the tests use it.
pub fn parse_version(text: &str) -> Option<Version> {
    let v: Value = serde_json::from_str(text).ok()?;
    let o = v.as_object()?;
    let s = |k: &str| o.get(k).and_then(Value::as_str).map(str::to_string);
    Some(Version { xtm_version: s("xtm_version"), xtm_commit: s("xtm_commit"), built: s("built") })
}

/// Reads `site-version.json` of the site, or None (missing or malformed). Why: the start reads it one time.
pub fn read_version(dir: &Path) -> Option<Version> {
    parse_version(&std::fs::read_to_string(dir.join("site-version.json")).ok()?)
}

/// The site and its version. Why: all getters read it.
#[derive(Clone)]
struct Found {
    site: Site,
    version: Option<Version>,
}

/// The result of the lookup, found one time at start. `repoint` changes it when the site self-update (Tap #16) swaps
/// in a new `site/`. Why: the lookup runs one time, but the folder and its version can change while the Tap runs.
static FOUND: OnceLock<RwLock<Found>> = OnceLock::new();

/// Runs the lookup with the command line, the environment, tap.json and the folders. Why: init and found call it.
fn find(args: &[String]) -> Found {
    let exe_dir = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)).unwrap_or_default();
    let cfg = crate::profile::config().site;
    let site = resolve(crate::profile::flag_value(args, "--site"), &Env::from_process(), cfg.as_deref(), &exe_dir, &data_dir());
    let version = match &site {
        Site::Dir { path, .. } => read_version(path),
        _ => None,
    };
    Found { site, version }
}

/// Finds the site one time, at start (main, after profile::init), and logs the result.
/// Why: `--site` is only on the command line, so main must give the args.
pub fn init(args: &[String]) {
    // The first call wins, so init fills the lock before any getter can fill it without the args.
    let _ = FOUND.get_or_init(|| RwLock::new(find(args)));
    let f = found();
    match &f.site {
        Site::Dir { path, source } => wbs_log::info("site", &format!("serving the XTM from {} (from {source}){}", path.display(), f.version.as_ref().and_then(|v| v.xtm_version.as_deref()).map(|v| format!(", XTM {v}")).unwrap_or_default())),
        Site::Off => wbs_log::info("site", "site off: / is the Tap page"),
        Site::None => {}
    }
}

/// Gives the lock of the result. Without init, it looks without args. Why: the getters and repoint use it.
fn lock() -> &'static RwLock<Found> {
    FOUND.get_or_init(|| RwLock::new(find(&[])))
}

/// Gives a copy of the result. Why: the getters give owned values, because repoint can change the result.
fn found() -> Found {
    lock().read().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Points the site at `dir` and reads its `site-version.json` again; the source stays. Gives false (and changes
/// nothing) when `dir` holds no index.html.
/// Why: the site self-update (apps/siteupdate) swaps a new `site/` in while the Tap runs.
pub fn repoint(dir: &Path) -> bool {
    if !has_index(dir) {
        return false;
    }
    let mut f = lock().write().unwrap_or_else(|e| e.into_inner());
    let source = match &f.site {
        Site::Dir { source, .. } => source,
        _ => "update",
    };
    *f = Found { site: Site::Dir { path: dir.to_path_buf(), source }, version: read_version(dir) };
    true
}

/// Gives the result of the lookup. Why: the status routes tell off, none, or the folder.
pub fn site() -> Site {
    found().site
}

/// Gives the folder of the site, if there is one. Why: http.rs serves the files from it.
pub fn current() -> Option<PathBuf> {
    match found().site {
        Site::Dir { path, .. } => Some(path),
        _ => None,
    }
}

/// Gives the version of the site, if known. Why: /api/version and the site self-update show it.
pub fn version() -> Option<Version> {
    found().version
}

/// Gives {dir, source, xtm_version, xtm_commit, built}, or null with no site.
/// Why: /api/status, /api/diagnostics and /api/version show it.
pub fn json() -> Value {
    let f = found();
    match &f.site {
        Site::Dir { path, source } => {
            let v = f.version.unwrap_or_default();
            json!({"dir": path.display().to_string(), "source": source, "xtm_version": v.xtm_version, "xtm_commit": v.xtm_commit, "built": v.built})
        }
        _ => Value::Null,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A temporary folder tree. The drop removes it.
    struct Tree(PathBuf);
    impl Tree {
        /// Makes an empty tree for the test `tag`.
        fn new(tag: &str) -> Tree {
            let d = std::env::temp_dir().join(format!("wbs-site-test-{tag}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            Tree(d)
        }
        /// Makes a folder with index.html.
        fn site(&self, rel: &str) -> String {
            let d = self.0.join(rel);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("index.html"), "<div id=app>").unwrap();
            d.display().to_string()
        }
        /// Makes an empty folder.
        fn empty(&self, rel: &str) -> String {
            let d = self.0.join(rel);
            std::fs::create_dir_all(&d).unwrap();
            d.display().to_string()
        }
    }
    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Gives the source name of a result.
    fn src(s: &Site) -> &'static str {
        match s {
            Site::Dir { source, .. } => source,
            Site::Off => "off",
            Site::None => "none",
        }
    }

    #[test]
    fn precedence() {
        let t = Tree::new("prec");
        let (flag, envs, envx, file) = (t.site("flag"), t.site("env"), t.site("envx"), t.site("file"));
        let exe = t.0.join("bin");
        let data = t.0.join("data");
        t.site("bin/site");
        t.site("bin/xtm");
        t.site("data/site");
        let env = Env { site: Some(envs.clone()), xtm_dir: Some(envx.clone()) };
        assert_eq!(resolve(Some(&flag), &env, Some(&file), &exe, &data), Site::Dir { path: flag.clone().into(), source: "flag" }, "flag beats env");
        assert_eq!(resolve(None, &env, Some(&file), &exe, &data), Site::Dir { path: envs.into(), source: "env" }, "WBS_SITE beats file");
        let env = Env { site: None, xtm_dir: Some(envx.clone()) };
        assert_eq!(resolve(None, &env, Some(&file), &exe, &data), Site::Dir { path: envx.into(), source: "env" }, "WBS_XTM_DIR is WBS_SITE's alias");
        assert_eq!(resolve(None, &Env::default(), Some(&file), &exe, &data), Site::Dir { path: file.into(), source: "file" }, "file beats beside");
        assert_eq!(src(&resolve(None, &Env::default(), None, &exe, &data)), "beside", "site/ beside the binary");
        std::fs::remove_file(exe.join("site/index.html")).unwrap();
        assert_eq!(src(&resolve(None, &Env::default(), None, &exe, &data)), "beside-xtm", "site/ beats xtm/");
        std::fs::remove_file(exe.join("xtm/index.html")).unwrap();
        assert_eq!(src(&resolve(None, &Env::default(), None, &exe, &data)), "data", "beside beats the data folder");
        std::fs::remove_file(data.join("site/index.html")).unwrap();
        assert_eq!(resolve(None, &Env::default(), None, &exe, &data), Site::None);
    }

    #[test]
    fn off_beats_all_and_empty_dirs_are_skipped() {
        let t = Tree::new("off");
        let (good, empty) = (t.site("good"), t.empty("empty"));
        let exe = t.0.join("bin");
        t.site("bin/site");
        let env = Env { site: Some(good.clone()), xtm_dir: None };
        assert_eq!(resolve(Some("off"), &env, None, &exe, &t.0), Site::Off);
        assert_eq!(resolve(Some(&good), &Env { site: Some("off".into()), xtm_dir: None }, None, &exe, &t.0), Site::Off);
        assert_eq!(resolve(None, &Env::default(), Some("off"), &exe, &t.0), Site::Off);
        assert_eq!(resolve(Some(&empty), &env, None, &exe, &t.0), Site::Dir { path: good.into(), source: "env" }, "no index.html: skipped");
        assert_eq!(src(&resolve(Some(&empty), &Env::default(), None, &exe, &t.0)), "beside");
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
        let t = Tree::new("ver");
        let d = t.site("s");
        assert_eq!(read_version(Path::new(&d)), None, "missing file");
        std::fs::write(Path::new(&d).join("site-version.json"), "{broken").unwrap();
        assert_eq!(read_version(Path::new(&d)), None, "malformed file");
    }

    #[test]
    fn repoint_follows_a_swapped_site() {
        let t = Tree::new("repoint");
        let empty = t.empty("nothing");
        assert!(!repoint(Path::new(&empty)), "no index.html: no repoint");
        let d = t.site("site");
        std::fs::write(Path::new(&d).join("site-version.json"), r#"{"xtm_version":"26.12.13-1"}"#).unwrap();
        assert!(repoint(Path::new(&d)));
        assert_eq!(current(), Some(PathBuf::from(&d)));
        assert_eq!(version().and_then(|v| v.xtm_version).as_deref(), Some("26.12.13-1"), "the version is read again");
        assert_eq!(json()["xtm_version"], "26.12.13-1");
    }
}
