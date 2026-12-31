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
const LAUNCH_EXECUTABLE: &str = if cfg!(windows) { "gst-launch-1.0.exe" } else { "gst-launch-1.0" };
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
fn known_directories() -> Vec<PathBuf> {
    let mut directories = Vec::new();
    if cfg!(windows) {
        for variable_name in ["GSTREAMER_1_0_ROOT_MSVC_X86_64", "GSTREAMER_1_0_ROOT_X86_64", "GSTREAMER_1_0_ROOT_MINGW_X86_64"] {
            if let Ok(root) = std::env::var(variable_name) {
                directories.push(Path::new(&root).join("bin"));
            }
        }
        directories.push(PathBuf::from(r"C:\gstreamer\1.0\msvc_x86_64\bin"));
        directories.push(PathBuf::from(r"C:\Program Files\gstreamer\1.0\msvc_x86_64\bin"));
    } else if cfg!(target_os = "macos") {
        directories.push(PathBuf::from("/Library/Frameworks/GStreamer.framework/Versions/1.0/bin"));
        directories.push(PathBuf::from("/opt/homebrew/bin"));
        directories.push(PathBuf::from("/usr/local/bin"));
    }
    directories
}

/// Finds gst-launch-1.0: WBS_GST_LAUNCH (alone, when it is set), then PATH, then the installers' folders.
/// Why: the user can set the path, else the Tap finds the usual installs.
pub fn find_launch() -> Option<PathBuf> {
    if let Ok(launch_path) = std::env::var("WBS_GST_LAUNCH") {
        let launch_path = PathBuf::from(launch_path.trim());
        return launch_path.is_file().then_some(launch_path);
    }
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path).chain(known_directories()).map(|directory| directory.join(LAUNCH_EXECUTABLE)).find(|launch_path| launch_path.is_file())
}

/// Runs the probe now: finds gst-launch-1.0, reads its version, and checks each element with gst-inspect-1.0.
/// Each command waits at most 5 seconds. It logs the result.
///
/// Why: `probe` calls it when its result is old.
fn probe_now() -> Probe {
    let Some(launch) = find_launch() else {
        return Probe { missing: ELEMENTS.iter().map(|element| element.to_string()).collect(), at: Some(Instant::now()), ..Default::default() };
    };
    let timeout = Duration::from_secs(5);
    let launch_text = launch.to_string_lossy().to_string();
    let version = wbs_common::run_command(&[&launch_text, "--version"], timeout)
        .and_then(|output| output.lines().find(|line| line.starts_with("GStreamer ")).map(|line| line.trim_start_matches("GStreamer ").trim().to_string()));
    let inspect = launch.with_file_name(INSPECT).to_string_lossy().to_string();
    let missing = ELEMENTS
        .iter()
        .filter(|element| wbs_common::run_command_full(&[&inspect, element], timeout).map(|(_, code)| code != 0).unwrap_or(true))
        .map(|element| element.to_string())
        .collect::<Vec<_>>();
    let probe_result = Probe { launch: Some(launch), version, missing, at: Some(Instant::now()) };
    if probe_result.ok() {
        wbs_log::information("ipMXL", &format!("GStreamer {} at {}", probe_result.version.as_deref().unwrap_or("?"), launch_text));
    } else {
        wbs_log::warn("ipMXL", &format!("GStreamer at {launch_text} lacks {}", probe_result.missing.join(", ")));
    }
    probe_result
}

/// Gives the probe result. The probe runs at the first call. While GStreamer is not ready, it runs again after 60 seconds.
///
/// Why: the user can install GStreamer while the Tap runs.
pub fn probe() -> Probe {
    static PROBE_RESULT: OnceLock<Mutex<Probe>> = OnceLock::new();
    let probe_cell = PROBE_RESULT.get_or_init(|| Mutex::new(Probe::default()));
    let mut probe_result = probe_cell.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let stale = match probe_result.at {
        None => true,
        Some(at) => !probe_result.ok() && at.elapsed() > Duration::from_secs(60),
    };
    if stale {
        let was = probe_result.launch.is_some();
        *probe_result = probe_now();
        if !was && probe_result.launch.is_none() && probe_result.at.is_some() {
            wbs_log::log_limited(
                wbs_log::Level::Info,
                "ipMXL",
                "no-gst",
                Duration::from_secs(3600),
                "GStreamer not found: ipMXL-67-30-gst streams wait for it, native AES67 carries on",
            );
        }
    }
    probe_result.clone()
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
