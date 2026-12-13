// Copyright (c) 2016 Tony Kuzub, contributor and maintainer (i@like.audio). Licensed under the Apache License, Version 2.0 (http://www.apache.org/licenses/LICENSE-2.0). Ward-Beck Systems is a trademark (Ward-Beck.com - Ward-Beck.ca).
//! The search for GStreamer: where gst-launch-1.0 is, its version, and the elements that are missing.
//!
//! Why a separate file: the probe is one job, apart from the pipelines (pipeline.rs) and the child processes
//! (lib.rs). lib.rs re-exports `Probe`, `probe`, `find_launch` and `install_hint`. Users: lib.rs, plugin.rs.

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::ELEMENTS;

/// The file name of gst-launch-1.0 on this system. Why: `find_launch` looks for it.
const EXE: &str = if cfg!(windows) { "gst-launch-1.0.exe" } else { "gst-launch-1.0" };
/// The file name of gst-inspect-1.0 on this system. Why: the probe checks the elements with it.
const INSPECT: &str = if cfg!(windows) { "gst-inspect-1.0.exe" } else { "gst-inspect-1.0" };

/// What the probe found: gst-launch-1.0 (or none), its version, the missing elements, and when the probe ran.
/// Why: the status and `spawn` use it.
#[derive(Clone, Debug, Default)]
pub struct Probe {
    pub launch: Option<PathBuf>,
    pub version: Option<String>,
    pub missing: Vec<String>,
    pub at: Option<Instant>,
}

impl Probe {
    /// Gives true when gst-launch-1.0 is found and no element is missing. Why: only then can a stream start.
    pub fn ok(&self) -> bool {
        self.launch.is_some() && self.missing.is_empty()
    }
}

/// Gives the folders that the official installers use (Windows and macOS; none on Linux).
/// Why: these folders are often not in PATH.
fn known_dirs() -> Vec<PathBuf> {
    let mut v = Vec::new();
    if cfg!(windows) {
        for k in ["GSTREAMER_1_0_ROOT_MSVC_X86_64", "GSTREAMER_1_0_ROOT_X86_64", "GSTREAMER_1_0_ROOT_MINGW_X86_64"] {
            if let Ok(r) = std::env::var(k) {
                v.push(Path::new(&r).join("bin"));
            }
        }
        v.push(PathBuf::from(r"C:\gstreamer\1.0\msvc_x86_64\bin"));
        v.push(PathBuf::from(r"C:\Program Files\gstreamer\1.0\msvc_x86_64\bin"));
    } else if cfg!(target_os = "macos") {
        v.push(PathBuf::from("/Library/Frameworks/GStreamer.framework/Versions/1.0/bin"));
        v.push(PathBuf::from("/opt/homebrew/bin"));
        v.push(PathBuf::from("/usr/local/bin"));
    }
    v
}

/// Finds gst-launch-1.0: WBS_GST_LAUNCH (alone, when it is set), then PATH, then the installers' folders.
/// Why: the user can set the path, else the Tap finds the usual installs.
pub fn find_launch() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("WBS_GST_LAUNCH") {
        let p = PathBuf::from(p.trim());
        return p.is_file().then_some(p);
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).chain(known_dirs()).map(|d| d.join(EXE)).find(|p| p.is_file())
}

/// Runs the probe now: finds gst-launch-1.0, reads its version, and checks each element with gst-inspect-1.0.
/// Each command waits at most 5 s. It logs the result.
///
/// Why: `probe` calls it when its result is old.
fn probe_now() -> Probe {
    let Some(launch) = find_launch() else {
        return Probe { missing: ELEMENTS.iter().map(|s| s.to_string()).collect(), at: Some(Instant::now()), ..Default::default() };
    };
    let t = Duration::from_secs(5);
    let l = launch.to_string_lossy().to_string();
    let version = wbs_common::run_cmd(&[&l, "--version"], t)
        .and_then(|o| o.lines().find(|x| x.starts_with("GStreamer ")).map(|x| x.trim_start_matches("GStreamer ").trim().to_string()));
    let inspect = launch.with_file_name(INSPECT).to_string_lossy().to_string();
    let missing = ELEMENTS
        .iter()
        .filter(|e| wbs_common::run_cmd_full(&[&inspect, e], t).map(|(_, code)| code != 0).unwrap_or(true))
        .map(|s| s.to_string())
        .collect::<Vec<_>>();
    let p = Probe { launch: Some(launch), version, missing, at: Some(Instant::now()) };
    if p.ok() {
        wbs_log::info("ipMXL", &format!("GStreamer {} at {}", p.version.as_deref().unwrap_or("?"), l));
    } else {
        wbs_log::warn("ipMXL", &format!("GStreamer at {l} lacks {}", p.missing.join(", ")));
    }
    p
}

/// Gives the probe result. The probe runs at the first call. While GStreamer is not ready, it runs again after 60 s.
///
/// Why: the user can install GStreamer while the Tap runs.
pub fn probe() -> Probe {
    static P: OnceLock<Mutex<Probe>> = OnceLock::new();
    let m = P.get_or_init(|| Mutex::new(Probe::default()));
    let mut p = m.lock().unwrap_or_else(|e| e.into_inner());
    let stale = match p.at {
        None => true,
        Some(at) => !p.ok() && at.elapsed() > Duration::from_secs(60),
    };
    if stale {
        let was = p.launch.is_some();
        *p = probe_now();
        if !was && p.launch.is_none() && p.at.is_some() {
            wbs_log::log_limited(
                wbs_log::Level::Info,
                "ipMXL",
                "no-gst",
                Duration::from_secs(3600),
                "GStreamer not found: ipMXL-67-30-gst streams wait for it, native AES67 carries on",
            );
        }
    }
    p.clone()
}

/// Gives the install command for GStreamer on this system. Why: the status shows it when GStreamer is missing.
pub fn install_hint() -> &'static str {
    if cfg!(windows) {
        "winget install --id gstreamerproject.gstreamer -e   (or the MSVC runtime installer from gstreamer.freedesktop.org)"
    } else if cfg!(target_os = "macos") {
        "brew install gstreamer   (or the runtime .pkg from gstreamer.freedesktop.org)"
    } else {
        "sudo apt install gstreamer1.0-tools gstreamer1.0-plugins-base gstreamer1.0-plugins-good"
    }
}
